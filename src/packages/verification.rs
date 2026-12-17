//! The same checksum policy covers Quick add, setup, automatic package installs and ZIP recipes.
use super::*;

#[derive(Default, Debug, PartialEq)]
pub(crate) struct Checks {
    sha256: Option<String>,
    sha512: Option<String>,
    pinned: bool,
}

fn validate(value: &str, size: usize) -> Result<String> {
    anyhow::ensure!(
        value.len() == size && value.bytes().all(|c| c.is_ascii_hexdigit()),
        "Invalid SHA-{} checksum",
        size * 4
    );
    Ok(value.to_ascii_lowercase())
}

fn policy(url: &str, published: Option<&Resolved>, pins: &Value, strict: bool) -> Result<Checks> {
    let mut sums = Checks::default();
    if let Some(r) = published {
        sums.sha256 = r.sha256.as_deref().map(|s| validate(s, 64)).transpose()?;
        sums.sha512 = r.sha512.as_deref().map(|s| validate(s, 128)).transpose()?;
    }
    if let Some(pin) = pins.get(url) {
        let value = validate(pin.as_str().context("Expected SHA-256 text in usr/checksums.json")?, 64)?;
        anyhow::ensure!(
            sums.sha256.as_ref().is_none_or(|v| *v == value),
            "Publisher checksum conflicts with the local pin for {url}. Review usr/checksums.json."
        );
        sums.sha256 = Some(value);
        sums.pinned = true;
    }
    anyhow::ensure!(
        !strict || sums.sha256.is_some() || sums.sha512.is_some(),
        "Checksum required for {url}. Add its trusted SHA-256 to usr/checksums.json before downloading."
    );
    Ok(sums)
}

impl Checks {
    pub fn for_download(app: &App, url: &str, published: Option<&Resolved>, log: Log) -> Result<Self> {
        let pins = crate::settings::read_object(&app.paths.usr.join("checksums.json"))?;
        let sums = policy(url, published, &pins, app.settings.bool("downloads.require_checksum"))?;
        if sums.sha256.is_none() && sums.sha512.is_none() {
            log("Warning: HTTPS only. No publisher checksum or local pin is available.");
        }
        Ok(sums)
    }

    pub fn verify(&self, path: &Path, log: Log) -> Result<()> {
        let result = (|| -> Result<()> {
            for (sum, algo, hash) in [
                (&self.sha256, "SHA-256", sha256_of as fn(&Path) -> Result<String>),
                (&self.sha512, "SHA-512", sha512_of),
            ] {
                if let Some(expected) = sum {
                    let actual = hash(path)?;
                    anyhow::ensure!(
                        actual == *expected,
                        "{algo} mismatch for {} (expected {expected}, got {actual}).",
                        path.display()
                    );
                    let source = if algo == "SHA-256" && self.pinned { "local pin" } else { "checksum" };
                    log(&format!("  {algo} {source} verified"));
                }
            }
            Ok(())
        })();
        if result.is_err() {
            if let Err(e) = fs::remove_file(path) {
                log(&format!("Could not remove unverified download {}: {e}", path.display()));
            }
        }
        result
    }
}

#[test]
fn strict_mode_requires_an_exact_url_and_valid_digest() {
    let url = "https://example.invalid/release.zip";
    let pins = json!({(url):"A".repeat(64)});
    assert!(policy(url, None, &pins, true).unwrap().pinned);
    assert!(policy(&format!("{url}?v=2"), None, &pins, true).is_err());
    assert!(policy(url, None, &json!({(url):"bad"}), false).is_err());
    assert_eq!(policy(url, None, &json!({}), false).unwrap(), Checks::default());
    let r =
        Resolved { url: url.into(), folder: "test".into(), sha256: Some("b".repeat(64)), sha512: None, filename: None };
    assert!(policy(url, Some(&r), &pins, false).is_err());
    assert!(policy(url, Some(&r), &json!({}), true).is_ok());
}

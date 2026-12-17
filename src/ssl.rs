//! A local certificate authority plus one certificate per site, so https://name.test works
//! without warnings once the CA is trusted (Windows asks you to confirm once).
//!
//! The CA carries X.509 name constraints: it can only vouch for the local zones devstack
//! uses (.test, localhost, your own host names) and for 127.0.0.1. Its private key sits
//! unencrypted in etc/ssl/ca/; if that file is ever copied, it still can't be used to
//! impersonate real websites to this computer.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use rcgen::{
    BasicConstraints, CertificateParams, CidrSubnet, DistinguishedName, DnType, ExtendedKeyUsagePurpose,
    GeneralSubtree, IsCa, KeyPair, KeyUsagePurpose, NameConstraints, SerialNumber,
};
use serde_json::{json, Value};
use sha1::{Digest, Sha1};

use crate::paths::Paths;
use crate::util::{command, hex, now_secs, run, IS_WIN};

const CA_DAYS: i64 = 3650;
const CERT_DAYS: i64 = 397; // browsers reject leaf certs valid for more than 398 days
const RENEW_BEFORE_SECS: u64 = 30 * 86400;

pub fn ca_files(paths: &Paths) -> (PathBuf, PathBuf) {
    let d = paths.ssl.join("ca");
    (d.join("devstack-ca.crt"), d.join("devstack-ca.key"))
}

fn serial() -> SerialNumber {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let mut bytes = nanos.to_be_bytes().to_vec();
    bytes[0] &= 0x7f; // positive
    SerialNumber::from_slice(&bytes)
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "this computer".into())
}

/// Top-level names reserved for testing (RFC 2606 / 6761), which can never be real sites: one
/// zone covers every site under them. Names like .local, .lan, .home, .corp and .internal are
/// not here on purpose: real devices and company services live under them, so a site there
/// gets a zone of its own (the CA is made again, and trusted again, when one is added).
const LOCAL_TLDS: &[&str] = &["test", "localhost", "example", "invalid"];

/// The DNS zone the CA must be allowed to sign for, for one host name. `suffix` is the fixed
/// end of the host name template ("test" for "{name}.test", "dev.acme.com" for
/// "{name}.dev.acme.com").
///
/// A suffix is only used as a zone when it has at least three labels. With "{name}.dev" the
/// zone would be all of .dev, and with "{name}.co.uk" all of .co.uk (a public suffix; the
/// same goes for .com.au, .github.io, ...): the CA the user trusts could then sign for every
/// site under it. Hosts under shorter suffixes get a zone each.
pub fn zone_for(host: &str, suffix: &str) -> String {
    let host = host.trim_start_matches("*.").to_lowercase();
    let tld = host.rsplit('.').next().unwrap_or("");
    if LOCAL_TLDS.contains(&tld) {
        tld.to_string()
    } else if suffix.split('.').count() >= 3 && (host == suffix || host.ends_with(&format!(".{suffix}"))) {
        suffix.to_string()
    } else {
        host
    }
}

/// A zone the CA may hold: a reserved test name, or a name with at least two labels (a
/// site's own host name, or a template suffix of three labels or more; see `zone_for`).
pub fn zone_allowed(zone: &str) -> bool {
    LOCAL_TLDS.contains(&zone) || zone.contains('.')
}

/// The zone rules a CA was made under (stored next to it). A CA from older rules, which
/// could hold a public suffix such as "co.uk" or all of ".local", is made again from the
/// current sites only.
const ZONE_RULES: u64 = 2;

fn ca_meta(paths: &Paths) -> PathBuf {
    paths.ssl.join("ca").join("devstack-ca.json")
}

/// Zones the current CA may sign for (None for a CA made before it had constraints).
pub fn ca_zones(paths: &Paths) -> Option<Vec<String>> {
    let v = crate::util::load_json(&ca_meta(paths))?;
    Some(v["zones"].as_array()?.iter().filter_map(|z| z.as_str().map(str::to_string)).collect())
}

fn ca_rules(paths: &Paths) -> u64 {
    crate::util::load_json(&ca_meta(paths)).and_then(|v| v["rules"].as_u64()).unwrap_or(1)
}

fn create_ca(paths: &Paths, zones: &[String]) -> Result<(String, String)> {
    let (crt, key) = ca_files(paths);
    let kp = KeyPair::generate()?;
    let mut params = CertificateParams::new(Vec::<String>::new())?;
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, format!("devstack local CA ({})", hostname()));
    dn.push(DnType::OrganizationName, "devstack");
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign, KeyUsagePurpose::DigitalSignature];
    // Only these zones, and only the loopback addresses.
    let mut permitted: Vec<GeneralSubtree> = zones.iter().map(|z| GeneralSubtree::DnsName(z.clone())).collect();
    permitted.push(GeneralSubtree::IpAddress(CidrSubnet::V4([127, 0, 0, 0], [255, 0, 0, 0])));
    let mut loopback6 = [0u8; 16];
    loopback6[15] = 1;
    permitted.push(GeneralSubtree::IpAddress(CidrSubnet::V6(loopback6, [0xff; 16])));
    params.name_constraints = Some(NameConstraints { permitted_subtrees: permitted, excluded_subtrees: vec![] });
    params.serial_number = Some(serial());
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(CA_DAYS);
    let cert = params.self_signed(&kp)?;
    // Each file is written whole and swapped in (never a half-written key or certificate).
    crate::util::write_private(&key, &kp.serialize_pem())?;
    crate::util::write_if_changed(&crt, &cert.pem())?;
    crate::util::write_if_changed(
        &ca_meta(paths),
        &serde_json::to_string_pretty(&json!({"zones": zones, "rules": ZONE_RULES}))?,
    )?;
    Ok((cert.pem(), kp.serialize_pem()))
}

/// Creates the CA once (for .test and localhost); returns (cert PEM, key PEM).
pub fn ensure_ca(paths: &Paths) -> Result<(String, String)> {
    let (crt, key) = ca_files(paths);
    if crt.exists() && key.exists() {
        return Ok((fs::read_to_string(&crt)?, fs::read_to_string(&key)?));
    }
    create_ca(paths, &["localhost".to_string(), "test".to_string()])
}

/// Make sure the CA may sign for every one of `hosts`. Returns true if the CA had to be made
/// again (a host in a zone it didn't cover, or a CA from before constraints existed): the new
/// one has to be trusted again. The old key is overwritten, so the old CA is dead even if
/// Windows still lists it.
pub fn ensure_ca_covers(paths: &Paths, hosts: &[String], suffix: &str) -> Result<bool> {
    // A one-label host ("shop") would make its own name a zone, which is a real top-level
    // domain too; such hosts are left out (their certificate won't be trusted).
    let mut zones: Vec<String> = hosts.iter().map(|h| zone_for(h, suffix)).filter(|z| zone_allowed(z)).collect();
    zones.extend(["localhost".to_string(), "test".to_string()]);
    zones.sort();
    zones.dedup();
    let (crt, key) = ca_files(paths);
    let existed = crt.exists() && key.exists();
    if existed {
        if let Some(have) = ca_zones(paths) {
            let current = ca_rules(paths) == ZONE_RULES;
            let safe = current && have.iter().all(|z| zone_allowed(z));
            if safe && zones.iter().all(|z| have.contains(z)) {
                return Ok(false);
            }
            // Zones of a CA made under the current rules are kept (a site that is switched
            // off and on again needs no new CA); zones from older rules are not.
            if current {
                zones.extend(have.into_iter().filter(|z| zone_allowed(z)));
                zones.sort();
                zones.dedup();
            }
        }
    }
    create_ca(paths, &zones)?;
    Ok(existed)
}

fn pem_to_der(pem: &str) -> Result<Vec<u8>> {
    let b64: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    Ok(base64::engine::general_purpose::STANDARD.decode(b64.trim())?)
}

pub fn thumbprint(paths: &Paths) -> Result<String> {
    let (pem, _) = ensure_ca(paths)?;
    Ok(hex(&Sha1::digest(pem_to_der(&pem)?)).to_uppercase())
}

/// Returns (cert path, key path, regenerated?).
pub fn ensure_cert(paths: &Paths, name: &str, hosts: &[String]) -> Result<(PathBuf, PathBuf, bool)> {
    let (ca_pem, ca_key_pem) = ensure_ca(paths)?;
    let dir = paths.ssl.join("sites");
    let crt = dir.join(format!("{name}.crt"));
    let key = dir.join(format!("{name}.key"));
    let meta_path = dir.join(format!("{name}.json"));
    let mut wanted: Vec<String> = hosts.to_vec();
    wanted.sort();
    wanted.dedup();
    let ca_thumb = thumbprint(paths)?;
    if crt.exists() && key.exists() {
        if let Some(meta) = crate::util::load_json(&meta_path) {
            let same_hosts = meta.get("hosts") == Some(&json!(wanted));
            let same_ca = meta.get("ca").and_then(Value::as_str) == Some(ca_thumb.as_str());
            let fresh = meta.get("expires").and_then(Value::as_u64).unwrap_or(0) > now_secs() + RENEW_BEFORE_SECS;
            if same_hosts && same_ca && fresh {
                return Ok((crt, key, false));
            }
        }
    }
    let ca_key = KeyPair::from_pem(&ca_key_pem)?;
    let ca_cert = CertificateParams::from_ca_cert_pem(&ca_pem)?.self_signed(&ca_key)?;
    let kp = KeyPair::generate()?;
    let mut params = CertificateParams::new(wanted.clone())?;
    let mut dn = DistinguishedName::new();
    dn.push(
        DnType::CommonName,
        wanted.iter().find(|h| !h.starts_with('*')).cloned().unwrap_or_else(|| wanted[0].clone()),
    );
    params.distinguished_name = dn;
    params.is_ca = IsCa::ExplicitNoCa;
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature, KeyUsagePurpose::KeyEncipherment];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.use_authority_key_identifier_extension = true;
    params.serial_number = Some(serial());
    let now = time::OffsetDateTime::now_utc();
    params.not_before = now - time::Duration::days(1);
    params.not_after = now + time::Duration::days(CERT_DAYS);
    let cert = params.signed_by(&kp, &ca_cert, &ca_key)?;
    fs::create_dir_all(&dir)?;
    crate::util::write_private(&key, &kp.serialize_pem())?;
    fs::write(&crt, cert.pem())?;
    let expires = now_secs() + CERT_DAYS as u64 * 86400;
    fs::write(
        &meta_path,
        serde_json::to_string_pretty(&json!({"hosts": wanted, "ca": ca_thumb, "expires": expires}))?,
    )?;
    Ok((crt, key, true))
}

pub fn is_trusted(paths: &Paths) -> Result<bool> {
    if !IS_WIN {
        return Ok(false);
    }
    Ok(run(command("certutil", ["-user", "-store", "Root", &thumbprint(paths)?]), Duration::from_secs(30))?.ok())
}

/// Adds the CA to the current user's trusted roots. Windows shows a confirmation dialog.
pub fn trust(paths: &Paths) -> Result<bool> {
    if !IS_WIN {
        bail!("Trusting the CA is only automated on Windows.");
    }
    ensure_ca(paths)?;
    let (crt, _) = ca_files(paths);
    let out = run(
        command("certutil", ["-user".to_string(), "-addstore".into(), "Root".into(), crt.display().to_string()]),
        Duration::from_secs(600),
    )
    .context("running certutil")?;
    if out.ok() {
        remove_old_cas(paths);
    }
    Ok(out.ok())
}

/// Take earlier devstack CAs out of the user's trusted roots (Windows asks for each). When
/// the CA is made again it keeps its name but gets a new key; a browser that still finds the
/// old one under that name reports every site as "invalid signature".
fn remove_old_cas(paths: &Paths) {
    let Ok(keep) = thumbprint(paths) else { return };
    // The thumbprint travels in an environment variable, so nothing in it is read as script.
    const SCRIPT: &str = "Get-ChildItem Cert:\\CurrentUser\\Root | Where-Object { $_.Subject -like '*CN=devstack local CA (*' -and \
        $_.Subject -like '*O=devstack*' -and $_.Thumbprint -ne $env:DS_KEEP_CA } | ForEach-Object { certutil -user -delstore Root $_.Thumbprint | Out-Null }";
    let powershell = crate::winutil::system_dir().join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let mut c = command(powershell, ["-NoProfile", "-NonInteractive", "-Command", SCRIPT]);
    c.env("DS_KEEP_CA", keep);
    let _ = run(c, Duration::from_secs(600));
}

pub fn untrust(paths: &Paths) -> Result<bool> {
    if !IS_WIN {
        return Ok(false);
    }
    Ok(run(command("certutil", ["-user", "-delstore", "Root", &thumbprint(paths)?]), Duration::from_secs(600))?.ok())
}

pub fn exists(path: &Path) -> bool {
    path.exists()
}

use super::*;
// ------------------------------------------------------------------ http
pub(super) fn client() -> &'static Client {
    static C: OnceLock<Client> = OnceLock::new();
    C.get_or_init(|| {
        Client::builder()
            .user_agent(UA)
            // Also refuses a redirect from https:// to http://: several downloads have no
            // published checksum, so the connection is what vouches for them.
            .https_only(true)
            .connect_timeout(Duration::from_secs(30))
            .timeout(None)
            .build()
            .expect("http client")
    })
}

/// Small requests (pages, JSON, checksum lists) give up after a minute; a stalled server must
/// never hang Start all or the background ticker.
pub(super) const SMALL_TIMEOUT: Duration = Duration::from_secs(60);
/// Whole downloads, from connecting until the last byte.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);

fn get(url: &str, referer: Option<&str>) -> Result<reqwest::blocking::Response> {
    get_with(url, referer, SMALL_TIMEOUT)
}

fn get_with(url: &str, referer: Option<&str>, timeout: Duration) -> Result<reqwest::blocking::Response> {
    let mut req = client().get(url).timeout(timeout);
    if let Some(r) = referer {
        req = req.header("Referer", r);
    }
    if url.contains("api.github.com") {
        req = req.header("Accept", "application/vnd.github+json");
    }
    let resp = req.send().with_context(|| format!("couldn't reach {url}"))?;
    resp.error_for_status().with_context(|| format!("download failed: {url}"))
}

pub fn http_get(url: &str, referer: Option<&str>) -> Result<Vec<u8>> {
    let mut r = get(url, referer)?;
    let mut buf = Vec::new();
    r.read_to_end(&mut buf)?;
    Ok(buf)
}

pub fn http_json(url: &str) -> Result<Value> {
    serde_json::from_slice(&http_get(url, None)?).with_context(|| format!("{url} did not return JSON"))
}

pub fn download(url: &str, dest: &Path, referer: Option<&str>, progress: &mut dyn FnMut(u64, u64)) -> Result<()> {
    if !url.starts_with("https://") {
        return Err(package_err(format!("Refusing to download over plain HTTP: {url}")));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = dest.with_extension("part");
    let result = (|| -> Result<()> {
        let mut r = get_with(url, referer, DOWNLOAD_TIMEOUT)?;
        let total = r.content_length().unwrap_or(0);
        let mut f = fs::File::create(&part)?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = r.read(&mut buf)?;
            if n == 0 {
                break;
            }
            f.write_all(&buf[..n])?;
            done += n as u64;
            progress(done, total);
        }
        drop(f);
        fs::rename(&part, dest)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&part);
    }
    result
}

/// The SHA-256 for `file` from a published checksum list (`<hash>  <file name>` per line,
/// as in sha256sum output, Node's SHASUMS256.txt, Composer's and phpMyAdmin's .sha256 files).
pub fn published_sha256(list_url: &str, file: &str) -> Result<String> {
    let text = String::from_utf8_lossy(&http_get(list_url, None)?).into_owned();
    text.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            Some((parts.next()?, parts.next()?.trim_start_matches('*')))
        })
        .find(|(hash, name)| *name == file && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .map(|(hash, _)| hash.to_lowercase())
        .ok_or_else(|| package_err(format!("No checksum for {file} in {list_url}.")))
}

pub fn sha512_of(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = sha2::Sha512::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

pub fn sha256_of(path: &Path) -> Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(hex(&h.finalize()))
}

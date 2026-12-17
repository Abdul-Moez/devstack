//! Quick add: download and install tools into bin/<tool>/<version>/.
//!
//! The catalogue is embedded (assets/packages.json). Add or override entries in
//! usr/packages.json (same format; an entry with the same "id" replaces the built-in one).
//!
//! Source types: php, node, github, composer, go, phpmyadmin, postgresql, mongodb, scrape, url.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::Engine;
use regex::Regex;
use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::assets;
use crate::core::App;
use crate::error::package_err;
use crate::util::{hex, load_json, parse_version, safe_file_name, version_key};
use crate::versions::{candidates, Version};
use crate::Log;

const UA: &str = concat!(
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) devstack/",
    env!("CARGO_PKG_VERSION")
);
pub const PHP_MIRRORS: &[&str] =
    &["https://downloads.php.net/~windows/releases/", "https://windows.php.net/downloads/releases/"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Package {
    pub id: String,
    pub label: String,
    pub tool: String,
    pub source: Value,
}

#[derive(Clone, Debug)]
pub struct Resolved {
    pub url: String,
    pub folder: String,
    /// Published checksums (hex). Whichever is present is verified after the download.
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    pub filename: Option<String>,
}

mod verification;
pub(crate) use verification::Checks;
mod http;
pub use http::*;
mod catalogue;
pub use catalogue::*;
mod php;
pub use php::{newest_php_archive, php_releases};
mod databases;
mod runtimes;
mod sources;
fn s<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// "series" as a string, whether the catalogue wrote "3.12" or 3.12.
fn series_of(src: &Value) -> String {
    match src.get("series") {
        Some(Value::String(x)) => x.clone(),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn url_file(url: &str) -> String {
    url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string()
}

pub fn resolve(app: &App, item: &Package) -> Result<Resolved> {
    let src = &item.source;
    let tool = &item.tool;
    match s(src, "type") {
        "php" => php::php(app, src),
        "node" => runtimes::node(src),
        "github" => sources::github(src, tool),
        "composer" => php::composer(src),
        "go" => runtimes::go(),
        "phpmyadmin" => php::phpmyadmin(src),
        "postgresql" => databases::postgresql(src),
        "mongodb" => databases::mongodb(src),
        "scrape" => sources::scrape(src, tool),
        "url" => sources::url(src, tool),
        "python" => runtimes::python_nuget(&series_of(src)),
        "mariadb" => databases::mariadb(&series_of(src)),
        "mysql" => databases::mysql_newest(&series_of(src), src["from"].as_u64().unwrap_or(0)),
        other => Err(package_err(format!("Unknown source type '{other}'."))),
    }
}

// ------------------------------------------------------------------ install
fn extract(zip_path: &Path, dest: &Path) -> Result<()> {
    if dest.exists() {
        fs::remove_dir_all(dest)?;
    }
    fs::create_dir_all(dest)?;
    let mut archive = zip::ZipArchive::new(fs::File::open(zip_path)?).context("not a valid zip file")?;
    archive.extract(dest).context("extracting archive")?; // rejects unsafe paths
    Ok(())
}

fn find_dir(root: &Path, names: &[String], depth: usize) -> Option<PathBuf> {
    let mut level = vec![root.to_path_buf()];
    for _ in 0..=depth {
        let mut next = vec![];
        for d in &level {
            if names.iter().any(|n| d.join(n).exists()) {
                return Some(d.clone());
            }
            if let Ok(rd) = fs::read_dir(d) {
                next.extend(rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
            }
        }
        level = next;
    }
    None
}

/// What the Install page says about a download's checksum, judged from its source (without
/// looking anything up).
pub fn checksum_note(p: &Package) -> &'static str {
    if checksum_expected(p) {
        "Will verify checksum after download"
    } else if p.source.get("type").and_then(Value::as_str) == Some("github") {
        "Will verify if GitHub provides a checksum"
    } else {
        "No published checksum available · HTTPS download"
    }
}

#[test]
fn no_verification_claim_before_download() {
    let mut p = Package {
        id: "php-8.4".into(),
        label: "PHP".into(),
        tool: "php".into(),
        source: json!({"type":"php","series":"8.4"}),
    };
    assert!(checksum_note(&p).starts_with("Will verify"));
    p.source = json!({"type":"postgresql"});
    assert!(checksum_expected(&p));
    p.source = json!({"type":"github"});
    assert!(checksum_note(&p).contains("if GitHub"));
    p.source = json!({"type":"php","series":"7.0"});
    assert!(checksum_note(&p).starts_with("No published"));
}

/// Sources that always publish a checksum. Refuse the download if it is missing.
pub fn checksum_expected(p: &Package) -> bool {
    let src = &p.source;
    match src.get("type").and_then(Value::as_str).unwrap_or("") {
        "php" => version_key(src.get("series").and_then(Value::as_str).unwrap_or("")) >= vec![7, 4],
        "python" | "mariadb" | "node" | "composer" | "go" | "mongodb" | "postgresql" => true,
        "phpmyadmin" => !p.id.contains('6'),
        "url" => src.get("sha256").is_some(),
        _ => false,
    }
}

/// The installer's Recommended set, also offered by the window on a first run.
pub const USUAL_SET: &[&str] = &["php-8.4", "apache", "mysql-8.4", "mailpit", "composer", "phpmyadmin"];

/// Install several packages, enable the services they belong to and pick the web server
/// (the installer's `ds setup` and the window's "Install the usual set"). Returns the ids that
/// failed; the others stay installed.
pub fn install_set(app: &App, ids: &[impl AsRef<str>], log: Log) -> Result<Vec<String>> {
    let mut failed = vec![];
    let mut tools = vec![];
    for id in ids.iter().map(AsRef::as_ref).filter(|i| !i.trim().is_empty()) {
        log(&format!("\n=== {id}"));
        match find(app, id).and_then(|p| {
            install(app, &p, log)?;
            Ok(p.tool)
        }) {
            Ok(tool) => tools.push(tool),
            Err(e) => {
                log(&format!("FAILED: {e:#}"));
                failed.push(id.to_string());
            }
        }
    }
    for s in app.services() {
        if tools.iter().any(|t| t == s.tool()) && !matches!(s.id(), "apache" | "nginx" | "php") {
            s.set_enabled(app, true)?;
        }
    }
    let has = |t: &str| tools.iter().any(|x| x == t);
    if has("nginx") && !has("apache") {
        app.settings.set("web_server", json!("nginx"))?;
    } else if has("apache") {
        app.settings.set("web_server", json!("apache"))?;
    }
    app.generate(log)?;
    Ok(failed)
}

/// Keep the version that was active before an install. Without a saved choice, the active
/// version is simply the newest one, so installing a newer PHP or MySQL would silently
/// switch to it (for MySQL that means a different, empty data folder).
pub fn pin_version(app: &App, tool: &str, before: Option<Version>, installed: &str) -> Result<()> {
    let key = format!("versions.{tool}");
    let saved = app.settings.str(&key);
    if !saved.is_empty() && app.versions(tool).iter().any(|v| v.name == saved) {
        return Ok(());
    }
    let keep = before.map_or_else(|| installed.to_string(), |v| v.name);
    app.settings.set(&key, json!(keep))
}

pub fn install(app: &App, item: &Package, log: Log) -> Result<PathBuf> {
    log(&format!("Looking up {}…", item.label));
    let r = resolve(app, item)?;
    if !safe_file_name(&r.folder) {
        return Err(package_err(format!("Refusing to install into an unsafe folder name: {:?}", r.folder)));
    }
    let dest_root = app.versions_root(&item.tool);
    let target = dest_root.join(&r.folder);
    // An empty folder is what a failed install can leave behind: not "installed".
    if target.is_dir() && fs::read_dir(&target).is_ok_and(|mut d| d.next().is_none()) {
        let _ = fs::remove_dir(&target);
    }
    if target.exists() {
        log(&format!("{} is already installed.", r.folder));
        return Ok(target);
    }
    if checksum_expected(item) && r.sha256.is_none() && r.sha512.is_none() {
        return Err(package_err(format!(
            "{} came without the checksum its source normally publishes, so it wasn't downloaded. Try again later.",
            item.label
        )));
    }
    let checks = Checks::for_download(app, &r.url, Some(&r), log)?;
    let before = app.default_version(&item.tool);
    let mut name = r.filename.clone().unwrap_or_else(|| url_file(&r.url));
    if name.is_empty() || !name.contains('.') {
        name = format!("{}.zip", r.folder);
    }
    if !safe_file_name(&name) {
        return Err(package_err(format!("Refusing to download to an unsafe file name: {name:?}")));
    }
    // A folder per package: two installs running at once (composer and composer-lts both
    // download "composer.phar") must not share a file.
    let slot: String = item
        .id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' })
        .collect();
    let slot = app.paths.tmp.join("downloads").join(if slot.is_empty() || slot == "." || slot == ".." {
        "package".to_string()
    } else {
        slot
    });
    fs::create_dir_all(&slot)?;
    let _download = crate::util::write_lock(&slot.join("install"))?;
    let file = slot.join(&name);
    log(&format!("Downloading {}", r.url));
    let mut last = u64::MAX;
    let referer = item.source.get("page").and_then(Value::as_str);
    download(&r.url, &file, referer, &mut |done, total| {
        if let Some(step) = (done * 10).checked_div(total) {
            if step != last {
                last = step;
                log(&format!("  {}% of {} MB", step * 10, total / (1024 * 1024)));
            }
        }
    })?;
    checks.verify(&file, log)?;
    if name.ends_with(".phar") {
        fs::create_dir_all(&target)?;
        fs::rename(&file, target.join(&name))?;
        if item.tool == "composer" {
            fs::write(target.join("composer.bat"), "@echo off\r\nphp \"%~dp0composer.phar\" %*\r\n")?;
        }
        pin_version(app, &item.tool, before, &r.folder)?;
        log(&format!("Installed {}", r.folder));
        return Ok(target);
    }
    log("  extracting…");
    let ex = app.paths.tmp.join("extract").join(&r.folder);
    extract(&file, &ex)?;
    let cands = candidates(&item.tool);
    let Some(found) = find_dir(&ex, &cands, 3) else {
        let _ = fs::remove_dir_all(&ex);
        let _ = fs::remove_file(&file);
        return Err(package_err(format!("The archive doesn't contain {}.", cands.join(", "))));
    };
    fs::create_dir_all(&dest_root)?;
    fs::rename(&found, &target).with_context(|| format!("moving into {}", target.display()))?;
    let _ = fs::remove_dir_all(&ex);
    let _ = fs::remove_file(&file);
    if item.tool == "python" {
        // The NuGet build has pip but no pip.exe; Scripts\ is on PATH (and where pip puts
        // the commands of packages it installs).
        let scripts = target.join("Scripts");
        fs::create_dir_all(&scripts)?;
        for name in ["pip.cmd", "pip3.cmd"] {
            fs::write(scripts.join(name), "@\"%~dp0..\\python.exe\" -m pip %*\r\n")?;
        }
    }
    pin_version(app, &item.tool, before, &r.folder)?;
    log(&format!("Installed {} {} → {}", item.tool, r.folder, target.display()));
    Ok(target)
}

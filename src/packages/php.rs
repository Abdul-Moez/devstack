use super::*;
/// (base URL, releases.json) from the first PHP-for-Windows mirror that answers.
pub fn php_releases() -> Result<(String, Value)> {
    let mut last = None;
    for base in PHP_MIRRORS {
        match http_json(&format!("{base}releases.json")) {
            Ok(v) => return Ok((base.to_string(), v)),
            Err(e) => last = Some(e),
        }
    }
    Err(package_err(format!(
        "Couldn't reach PHP for Windows downloads: {}",
        last.map(|e| format!("{e:#}")).unwrap_or_default()
    )))
}

/// Newest build of an old PHP series from the archive folder (php.net no longer lists 7.0-7.3
/// in releases.json). The archive publishes no checksums for these.
fn php_archive(base: &str, series: &str, build: &str) -> Result<Resolved> {
    let page = format!("{base}archives/");
    let html = String::from_utf8_lossy(&http_get(&page, None)?).into_owned();
    let (patch, file) = newest_php_archive(&html, series, build)
        .ok_or_else(|| package_err(format!("No {build} x64 build of PHP {series} on windows.php.net.")))?;
    Ok(Resolved {
        url: format!("{page}{file}"),
        folder: format!("php-{series}.{patch}-{build}"),
        sha256: None,
        sha512: None,
        filename: None,
    })
}

/// (patch, file name) of the newest x64 zip of `series` ("ts" or "nts") in the archive listing.
/// File names look like php-7.1.33-Win32-VC14-x64.zip or php-7.4.33-nts-Win32-vc15-x64.zip.
pub fn newest_php_archive(html: &str, series: &str, build: &str) -> Option<(u64, String)> {
    let nts = if build == "nts" { "nts-" } else { "" };
    let re = Regex::new(&format!(r"php-{}\.(\d+)-{nts}Win32-(?i:v[cs])\d+-x64\.zip", regex::escape(series))).ok()?;
    re.captures_iter(html)
        .filter_map(|c| Some((c[1].parse::<u64>().ok()?, c[0].to_string())))
        .max_by_key(|(patch, _)| *patch)
}

pub(super) fn php(app: &App, src: &Value) -> Result<Resolved> {
    let (base, data) = php_releases()?;
    let mut series = src
        .get("series")
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
        .unwrap_or_else(|| "latest".into());
    if series == "latest" {
        series = data.as_object().and_then(|o| o.keys().max_by_key(|k| version_key(k)).cloned()).unwrap_or_default();
    }
    let build = app.settings.str("php.build");
    let build = if build == "nts" { build } else { "ts".to_string() };
    let Some(rel) = data.get(&series) else {
        return php_archive(&base, &series, &build); // 7.0-7.3: only in the archive folder
    };
    // Keys look like "ts-vs16-x64" (PHP 8) or "ts-vc15-x64" (PHP 7.4).
    let re = Regex::new(&format!(r"^{build}-v[cs]\d+-x64$")).unwrap();
    let mut keys: Vec<&String> = rel.as_object().map(|o| o.keys().collect()).unwrap_or_default();
    keys.sort();
    keys.reverse();
    let key = keys
        .into_iter()
        .find(|k| re.is_match(k))
        .ok_or_else(|| package_err(format!("No {build} x64 build listed for PHP {series}.")))?;
    let zip = &rel[key]["zip"];
    Ok(Resolved {
        url: format!("{base}{}", s(zip, "path")),
        folder: format!("php-{}-{build}", s(rel, "version")),
        sha256: zip.get("sha256").and_then(Value::as_str).map(str::to_string),
        sha512: None,
        filename: None,
    })
}

pub(super) fn composer(src: &Value) -> Result<Resolved> {
    // {"lts": true} picks Composer 2.2 LTS, the last one that runs on PHP < 7.2.5.
    let v = http_json("https://getcomposer.org/versions")?;
    let want_lts = src.get("lts").and_then(Value::as_bool).unwrap_or(false);
    let stable = v["stable"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|e| !want_lts || e["lts"].as_bool().unwrap_or(false))
        .ok_or_else(|| package_err("No matching Composer release on getcomposer.org."))?;
    let version = s(stable, "version");
    let sums = format!("https://getcomposer.org/download/{version}/composer.phar.sha256sum");
    Ok(Resolved {
        url: format!("https://getcomposer.org{}", s(stable, "path")),
        folder: format!("composer-{version}"),
        sha256: Some(published_sha256(&sums, "composer.phar")?),
        sha512: None,
        filename: Some("composer.phar".into()),
    })
}

pub(super) fn phpmyadmin(src: &Value) -> Result<Resolved> {
    if src.get("snapshot").and_then(Value::as_bool).unwrap_or(false) {
        return Ok(Resolved {
            url: "https://files.phpmyadmin.net/snapshots/phpMyAdmin-6.0+snapshot-all-languages.zip".into(),
            folder: "phpmyadmin-6.0-snapshot".into(),
            sha256: None,
            sha512: None,
            filename: Some("phpMyAdmin-6.0-snapshot.zip".into()),
        });
    }
    let v = http_json("https://www.phpmyadmin.net/home_page/version.json")?;
    let ver = s(&v, "version");
    let file = format!("phpMyAdmin-{ver}-all-languages.zip");
    let url = format!("https://files.phpmyadmin.net/phpMyAdmin/{ver}/{file}");
    Ok(Resolved {
        sha256: Some(published_sha256(&format!("{url}.sha256"), &file)?),
        sha512: None,
        url,
        folder: format!("phpmyadmin-{ver}"),
        filename: None,
    })
}

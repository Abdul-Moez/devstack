use super::*;
/// Newest MariaDB release of a series, from MariaDB's download API (which lists a SHA-256).
pub(super) fn mariadb(series: &str) -> Result<Resolved> {
    let data = http_json(&format!("https://downloads.mariadb.org/rest-api/mariadb/{series}/latest/"))?;
    let releases =
        data["releases"].as_object().ok_or_else(|| package_err(format!("No MariaDB {series} release found.")))?;
    let (version, rel) = releases
        .iter()
        .max_by_key(|(v, _)| version_key(v))
        .ok_or_else(|| package_err(format!("No MariaDB {series} release found.")))?;
    let want = format!("mariadb-{version}-winx64.zip");
    let file = rel["files"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|f| s(f, "file_name") == want)
        .ok_or_else(|| package_err(format!("MariaDB {version} has no Windows zip.")))?;
    Ok(Resolved {
        url: s(file, "file_download_url").replacen("http://", "https://", 1),
        folder: format!("mariadb-{version}"),
        sha256: file["checksum"].get("sha256sum").and_then(Value::as_str).map(str::to_string),
        sha512: None,
        filename: Some(want),
    })
}

/// Newest patch of a MySQL series on cdn.mysql.com. dev.mysql.com can't be read, but the CDN
/// serves every release: the current one under Downloads/, older ones under archives/. So
/// walk up from the last patch devstack knew about until a number doesn't exist.
pub(super) fn mysql_newest(series: &str, from: u64) -> Result<Resolved> {
    let file = |p: u64| format!("mysql-{series}.{p}-winx64.zip");
    let exists = |url: &str| client().head(url).timeout(SMALL_TIMEOUT).send().is_ok_and(|r| r.status().is_success());
    let current = |p: u64| format!("https://cdn.mysql.com/Downloads/MySQL-{series}/{}", file(p));
    let (mut newest, mut misses) = (None, 0);
    for p in from..from + 40 {
        if exists(&current(p)) {
            newest = Some(p);
            misses = 0;
        } else if newest.is_some() {
            break;
        } else {
            misses += 1;
            if misses > 6 {
                break;
            }
        }
    }
    let (url, patch) = match newest {
        Some(p) => (current(p), p),
        None => {
            let old = format!("https://cdn.mysql.com/archives/mysql-{series}/{}", file(from));
            if !exists(&old) {
                return Err(package_err(format!("Couldn't find MySQL {series} on cdn.mysql.com.")));
            }
            (old, from)
        }
    };
    Ok(Resolved { url, folder: format!("mysql-{series}.{patch}"), sha256: None, sha512: None, filename: None })
}

pub(super) fn postgresql(src: &Value) -> Result<Resolved> {
    let major = src["major"].to_string().trim_matches('"').to_string();
    for e in http_json("https://www.postgresql.org/versions.json")?.as_array().into_iter().flatten() {
        if e["major"].to_string().trim_matches('"') == major {
            let minor = e["latestMinor"].to_string().trim_matches('"').to_string();
            let v = format!("{major}.{minor}");
            let filename = format!("postgresql-{v}-1-windows-x64-binaries.zip");
            let url = format!("https://get.enterprisedb.com/postgresql/{filename}");
            let digest = published_sha256(&format!("{url}.sha256"), &filename)?;
            return Ok(Resolved {
                url,
                folder: format!("postgresql-{v}"),
                sha256: Some(digest),
                sha512: None,
                filename: None,
            });
        }
    }
    Err(package_err(format!("PostgreSQL {major} not found in postgresql.org/versions.json.")))
}

pub(super) fn mongodb(src: &Value) -> Result<Resolved> {
    let prefix = s(src, "series");
    let cur = http_json("https://downloads.mongodb.org/current.json")?;
    for ver in cur["versions"].as_array().into_iter().flatten() {
        if !ver["production_release"].as_bool().unwrap_or(false) || !s(ver, "version").starts_with(prefix) {
            continue;
        }
        for d in ver["downloads"].as_array().into_iter().flatten() {
            let url = s(&d["archive"], "url");
            if s(d, "target") == "windows" && s(d, "arch") == "x86_64" && url.ends_with(".zip") {
                return Ok(Resolved {
                    url: url.to_string(),
                    folder: format!("mongodb-{}", s(ver, "version")),
                    sha256: d["archive"].get("sha256").and_then(Value::as_str).map(str::to_string),
                    sha512: None,
                    filename: None,
                });
            }
        }
    }
    Err(package_err("No MongoDB Windows zip found in downloads.mongodb.org/current.json."))
}

use super::*;
// ------------------------------------------------------------------ catalogue
/// Built-in entries, then series found by `discover` (cached in tmp/discovered.json), then
/// usr/packages.json (an entry with the same id replaces the built-in one).
pub fn catalogue(app: &App) -> Vec<Package> {
    let mut items: Vec<Package> = serde_json::from_str(assets::PACKAGES_JSON).unwrap_or_default();
    let found: Vec<Package> = load_json(&discovered_path(app))
        .and_then(|v| serde_json::from_value(v["packages"].clone()).ok())
        .unwrap_or_default();
    for p in found.into_iter().filter(trusted_discovered) {
        if !items.iter().any(|i| i.id == p.id) {
            let at = insert_position(&items, &p);
            items.insert(at, p);
        }
    }
    if let Some(extra) = load_json(&app.paths.usr.join("packages.json")) {
        let extra: Vec<Package> = serde_json::from_value(extra).unwrap_or_default();
        for e in extra {
            match items.iter_mut().find(|i| i.id == e.id) {
                Some(i) => *i = e,
                None => items.push(e),
            }
        }
    }
    items
}

/// A series or major the way the sources write it: "8.6", "3.16", "28".
fn plain_series(s: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\d{1,3}(\.\d{1,3})?$").unwrap()).is_match(s)
}

/// tmp/discovered.json is written by `discover`, but it is still a file on disk. Only entries
/// of the exact shapes `discover` writes are accepted from it; anything else (another source
/// type, a URL, odd names) is ignored. Your own entries belong in usr/packages.json.
fn trusted_discovered(p: &Package) -> bool {
    let series = match p.source.get("series").or_else(|| p.source.get("major")) {
        Some(Value::String(x)) => x.trim_end_matches('.').to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => return false,
    };
    let known_pair = matches!(
        (p.tool.as_str(), s(&p.source, "type")),
        ("php", "php")
            | ("python", "python")
            | ("nodejs", "node")
            | ("mysql", "mariadb")
            | ("postgresql", "postgresql")
            | ("mongodb", "mongodb")
    );
    known_pair
        && plain_series(&series)
        && safe_file_name(&p.id)
        && p.label.len() <= 60
        && !p.label.chars().any(char::is_control)
        && p.source.as_object().is_some_and(|o| o.keys().all(|k| matches!(k.as_str(), "type" | "series" | "major")))
}

/// Version of an entry's series ("8.6", 28, …) for ordering; empty for "lts"/"newest" entries.
fn series_key(p: &Package) -> Vec<u64> {
    let v = p.source.get("series").or_else(|| p.source.get("major"));
    let s = match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    };
    let key = version_key(&s);
    if key.is_empty() {
        s.parse::<u64>().map(|n| vec![n]).unwrap_or_default() // a bare major like 28
    } else {
        key
    }
}

/// Where a discovered entry goes: among its tool's entries, before the first older series
/// (the built-in lists run newest first), or after the tool's last entry.
fn insert_position(items: &[Package], p: &Package) -> usize {
    let key = series_key(p);
    let same: Vec<usize> = items.iter().enumerate().filter(|(_, i)| i.tool == p.tool).map(|(n, _)| n).collect();
    same.iter()
        .copied()
        .find(|&n| {
            let k = series_key(&items[n]);
            !k.is_empty() && k < key
        })
        .or_else(|| same.last().map(|n| n + 1))
        .unwrap_or(items.len())
}

// ------------------------------------------------------------------ discovery
fn discovered_path(app: &App) -> PathBuf {
    app.paths.tmp.join("discovered.json")
}

/// The Laravel recipes found by the last `discover` (empty if it never ran).
pub fn discovered_laravel(app: &App) -> Vec<crate::quickapp::Recipe> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    static PACKAGE: OnceLock<Regex> = OnceLock::new();
    let name =
        NAME.get_or_init(|| Regex::new(r"^Laravel \d{1,3}(\.\d)?( LTS)?( \(PHP \d{1,2}\.\d{1,2}\+\))?$").unwrap());
    let package = PACKAGE.get_or_init(|| Regex::new(r"^laravel/laravel:(\^\d{1,3}\.0|5\.\d\.\*)$").unwrap());
    let all: Vec<crate::quickapp::Recipe> = load_json(&discovered_path(app))
        .and_then(|v| serde_json::from_value(v["laravel"].clone()).ok())
        .unwrap_or_default();
    // Only plain "composer create-project laravel/laravel:<version>" recipes are taken from
    // this generated file: never a command, a URL or pip packages.
    all.into_iter()
        .filter(|r| {
            r.kind == "composer"
                && name.is_match(&r.name)
                && r.package.as_deref().is_some_and(|p| package.is_match(p))
                && r.url.is_none()
                && r.command.is_none()
                && r.run.is_none()
                && r.pip.is_empty()
                && r.commands.is_empty()
                && !r.wordpress
        })
        .collect()
}

fn pkg(id: String, label: String, tool: &str, source: Value) -> Package {
    Package { id, label, tool: tool.into(), source }
}

/// Series the sources publish that the catalogue doesn't have yet. Pure, so it can be tested
/// with saved responses; `None` means that source couldn't be reached.
pub fn new_packages(
    have: &std::collections::HashSet<String>,
    php: Option<&Value>,
    nuget: Option<&Value>,
    node: Option<&Value>,
    mariadb: Option<&Value>,
    postgres: Option<&Value>,
    mongo: Option<&Value>,
) -> Vec<Package> {
    let mut out: Vec<Package> = vec![];
    let mut add = |p: Package| {
        if !have.contains(&p.id) && !out.iter().any(|o: &Package| o.id == p.id) {
            out.push(p);
        }
    };
    let series_of_version = |v: &str| v.split('.').take(2).collect::<Vec<_>>().join(".");
    if let Some(o) = php.and_then(Value::as_object) {
        for s in o.keys().filter(|s| plain_series(s) && s.contains('.')) {
            add(pkg(format!("php-{s}"), format!("PHP {s} (latest patch)"), "php", json!({"type": "php", "series": s})));
        }
    }
    if let Some(list) = nuget.and_then(|v| v["versions"].as_array()) {
        for s in list.iter().filter_map(Value::as_str).filter(|v| !v.contains('-')).map(series_of_version) {
            if plain_series(&s) && version_key(&s) >= vec![3, 8] {
                add(pkg(
                    format!("python-{s}"),
                    format!("Python {s}"),
                    "python",
                    json!({"type": "python", "series": s}),
                ));
            }
        }
    }
    if let Some(list) = node.and_then(Value::as_array) {
        let majors: Vec<u64> = list
            .iter()
            .filter(|r| r["files"].as_array().is_some_and(|f| f.iter().any(|x| x == "win-x64-zip")))
            .filter_map(|r| s(r, "version").trim_start_matches('v').split('.').next().and_then(|m| m.parse().ok()))
            .collect();
        let newest = majors.iter().copied().max().unwrap_or(0);
        // Even majors become LTS; odd ones are short-lived, so only the newest is offered.
        for m in majors.into_iter().filter(|m| *m >= 16 && (m % 2 == 0 || *m == newest)) {
            add(pkg(format!("nodejs-{m}"), format!("Node.js {m}"), "nodejs", json!({"type": "node", "major": m})));
        }
    }
    if let Some(list) = mariadb.and_then(|v| v["major_releases"].as_array()) {
        for r in list.iter().filter(|r| s(r, "release_status") == "Stable") {
            let id = s(r, "release_id");
            if !plain_series(id) {
                continue;
            }
            let lts = s(r, "release_support_type").contains("Long Term");
            add(pkg(
                format!("mariadb-{id}"),
                format!("MariaDB {id}{}", if lts { " LTS" } else { "" }),
                "mysql",
                json!({"type": "mariadb", "series": id}),
            ));
        }
    }
    if let Some(list) = postgres.and_then(Value::as_array) {
        for r in list.iter().filter(|r| r["supported"].as_bool().unwrap_or(false)) {
            let major = r["major"].to_string().trim_matches('"').to_string();
            if !plain_series(&major) {
                continue;
            }
            add(pkg(
                format!("postgresql-{major}"),
                format!("PostgreSQL {major}"),
                "postgresql",
                json!({"type": "postgresql", "major": major}),
            ));
        }
    }
    if let Some(list) = mongo.and_then(|v| v["versions"].as_array()) {
        for v in list.iter().filter(|v| v["production_release"].as_bool().unwrap_or(false)) {
            let series = series_of_version(s(v, "version"));
            if plain_series(&series) && version_key(&series) >= vec![6, 0] {
                add(pkg(
                    format!("mongodb-{series}"),
                    format!("MongoDB {series}"),
                    "mongodb",
                    json!({"type": "mongodb", "series": format!("{series}.")}),
                ));
            }
        }
    }
    out
}

/// Look for new series (PHP 8.6, Python 3.16, Node 28, MariaDB 13, PostgreSQL 19, Laravel 14,
/// …) and remember them in tmp/discovered.json, so they appear on the Install and New project
/// pages without a devstack update. Sources that can't be reached are skipped.
pub fn discover(app: &App, log: Log) -> Result<usize> {
    let mut have: std::collections::HashSet<String> = serde_json::from_str::<Vec<Package>>(assets::PACKAGES_JSON)
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.id)
        .collect();
    if let Some(extra) =
        load_json(&app.paths.usr.join("packages.json")).and_then(|v| serde_json::from_value::<Vec<Package>>(v).ok())
    {
        have.extend(extra.into_iter().map(|p| p.id));
    }
    let fetch = |name: &str, url: &str| match http_json(url) {
        Ok(v) => Some(v),
        Err(e) => {
            log(&format!("Couldn't check {name} for new versions: {e:#}"));
            None
        }
    };
    let php =
        php_releases().map(|(_, v)| v).map_err(|e| log(&format!("Couldn't check PHP for new versions: {e:#}"))).ok();
    let found = new_packages(
        &have,
        php.as_ref(),
        fetch("Python", "https://api.nuget.org/v3-flatcontainer/python/index.json").as_ref(),
        fetch("Node.js", "https://nodejs.org/dist/index.json").as_ref(),
        fetch("MariaDB", "https://downloads.mariadb.org/rest-api/mariadb/").as_ref(),
        fetch("PostgreSQL", "https://www.postgresql.org/versions.json").as_ref(),
        fetch("MongoDB", "https://downloads.mongodb.org/current.json").as_ref(),
    );
    let laravel = fetch("Laravel", "https://repo.packagist.org/p2/laravel/laravel.json")
        .map(|v| crate::quickapp::laravel_recipes(&v))
        .unwrap_or_else(|| discovered_laravel(app));
    let before: Vec<String> = load_json(&discovered_path(app))
        .and_then(|v| serde_json::from_value::<Vec<Package>>(v["packages"].clone()).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|p| p.id)
        .collect();
    let fresh: Vec<&Package> = found.iter().filter(|p| !before.contains(&p.id)).collect();
    for p in &fresh {
        log(&format!("New on the Install page: {}", p.label));
    }
    let doc = json!({"checked": crate::util::now_secs(), "packages": found, "laravel": laravel});
    crate::util::write_if_changed(&discovered_path(app), &serde_json::to_string_pretty(&doc)?)?;
    Ok(fresh.len())
}

pub fn find(app: &App, id: &str) -> Result<Package> {
    catalogue(app)
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| package_err(format!("Unknown package '{id}'. Run 'ds packages' to list them.")))
}

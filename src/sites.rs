//! Every folder in www/ is a site: www/blog -> http://blog.test.
//!
//! Per-site overrides go in usr/sites.json, for example:
//! `{"blog": {"docroot": "web", "aliases": ["blog.local"], "ssl": false}, "old": {"disabled": true}}`
//! `{"api": {"proxy": 8001}}` sends https://api.test to an app server on 127.0.0.1:8001
//! (Django, Flask, Node, ...) instead of serving files.
//! `{"shop": {"versions": {"php": "php-7.4.33-ts", "mysql": "mysql-5.7.44"}}}` makes shop a
//! project with its own versions: choosing it switches to them (see `App::set_project`).
//!
//! The web folder (docroot) is `public/` if the project has one, else the project folder;
//! `"docroot": "another_folder"` picks another folder inside the project ("." = the project
//! folder itself).

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{anyhow, Result};
use regex::Regex;
use serde_json::{json, Value};

use crate::core::{App, PROJECT_TOOLS};
use crate::util::{safe_file_name, write_if_changed, write_lock};

#[derive(Clone, Debug)]
pub struct Site {
    pub name: String,
    pub host: String,
    pub path: PathBuf,
    pub docroot: PathBuf,
    /// The web folder chosen in usr/sites.json, relative to the project ("a/b", or "." for
    /// the project folder). None = automatic.
    pub docroot_rel: Option<String>,
    pub aliases: Vec<String>,
    pub ssl: bool,
    /// Port of the name-based web server, independent of the optional LAN port.
    pub web_port: u16,
    pub cert: String,
    pub key: String,
    /// Local port of an app server the web server forwards requests to.
    pub proxy: Option<u16>,
    /// Versions this project uses (tool -> version folder), e.g. php -> php-7.4.33-ts.
    pub versions: BTreeMap<String, String>,
    /// The PHP version this site always runs on, side by side with the main PHP ("php" in
    /// usr/sites.json). None = it follows the main PHP. Ignored for proxied sites.
    pub php: Option<String>,
    /// Named values passed to this site's PHP with every request ("env" in usr/sites.json),
    /// validated by `env_problem`.
    pub env: Vec<(String, String)>,
    /// A port of its own on which the web server also serves this site, on every network
    /// interface ("port" in usr/sites.json): http://<this PC's IP>:<port>/ from other devices,
    /// with the site's own PHP and values. None = only its host name.
    pub port: Option<u16>,
}

/// Everything the Sites page (and `ds site`) can set for one site.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SiteSettings {
    /// None = automatic; "." = the project folder; else a folder inside the project.
    pub docroot: Option<String>,
    pub versions: BTreeMap<String, String>,
    /// The site's own PHP version (None = the main PHP).
    pub php: Option<String>,
    pub env: Vec<(String, String)>,
    /// The site's own network port (None = none).
    pub port: Option<u16>,
}

impl SiteSettings {
    pub fn of(site: &Site) -> Self {
        SiteSettings {
            docroot: site.docroot_rel.clone(),
            versions: site.versions.clone(),
            php: site.php.clone(),
            env: site.env.clone(),
            port: site.port,
        }
    }
}

/// A folder in www that is not served, and why (in plain words).
#[derive(Clone, Debug, PartialEq)]
pub struct Skipped {
    pub folder: String,
    pub reason: String,
}

/// Environment names devstack or the browser set; a site can't change them.
const RESERVED_ENV: &[&str] = &[
    "PHPRC",
    "PHP_INI_SCAN_DIR",
    "PHP_FCGI_CHILDREN",
    "PHP_FCGI_MAX_REQUESTS",
    "SCRIPT_FILENAME",
    "SCRIPT_NAME",
    "DOCUMENT_ROOT",
    "REMOTE_ADDR",
    "PATH",
];

/// Why a list of environment values can't be used, or None. The values end up inside quoted
/// strings in Apache and Nginx configs, so they are strictly limited.
pub fn env_problem(env: &[(String, String)]) -> Option<String> {
    static NAME: OnceLock<Regex> = OnceLock::new();
    let name_re = NAME.get_or_init(|| Regex::new(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$").expect("static regex"));
    let mut seen: Vec<String> = vec![];
    for (k, v) in env {
        if !name_re.is_match(k) {
            return Some(format!("“{k}” can't be a name: use letters, digits and _, not starting with a digit."));
        }
        let upper = k.to_uppercase();
        if RESERVED_ENV.contains(&upper.as_str()) || upper.starts_with("HTTP_") {
            return Some(format!("{k} is set by devstack or the browser, so a site can't change it."));
        }
        if seen.contains(&upper) {
            return Some(format!("{k} is listed twice."));
        }
        seen.push(upper);
        if v.len() > 1000 || v.chars().any(|c| c.is_control() || matches!(c, '"' | '\\' | '$' | '%')) {
            return Some(format!("The value of {k} can't hold quotes, backslashes, $, % or line breaks."));
        }
    }
    None
}

/// Characters that can end or change a quoted path in an Apache or Nginx config.
fn unsafe_in_config(s: &str) -> bool {
    s.chars().any(|c| c.is_control() || matches!(c, '"' | '$' | ';' | '{' | '}'))
}

/// A proxy target from usr/sites.json: only a port number (8001 or "8001") is accepted, so
/// nothing but 127.0.0.1:<port> can end up in the web server config.
pub fn proxy_port(v: Option<&Value>) -> Option<u16> {
    let n = match v? {
        Value::Number(n) => n.as_u64()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    u16::try_from(n).ok().filter(|p| *p != 0)
}

pub fn web_url(host: &str, ssl: bool, port: u16) -> String {
    let (scheme, default) = if ssl { ("https", 443) } else { ("http", 80) };
    if port == default {
        format!("{scheme}://{host}")
    } else {
        format!("{scheme}://{host}:{port}")
    }
}

impl Site {
    pub fn url(&self) -> String {
        web_url(&self.host, self.ssl, self.web_port)
    }

    /// What the project is built with, judged from its files.
    pub fn stack(&self) -> Vec<&'static str> {
        let has = |f: &str| self.path.join(f).exists();
        let mut out = vec![];
        if has("composer.json") || has("index.php") || has("artisan") || has("wp-config.php") || has("public/index.php")
        {
            out.push("PHP");
        }
        if has("package.json") {
            out.push("Node");
        }
        if has("manage.py") || has("requirements.txt") || has("pyproject.toml") || has(".venv") || has("app.py") {
            out.push("Python");
        }
        out
    }
}

/// A web folder from usr/sites.json, normalized to "a/b" (or "." for the project folder).
/// It has to stay inside the project: absolute paths, drive letters and ".." are refused, and
/// so are characters that could end the quoted path in an Apache or Nginx config.
pub fn clean_docroot(rel: &str) -> Option<String> {
    let rel = rel.trim().replace('\\', "/");
    if rel == "." || rel == "./" {
        return Some(".".into());
    }
    let rel = rel.trim_matches('/');
    let ok = !rel.is_empty()
        && rel.len() <= 200
        && rel.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.ends_with(' ')
                && !part.chars().any(|c| {
                    c.is_control() || matches!(c, '"' | '<' | '>' | '|' | ':' | '*' | '?' | '$' | ';' | '{' | '}')
                })
        });
    ok.then(|| rel.to_string())
}

fn join_rel(base: &Path, rel: &str) -> PathBuf {
    if rel == "." {
        return base.to_path_buf();
    }
    rel.split('/').fold(base.to_path_buf(), |p, part| p.join(part))
}

/// True if the folder has a file a web server would serve by default.
pub fn has_index(dir: &Path) -> bool {
    ["index.php", "index.html", "index.htm"].iter().any(|f| dir.join(f).is_file())
}

/// Folders inside a project (up to two levels down) that hold an index file, as paths relative
/// to the project, nearest first. Dependency and hidden folders are skipped.
pub fn docroot_candidates(project: &Path, limit: usize) -> Vec<String> {
    const SKIP: &[&str] = &["vendor", "node_modules", "storage", "cache", "tests", "test", "docs"];
    let mut out = vec![];
    let mut level: Vec<(PathBuf, String)> = vec![(project.to_path_buf(), String::new())];
    let mut visited = 0;
    for _ in 0..2 {
        let mut next = vec![];
        for (dir, rel) in &level {
            let Ok(rd) = fs::read_dir(dir) else { continue };
            let mut names: Vec<String> = rd
                .flatten()
                .filter(|e| e.path().is_dir())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') && !SKIP.contains(&n.to_lowercase().as_str()))
                .collect();
            names.sort_by_key(|n| n.to_lowercase());
            for name in names {
                visited += 1;
                if visited > 300 {
                    return out;
                }
                let path = dir.join(&name);
                let rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
                if has_index(&path) && clean_docroot(&rel).is_some() {
                    out.push(rel.clone());
                    if out.len() >= limit {
                        return out;
                    }
                }
                next.push((path, rel));
            }
        }
        level = next;
    }
    out
}

/// Set the folder inside a project that the web server serves (`None` = automatic).
pub fn set_docroot(app: &App, name: &str, rel: Option<&str>) -> Result<()> {
    let rel = checked_docroot(app, name, rel)?;
    update_override(app, name, |e| set_field(e, "docroot", rel.map(Value::String)))
}

fn checked_docroot(app: &App, name: &str, rel: Option<&str>) -> Result<Option<String>> {
    Ok(match rel.map(str::trim).filter(|r| !r.is_empty()) {
        None => None,
        Some(r) => {
            let clean = clean_docroot(r).ok_or_else(|| {
                anyhow!("The web folder has to be a folder inside the project (no drive letters or \"..\").")
            })?;
            let site = app
                .sites()
                .into_iter()
                .find(|s| s.name == name)
                .ok_or_else(|| anyhow!("No project called {name} in www."))?;
            if !join_rel(&site.path, &clean).is_dir() {
                return Err(anyhow!("{name} has no folder called {clean}."));
            }
            Some(clean)
        }
    })
}

type Entry = serde_json::Map<String, Value>;

fn set_field(entry: &mut Entry, key: &str, value: Option<Value>) {
    if let Some(value) = value {
        entry.insert(key.into(), value);
    } else {
        entry.remove(key);
    }
}

/// Versions from a usr/sites.json entry: only known tools and plain folder names.
fn parse_versions(v: Option<&Value>) -> BTreeMap<String, String> {
    v.and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .filter(|(tool, _)| PROJECT_TOOLS.contains(&tool.as_str()))
                .filter_map(|(tool, name)| {
                    name.as_str().filter(|n| safe_file_name(n)).map(|n| (tool.clone(), n.to_string()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Change one site's entry in usr/sites.json, keeping everything else in the file. An entry
/// left empty is removed.
pub fn update_override(app: &App, name: &str, change: impl FnOnce(&mut serde_json::Map<String, Value>)) -> Result<()> {
    let path = app.paths.usr.join("sites.json");
    let _file = write_lock(&path)?;
    edit_file(&path, name, change)
}

fn edit_file(path: &Path, name: &str, change: impl FnOnce(&mut Entry)) -> Result<()> {
    let text = edited_json(path, name, change)?;
    write_if_changed(path, &text)?;
    Ok(())
}

fn edited_json(path: &Path, name: &str, change: impl FnOnce(&mut Entry)) -> Result<String> {
    let mut all = crate::settings::read_object(path)?;
    let obj = all.as_object_mut().ok_or_else(|| anyhow!("usr/sites.json should contain a JSON object."))?;
    let entry = obj.entry(name.to_string()).or_insert_with(|| json!({}));
    if !entry.is_object() {
        return Err(anyhow!("The entry for {name} in usr/sites.json must be an object. Fix it before saving."));
    }
    change(entry.as_object_mut().expect("just made it an object"));
    if entry.as_object().is_some_and(serde_json::Map::is_empty) {
        obj.remove(name);
    }
    Ok(serde_json::to_string_pretty(&all)? + "\n")
}

/// Save a project's versions (an empty map makes it use the defaults again).
pub fn set_versions(app: &App, name: &str, versions: &BTreeMap<String, String>) -> Result<()> {
    check_versions(versions)?;
    update_override(app, name, |e| set_field(e, "versions", (!versions.is_empty()).then(|| json!(versions))))
}

fn check_versions(versions: &BTreeMap<String, String>) -> Result<()> {
    for (tool, v) in versions {
        if !PROJECT_TOOLS.contains(&tool.as_str()) || !safe_file_name(v) {
            return Err(anyhow!("{tool} = {v} isn't a version devstack can use."));
        }
    }
    Ok(())
}

/// Validate the complete edit against the current file before replacing it once.
/// Keep unrelated fields (aliases, proxy, custom host, etc.) and other sites intact.
pub(crate) fn save_settings(
    app: &App,
    name: &str,
    set: &SiteSettings,
    expected: Option<&SiteSettings>,
    apply: impl Fn() -> Result<()>,
) -> Result<Site> {
    let path = app.paths.usr.join("sites.json");
    let _file = write_lock(&path)?;
    let before =
        app.sites().into_iter().find(|s| s.name == name).ok_or_else(|| anyhow!("No site called {name} in www."))?;
    if expected.is_some_and(|old| *old != SiteSettings::of(&before)) {
        return Err(anyhow!("{name} was changed elsewhere. Reload its settings before saving."));
    }
    let docroot = checked_docroot(app, name, set.docroot.as_deref())?;
    let mut versions = set.versions.clone();
    if let Some(php) = &set.php {
        check_php(app, php)?;
        versions.remove("php");
    }
    check_versions(&versions)?;
    if app.project().as_deref() == Some(name) {
        for (tool, v) in &versions {
            if !app.versions(tool).iter().any(|x| &x.name == v) {
                return Err(anyhow!("{name} uses {v}, which isn't installed."));
            }
        }
    }
    if let Some(msg) = env_problem(&set.env).or_else(|| set.port.and_then(|p| port_problem(app, name, p))) {
        return Err(anyhow!(msg));
    }
    let original = fs::read_to_string(&path)?;
    let edited = edited_json(&path, name, |entry| {
        set_field(entry, "docroot", docroot.map(Value::String));
        set_field(entry, "versions", (!versions.is_empty()).then(|| json!(versions)));
        set_field(entry, "php", set.php.clone().map(Value::String));
        set_field(entry, "env", env_value(&set.env));
        set_field(entry, "port", set.port.map(Value::from));
    })?;
    if fs::read_to_string(&path)? != original {
        return Err(anyhow!("{} changed during the edit. Retry after reloading.", path.display()));
    }
    let changed = write_if_changed(&path, &edited)?;
    if let Err(error) = apply() {
        if changed {
            let rollback = (|| -> Result<()> {
                if fs::read_to_string(&path)? != edited {
                    return Err(anyhow!("{} changed again, preserving that edit", path.display()));
                }
                write_if_changed(&path, &original)?;
                apply()
            })();
            if let Err(recovery) = rollback {
                return Err(anyhow!("Could not apply {name}: {error:#}. Recovery also failed: {recovery:#}"));
            }
        }
        return Err(error);
    }
    Ok(before)
}

pub const DEFAULT_TEMPLATE: &str = "{name}.test";

/// Why a host name template can't be used, or None if it can. It has to be lowercase, hold
/// {name} exactly once, end in a dot and a suffix, and make valid host names.
pub fn template_problem(template: &str) -> Option<&'static str> {
    let t = template.trim();
    if t.matches("{name}").count() != 1 {
        return Some("Has to contain {name} exactly once, like {name}.test");
    }
    if t != t.to_lowercase() {
        return Some("Use lowercase letters only");
    }
    if !t.contains('.') {
        return Some("Needs a suffix after a dot, like {name}.test");
    }
    if !valid_host(&host_for("a", t)) || !valid_host(&host_for("my-site", t)) {
        return Some("That doesn't make a valid host name: use letters, digits, dots and dashes");
    }
    None
}

/// The template from settings if it is usable, else {name}.test.
pub fn template_or_default(setting: &str) -> String {
    let t = setting.trim();
    if t.is_empty() || template_problem(t).is_some() {
        DEFAULT_TEMPLATE.to_string()
    } else {
        t.to_string()
    }
}

pub fn host_for(name: &str, template: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"[^a-z0-9-]+").expect("static regex"));
    let label = re.replace_all(&name.to_lowercase(), "-").trim_matches('-').to_string();
    if label.is_empty() {
        String::new()
    } else {
        template.replace("{name}", &label)
    }
}

/// A plain DNS host name (lowercase labels, no wildcard, no spaces). Host names end up in the
/// hosts file (written with admin rights) and in Apache/Nginx configs, so anything else from
/// usr/sites.json or the host name template is ignored.
pub fn valid_host(h: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    h.len() <= 253
        && RE
            .get_or_init(|| {
                Regex::new(r"^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?(\.[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?)*$").unwrap()
            })
            .is_match(h)
}

pub fn discover(app: &App) -> Vec<Site> {
    discover_all(app).0
}

/// Folders in www that are not served, with the reason. Also reports a usr/sites.json that
/// isn't valid JSON (its overrides are then ignored).
pub fn skipped(app: &App) -> Vec<Skipped> {
    discover_all(app).1
}

/// Environment values from a usr/sites.json entry, in the file's order. The whole list is
/// dropped when any value is invalid (the Sites page shows why).
fn parse_env(v: Option<&Value>) -> Vec<(String, String)> {
    let env: Vec<(String, String)> = v
        .and_then(Value::as_object)
        .map(|o| {
            o.iter()
                .map(|(k, v)| (k.clone(), v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())))
                .collect()
        })
        .unwrap_or_default();
    if env_problem(&env).is_some() {
        vec![]
    } else {
        env
    }
}

/// Claim all names or none. A rejected folder must not reserve its other aliases.
fn claim_hosts(
    claimed: &mut HashMap<String, String>,
    name: &str,
    host: &str,
    aliases: &mut Vec<String>,
) -> Result<(), Skipped> {
    let mut names = std::collections::HashSet::from([host.to_owned()]);
    aliases.retain(|alias| names.insert(alias.clone()));
    for n in std::iter::once(host).chain(aliases.iter().map(String::as_str)) {
        if let Some(owner) = claimed.get(n) {
            return Err(Skipped {
                folder: name.into(),
                reason: format!("{n} is already used by {owner}. Choose a different host or alias in usr/sites.json."),
            });
        }
    }
    claimed.extend(names.into_iter().map(|n| (n, name.into())));
    Ok(())
}

#[test]
fn normalized_hosts_and_aliases_are_unique() {
    let mut taken = HashMap::new();
    let host = |s| host_for(s, DEFAULT_TEMPLATE);
    let mut aliases = vec!["shop.test".into(), "shop.test".into()];
    claim_hosts(&mut taken, "my-blog", &host("my-blog"), &mut aliases).unwrap();
    assert_eq!(aliases, ["shop.test"]);
    let conflict = claim_hosts(&mut taken, "my_blog", &host("my_blog"), &mut vec![]).unwrap_err();
    assert!(conflict.reason.contains("my-blog.test"));
    assert!(claim_hosts(&mut taken, "shop", "shop.test", &mut vec![]).is_err());
    assert!(claim_hosts(&mut taken, "new", "new.test", &mut vec!["shop.test".into()]).is_err());
    assert!(!taken.contains_key("new.test"));
}

#[test]
fn only_nonstandard_ports_appear_in_site_links() {
    assert_eq!(web_url("shop.test", true, 443), "https://shop.test");
    assert_eq!(web_url("shop.test", false, 80), "http://shop.test");
    assert_eq!(web_url("shop.test", true, 8443), "https://shop.test:8443");
    assert_eq!(web_url("shop.test", false, 8080), "http://shop.test:8080");
}

pub fn discover_all(app: &App) -> (Vec<Site>, Vec<Skipped>) {
    let paths = app.paths();
    let www = paths.www;
    let mut skipped = vec![];
    let Ok(rd) = fs::read_dir(&www) else { return (vec![], skipped) };
    let template = app.hostname_template();
    let ssl_default = app.settings.bool("ssl");
    let overrides_file = paths.usr.join("sites.json");
    let overrides = match crate::settings::read_object(&overrides_file) {
        Ok(v) => v,
        Err(e) => {
            skipped.push(Skipped {
                folder: "usr/sites.json".into(),
                reason: format!("{e:#}. Overrides ignored until fixed."),
            });
            Value::Null
        }
    };
    let mut claimed = HashMap::<String, String>::new();
    let www_bad = unsafe_in_config(&crate::util::fwd(&www));
    let reserved = reserved_ports(app);
    let mut dirs: Vec<_> = rd.flatten().filter(|e| e.path().is_dir()).collect();
    dirs.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
    let mut sites = vec![];
    for d in dirs {
        let name = d.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let o = overrides.get(&name).cloned().unwrap_or(Value::Null);
        if o.get("disabled").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        let host =
            o.get("host").and_then(Value::as_str).map(str::to_lowercase).unwrap_or_else(|| host_for(&name, &template));
        if !valid_host(&host) {
            skipped.push(Skipped { folder: name, reason: format!("“{host}” isn't a valid host name") });
            continue;
        }
        let path = d.path();
        if www_bad || unsafe_in_config(&name) {
            skipped.push(Skipped {
                folder: name,
                reason: "its path holds a character web servers can't take (\" $ ; { or })".into(),
            });
            continue;
        }
        // An override that isn't a folder inside the project (or doesn't exist) is ignored.
        let docroot_rel = o
            .get("docroot")
            .and_then(Value::as_str)
            .and_then(clean_docroot)
            .filter(|rel| join_rel(&path, rel).is_dir());
        let docroot = match &docroot_rel {
            Some(rel) => join_rel(&path, rel),
            None if path.join("public").is_dir() => path.join("public"),
            None => path.clone(),
        };
        let mut aliases: Vec<String> = o
            .get("aliases")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_lowercase)).filter(|x| valid_host(x)).collect())
            .unwrap_or_default();
        if let Err(conflict) = claim_hosts(&mut claimed, &name, &host, &mut aliases) {
            skipped.push(conflict);
            continue;
        }
        let ssl = o.get("ssl").and_then(Value::as_bool).unwrap_or(ssl_default) && ssl_default;
        let proxy = proxy_port(o.get("proxy"));
        let versions = parse_versions(o.get("versions"));
        let (php, env) = if proxy.is_some() {
            (None, vec![])
        } else {
            (
                o.get("php").and_then(Value::as_str).filter(|n| safe_file_name(n)).map(str::to_string),
                parse_env(o.get("env")),
            )
        };
        // A network port: a plain number, not one devstack's own services use, and not one
        // an earlier site already has (the first site keeps it).
        let port = proxy_port(o.get("port"))
            .filter(|p| !reserved.contains(p) && !sites.iter().any(|s: &Site| s.port == Some(*p)));
        sites.push(Site {
            name,
            host,
            path,
            docroot,
            docroot_rel,
            aliases,
            ssl,
            web_port: app.settings.port(if ssl { "https" } else { "http" }),
            cert: String::new(),
            key: String::new(),
            proxy,
            versions,
            php,
            env,
            port,
        });
    }
    (sites, skipped)
}

/// Ports devstack's own services are set to (a site can't take one as its network port).
pub fn reserved_ports(app: &App) -> Vec<u16> {
    let mut out: Vec<u16> = app
        .settings
        .get("ports")
        .as_object()
        .map(|o| o.keys().map(|k| app.settings.port(k)).collect())
        .unwrap_or_default();
    out.retain(|p| *p != 0);
    out
}

/// Why `port` can't be site `name`'s network port, or None.
pub fn port_problem(app: &App, name: &str, port: u16) -> Option<String> {
    if port < 1024 {
        return Some("Use a port from 1024 to 65535.".into());
    }
    if reserved_ports(app).contains(&port) {
        return Some(format!("{port} is one of devstack's own ports (Settings > Ports)."));
    }
    if let Some(other) = discover(app).into_iter().find(|s| s.port == Some(port) && s.name != name) {
        return Some(format!("{port} is already the network port of {}.", other.host));
    }
    // A hand-written addition that already opens the port: two "Listen" lines for one port
    // keep Apache from starting.
    if let Some(file) = listens_in_usr_apache(app, port) {
        return Some(format!(
            "usr/apache/{file} already opens port {port}. Delete that file first, then set the port here."
        ));
    }
    None
}

/// The file in usr/apache that has a `Listen <port>` line, if any.
fn listens_in_usr_apache(app: &App, port: u16) -> Option<String> {
    let rd = fs::read_dir(app.paths.usr.join("apache")).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("conf")) {
            continue;
        }
        let text = fs::read_to_string(&p).unwrap_or_default();
        let hit = text.lines().map(str::trim).filter(|l| !l.starts_with('#')).any(|l| {
            let mut words = l.split_whitespace();
            words.next().is_some_and(|w| w.eq_ignore_ascii_case("listen"))
                && words.next().is_some_and(|addr| addr.rsplit(':').next() == Some(port.to_string().as_str()))
        });
        if hit {
            return Some(e.file_name().to_string_lossy().into_owned());
        }
    }
    None
}

/// Set (or clear) the port on which a site is also served to the network.
pub fn set_port(app: &App, name: &str, port: Option<u16>) -> Result<()> {
    if let Some(p) = port {
        if let Some(problem) = port_problem(app, name, p) {
            return Err(anyhow!(problem));
        }
    }
    update_override(app, name, |e| match port {
        Some(p) => {
            e.insert("port".into(), json!(p));
        }
        None => {
            e.remove("port");
        }
    })
}

/// Pin a site to a PHP version (`None` = follow the main PHP).
pub fn set_php(app: &App, name: &str, php: Option<&str>) -> Result<()> {
    if let Some(v) = php {
        check_php(app, v)?;
    }
    update_override(app, name, |e| set_field(e, "php", php.map(|v| json!(v))))
}

fn check_php(app: &App, v: &str) -> Result<()> {
    if !safe_file_name(v) || !app.versions("php").iter().any(|x| x.name == v) {
        return Err(anyhow!("{v} isn't an installed PHP version."));
    }
    Ok(())
}

fn env_value(env: &[(String, String)]) -> Option<Value> {
    (!env.is_empty()).then(|| Value::Object(env.iter().map(|(k, v)| (k.clone(), json!(v))).collect()))
}

/// Set a site's environment values (empty = none).
pub fn set_env(app: &App, name: &str, env: &[(String, String)]) -> Result<()> {
    if let Some(p) = env_problem(env) {
        return Err(anyhow!(p));
    }
    update_override(app, name, |e| set_field(e, "env", env_value(env)))
}

/// `.env.<name>` files in a project (file names only, never their contents), without `.env`
/// and `.env.example`. Laravel looks for them next to `artisan`, the project folder.
pub fn env_files(project: &Path) -> Vec<String> {
    let Ok(rd) = fs::read_dir(project) else { return vec![] };
    let mut out: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().to_string_lossy().strip_prefix(".env.").map(str::to_string))
        .filter(|n| !n.is_empty() && n != "example")
        .collect();
    out.sort();
    out
}

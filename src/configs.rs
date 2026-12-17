//! Renders every config file from the embedded templates on each start and reload.
//!
//! Generated files are disposable. To customize:
//!   * add lines to usr/php.ini, usr/my.ini, usr/redis.conf (appended),
//!   * drop *.conf files in usr/apache/ or usr/nginx/ (included last),
//!   * or put a template in usr/templates/ (same relative path) to replace the built-in one.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};
use minijinja::{AutoEscape, Environment, UndefinedBehavior};
use serde_json::{json, Value};

use crate::assets;
use crate::core::App;
use crate::services::{mysql_data_dir, php_pool_ports};
use crate::sites::Site;
use crate::util::{fwd, read_text, write_if_changed};
use crate::versions::Version;

pub const APACHE_MODULES: &[&str] = &[
    // MPM/unixd only exist on Linux builds (used by tests); Windows has them built in.
    "mpm_prefork",
    "unixd",
    "access_compat",
    "actions",
    "alias",
    "allowmethods",
    "auth_basic",
    "authn_core",
    "authn_file",
    "authz_core",
    "authz_groupfile",
    "authz_host",
    "authz_user",
    "autoindex",
    "deflate",
    "dir",
    "env",
    "expires",
    "filter",
    "headers",
    "include",
    "lbmethod_byrequests",
    "log_config",
    "mime",
    "negotiation",
    "proxy",
    "proxy_balancer",
    "proxy_fcgi",
    "proxy_http",
    "proxy_wstunnel",
    "rewrite",
    "setenvif",
    "slotmem_shm",
    "socache_shmcb",
    "ssl",
    "vhost_alias",
];

pub const DEFAULT_EXTENSIONS: &[&str] = &[
    "bz2",
    "curl",
    "exif",
    "fileinfo",
    "gd",
    "gettext",
    "intl",
    "mbstring",
    "mysqli",
    "openssl",
    "pdo_mysql",
    "pdo_pgsql",
    "pdo_sqlite",
    "pgsql",
    "soap",
    "sockets",
    "sodium",
    "sqlite3",
    "xsl",
    "zip",
];

const ZEND_EXTENSIONS: &[&str] = &["opcache", "xdebug"];

/// (path, module name) of Apache's PHP module if the PHP build has one (thread-safe builds).
pub fn php_apache_module(app: &App, v: Option<&Version>) -> Option<(PathBuf, &'static str)> {
    let active;
    let v = match v {
        Some(v) => v,
        None => {
            active = app.active("php")?;
            &active
        }
    };
    [("php8apache2_4.dll", "php_module"), ("php7apache2_4.dll", "php7_module")]
        .iter()
        .map(|(dll, name)| (v.path.join(dll), *name))
        .find(|(p, _)| p.exists())
}

/// Where a PHP version's php.ini goes: next to php.exe for devstack's own versions (so `php` on
/// PATH finds it), under etc/php/<version>/ for Laragon's, whose folders devstack never writes to.
pub fn php_ini_dir(app: &App, v: &Version) -> PathBuf {
    if v.external {
        app.paths.etc.join("php").join(&v.name)
    } else {
        v.path.clone()
    }
}

pub fn php_available_extensions(v: &Version) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(v.path.join("ext"))
        .map(|rd| {
            rd.flatten()
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    name.strip_prefix("php_").and_then(|n| n.strip_suffix(".dll")).map(str::to_string)
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort();
    out
}

pub fn php_enabled_extensions(app: &App, v: &Version) -> Vec<String> {
    match app.settings.get(&format!("php.extensions.{}", v.series())) {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        _ => DEFAULT_EXTENSIONS.iter().map(|s| s.to_string()).collect(),
    }
}

fn php_extension_lines(app: &App, v: &Version) -> (Vec<String>, Vec<String>) {
    let available: HashSet<String> = php_available_extensions(v).into_iter().collect();
    let mut exts: Vec<String> = php_enabled_extensions(app, v)
        .into_iter()
        .filter(|e| available.contains(e) && !ZEND_EXTENSIONS.contains(&e.as_str()))
        .collect();
    // Older PHP builds load exif only after mbstring.
    exts.sort_by_key(|e| (e != "mbstring", e.clone()));
    let mut zend = vec![];
    if available.contains("opcache") {
        zend.push("opcache".to_string()); // PHP <= 8.4; 8.5 has OPcache built in
    }
    if app.settings.bool("php.xdebug") && available.contains("xdebug") {
        zend.push("xdebug".to_string());
    }
    (exts, zend)
}

fn environment(usr: PathBuf) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_trim_blocks(true);
    env.set_lstrip_blocks(true);
    env.set_keep_trailing_newline(true);
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_auto_escape_callback(|_| AutoEscape::None);
    // {{ x | php }}: safe inside a single-quoted PHP string (a path with an apostrophe, …).
    env.add_filter("php", |v: String| v.replace('\\', "\\\\").replace('\'', "\\'"));
    env.set_loader(move |name| {
        let p = usr.join(name);
        if p.is_file() {
            return fs::read_to_string(&p).map(Some).map_err(|e| {
                minijinja::Error::new(minijinja::ErrorKind::InvalidOperation, format!("{}: {e}", p.display()))
            });
        }
        Ok(assets::template(name).map(str::to_string))
    });
    env
}

#[test]
fn dashboard_uses_the_same_urls_as_the_site_list() {
    let env = environment(PathBuf::from("assets/templates"));
    let sites = [
        json!({"name":"o'brien", "host":"shop.test", "url":crate::sites::web_url("shop.test", true, 8443)}),
        json!({"name":"docs", "host":"docs.test", "url":crate::sites::web_url("docs.test", false, 8080)}),
    ];
    let page = env
        .get_template("dashboard/index.php.j2")
        .unwrap()
        .render(json!({
            "sites": sites, "www":"www", "hostname_template":"{name}.test", "phpmyadmin_dir":"", "mailpit_ui":8025,
        }))
        .unwrap();
    assert!(page.contains("https://shop.test:8443") && page.contains("http://docs.test:8080"));
    assert!(page.contains(r"o\'brien") && page.contains("e($s['url'])"));
}

/// Ports for the templates, always as numbers: a hand-edited settings.json can't put text
/// (and with it extra config lines) where a port goes.
fn ports(app: &App) -> Value {
    let defaults = crate::settings::defaults();
    let mut out = serde_json::Map::new();
    if let Some(o) = app.settings.get("ports").as_object() {
        for (k, v) in o {
            if defaults["ports"].get(k).is_some() {
                out.insert(k.clone(), json!(app.settings.port(k)));
            } else if let Some(n) = v.as_u64().and_then(|n| u16::try_from(n).ok()) {
                out.insert(k.clone(), json!(n));
            }
        }
    }
    Value::Object(out)
}

/// Settings that end up on one config line, with line breaks and control characters removed.
fn one_line(v: Value) -> Value {
    match v {
        Value::String(s) => Value::String(s.chars().filter(|c| !c.is_control()).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, one_line(v))).collect()),
        other => other,
    }
}

/// A PHP size ("512M", "1G", "128K", "1048576", or -1 for no limit). Sizes also reach Nginx
/// (`client_max_body_size`), where anything else could add config text.
pub fn valid_size(s: &str) -> bool {
    let s = s.trim();
    s == "-1"
        || (!s.is_empty() && s.len() <= 12 && {
            let digits = s.trim_end_matches(['K', 'M', 'G', 'k', 'm', 'g']);
            !digits.is_empty() && digits.len() + 1 >= s.len() && digits.chars().all(|c| c.is_ascii_digit())
        })
}

/// The php settings for the templates: one line each, sizes checked (an invalid size falls
/// back to the default), max_execution_time a number.
fn php_settings(app: &App) -> Value {
    let defaults = crate::settings::defaults();
    let mut php = one_line(app.settings.get("php"));
    if let Some(o) = php.as_object_mut() {
        for k in ["memory_limit", "upload_max_filesize", "post_max_size"] {
            let ok = o.get(k).and_then(Value::as_str).is_some_and(valid_size);
            if !ok {
                o.insert(k.into(), defaults["php"][k].clone());
            }
        }
        let secs = app.settings.u64("php.max_execution_time", 300);
        o.insert("max_execution_time".into(), json!(secs));
        let tz = o.get("timezone").and_then(Value::as_str).unwrap_or("UTC").to_string();
        let tz_ok = !tz.is_empty()
            && tz.len() <= 64
            && tz.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '_' | '-' | '+'));
        o.insert("timezone".into(), json!(if tz_ok { tz } else { "UTC".to_string() }));
    }
    php
}

/// What php.ini needs to know about one PHP version.
fn php_version_context(app: &App, v: &Version) -> Value {
    let (exts, zend) = php_extension_lines(app, v);
    json!({
        "php_ext_dll": v.key() < vec![7, 2],
        "php_modern_precision": v.key() >= vec![7, 1],
        "php_dir": fwd(&v.path),
        "php_ini_dir": fwd(php_ini_dir(app, v)),
        "php_extensions": exts,
        "php_zend_extensions": zend,
    })
}

/// This computer's name, if it is a plain host name: the catch-all site answers to it too, so
/// http://my-pc/ works from the network. A website can't claim that name for itself.
fn computer_name() -> String {
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default().to_lowercase();
    let plain = !name.is_empty() && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if plain {
        name
    } else {
        String::new()
    }
}

fn pma_secret(app: &App) -> Result<String> {
    let sec = app.secrets.str("phpmyadmin_secret");
    if !sec.is_empty() {
        return Ok(sec);
    }
    let sec = crate::util::random_hex(32); // phpMyAdmin wants exactly 32 characters
    app.secrets.set("phpmyadmin_secret", json!(sec))?;
    Ok(sec)
}

pub fn context(app: &App, sites: &[Site]) -> Result<Value> {
    let p = &app.paths();
    let s = &app.settings;
    let dir = |tool: &str| app.active(tool).map(|v| fwd(&v.path)).unwrap_or_default();
    let php = app.active("php");
    let (exts, zend) = php.as_ref().map(|v| php_extension_lines(app, v)).unwrap_or_default();
    let module = php_apache_module(app, php.as_ref());
    let apache_modules: Vec<&str> = match app.active("apache") {
        Some(v) => APACHE_MODULES
            .iter()
            .copied()
            .filter(|m| v.path.join("modules").join(format!("mod_{m}.so")).exists())
            .collect(),
        None => vec![],
    };
    let cacert = p.ssl.join("cacert.pem");
    let pools = crate::services::extra_pools(app, sites);
    let pool_of = |s: &Site| -> String {
        s.php
            .as_deref()
            .and_then(|pin| pools.iter().find(|p| p.version.name == pin))
            .map(|p| p.slug.clone())
            .unwrap_or_default()
    };
    Ok(json!({
        "root": fwd(&p.root), "www": fwd(&p.www), "etc": fwd(&p.etc), "logs": fwd(&p.logs),
        "tmp": fwd(&p.tmp), "data": fwd(&p.data), "usr": fwd(&p.usr), "ssl_dir": fwd(&p.ssl),
        "dashboard_dir": fwd(p.etc.join("dashboard")),
        "ports": ports(app),
        "computer_name": computer_name(),
        // Web servers listen on 127.0.0.1 only, unless the user lets other devices in.
        // Listening everywhere would let anyone on the same Wi-Fi browse www/ (incl. .env files).
        "bind": if s.bool("lan_access") { "" } else { "127.0.0.1:" },
        "ssl": s.bool("ssl"),
        "localhost_cert": fwd(p.ssl.join("sites").join("localhost.crt")),
        "localhost_key": fwd(p.ssl.join("sites").join("localhost.key")),
        "sites": sites.iter().map(|x| json!({
            "name": x.name, "host": x.host, "url": x.url(), "aliases": x.aliases, "docroot": fwd(&x.docroot),
            "ssl": x.ssl, "cert": x.cert, "key": x.key,
            "proxy": x.proxy.map(|p| format!("http://127.0.0.1:{p}")).unwrap_or_default(),
            // The extra PHP pool this site runs on ("" = the main PHP), and its environment
            // values (validated by sites::env_problem: no quotes, backslashes, $ or %).
            "pool": pool_of(x),
            // The site's own network port (0 = none): served there on every interface.
            "port": x.port.unwrap_or(0),
            "env": x.env.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "php_pools": pools.iter().filter(|p| !p.ports.is_empty()).map(|p| json!({"slug": p.slug, "ports": p.ports})).collect::<Vec<_>>(),
        "site_ports": sites.iter().filter_map(|x| x.port).collect::<Vec<_>>(),
        "php": php_settings(app),
        // Nginx's limit for a request body: PHP's "-1" (no limit) is "0" there.
        "nginx_body_size": match s.str("php.upload_max_filesize").trim() {
            "-1" => "0".to_string(),
            v if valid_size(v) => v.to_string(),
            _ => "256M".to_string(),
        },
        // PHP 7.0/7.1 only understand "extension=php_curl.dll", not "extension=curl".
        "php_ext_dll": php.as_ref().is_some_and(|v| v.key() < vec![7, 2]),
        // serialize_precision = -1 exists since PHP 7.1.
        "php_modern_precision": php.as_ref().is_none_or(|v| v.key() >= vec![7, 1]),
        "php_ports": php_pool_ports(app),
        "hostname_template": app.hostname_template(),
        "cacert": if cacert.exists() { fwd(&cacert) } else { String::new() },
        "mailpit_smtp": s.port("mailpit_smtp"),
        "mailpit_ui": s.port("mailpit_ui"),
        "mysql_port": s.port("mysql"),
        "mysql_password": app.secrets.str("mysql_root_password"),
        "phpmyadmin_secret": pma_secret(app)?,
        "usr_php_ini": read_text(&p.usr.join("php.ini")),
        "usr_my_ini": read_text(&p.usr.join("my.ini")),
        "usr_redis_conf": read_text(&p.usr.join("redis.conf")),
        "apache_dir": dir("apache"), "nginx_dir": dir("nginx"), "php_dir": dir("php"),
        "php_ini_dir": php.as_ref().map(|v| fwd(php_ini_dir(app, v))).unwrap_or_default(),
        "mysql_dir": dir("mysql"), "phpmyadmin_dir": dir("phpmyadmin"),
        "apache_modules": apache_modules,
        "php_extensions": exts,
        "php_zend_extensions": zend,
        "php_apache_module": module.as_ref().map(|(p, _)| fwd(p)).unwrap_or_default(),
        "php_apache_module_name": module.as_ref().map(|(_, n)| *n).unwrap_or_default(),
        "mysql_data": app.active("mysql").map(|v| fwd(mysql_data_dir(app, &v))).unwrap_or_default(),
    }))
}

/// (service id, template, target file) for everything that should be generated.
pub fn outputs(app: &App) -> Vec<(&'static str, &'static str, PathBuf)> {
    let p = &app.paths();
    let mut out = vec![("dashboard", "dashboard/index.php.j2", p.etc.join("dashboard").join("index.php"))];
    if app.active("apache").is_some() {
        out.push(("apache", "apache/httpd.conf.j2", p.etc.join("apache").join("httpd.conf")));
        out.push(("apache", "apache/sites.conf.j2", p.etc.join("apache").join("sites.conf")));
    }
    if app.active("nginx").is_some() {
        out.push(("nginx", "nginx/nginx.conf.j2", p.etc.join("nginx").join("nginx.conf")));
        out.push(("nginx", "nginx/sites.conf.j2", p.etc.join("nginx").join("sites.conf")));
    }
    if let Some(php) = app.active("php") {
        out.push(("php", "php/php.ini.j2", php_ini_dir(app, &php).join("php.ini")));
    }
    // The extra pools' php.ini files are rendered separately (`generate`), one per version.
    if app.active("mysql").is_some() {
        out.push(("mysql", "mysql/my.ini.j2", p.etc.join("mysql").join("my.ini")));
        out.push(("mysql-client", "mysql/client.cnf.j2", p.etc.join("mysql").join("client.cnf")));
    }
    if app.active("redis").is_some() {
        out.push(("redis", "redis/redis.conf.j2", p.data.join("redis").join("redis.conf")));
    }
    if let Some(pma) = app.active("phpmyadmin") {
        out.push(("phpmyadmin", "phpmyadmin/config.inc.php.j2", pma.path.join("config.inc.php")));
    }
    out
}

/// Render everything. Returns the ids of services whose config changed.
pub fn generate(app: &App, sites: &[Site]) -> Result<HashSet<String>> {
    app.secrets.refresh()?;
    let ctx = context(app, sites)?;
    let env = environment(app.paths.usr.join("templates"));
    let mut changed = HashSet::new();
    for (sid, template, target) in outputs(app) {
        let text =
            env.get_template(template).and_then(|t| t.render(&ctx)).with_context(|| format!("rendering {template}"))?;
        let write =
            if matches!(sid, "mysql-client" | "phpmyadmin") { crate::util::write_private } else { write_if_changed };
        if write(&target, &text)? {
            changed.insert(sid.to_string());
        }
    }
    // Every extra pool runs its own version with that version's php.ini (extensions are per
    // series, PHP 7.0/7.1 need full DLL names, ...). Changed ids are "php:<version>".
    let main = app.active("php").map(|v| v.name);
    for pool in crate::services::extra_pools(app, sites) {
        if Some(&pool.version.name) == main.as_ref() {
            continue;
        }
        let mut c = ctx.clone();
        if let (Some(obj), Value::Object(extra)) = (c.as_object_mut(), php_version_context(app, &pool.version)) {
            obj.extend(extra);
        }
        let text = env.get_template("php/php.ini.j2").and_then(|t| t.render(&c)).context("rendering php/php.ini.j2")?;
        if write_if_changed(&php_ini_dir(app, &pool.version).join("php.ini"), &text)? {
            changed.insert(format!("php:{}", pool.version.name));
        }
    }
    if changed.contains("php") && php_apache_module(app, None).is_some() {
        changed.insert("apache".into()); // Apache embeds PHP, so php.ini changes need a restart
    }
    Ok(changed)
}

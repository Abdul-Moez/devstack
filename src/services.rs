//! One type per managed program. The [`Service`] trait's default methods do the generic work
//! (port checks, spawning, health checks, stopping); each service only says what's specific.
//!
//! To add a service: implement `Service`, add it to [`all`], add its executable to
//! `versions::TOOLS`, and a default to `settings::defaults()` (services + ports).

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::json;

use crate::core::App;
use crate::error::{service_err, DsError};
use crate::procs::{alive, kill_tree, listening, port_open, port_owner, record, spawn, wait_exit};
use crate::settings::ProcRec;
use crate::util::{command, exe, fwd, path_sep, run, run_logged, tail, IS_WIN};
use crate::versions::Version;
use crate::Log;

pub fn describe_ports(ports: &[u16]) -> String {
    match ports.len() {
        0 => String::new(),
        1 => format!(" on port {}", ports[0]),
        n if n > 2 && ports.windows(2).all(|w| w[1] == w[0] + 1) => format!(" on ports {}-{}", ports[0], ports[n - 1]),
        _ => format!(" on ports {}", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")),
    }
}

pub trait Service: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn tool(&self) -> &'static str;
    /// Start order (stop runs in reverse).
    fn order(&self) -> u32 {
        50
    }
    /// Databases are never killed without asking.
    fn database(&self) -> bool {
        false
    }
    fn start_timeout(&self) -> u64 {
        20
    }
    fn stop_timeout(&self) -> u64 {
        15
    }

    fn version(&self, app: &App) -> Option<Version> {
        app.active(self.tool())
    }
    fn installed(&self, app: &App) -> bool {
        self.version(app).is_some()
    }
    fn enabled(&self, app: &App) -> bool {
        app.settings.bool(&format!("services.{}", self.id()))
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set(&format!("services.{}", self.id()), json!(on))
    }

    fn ports(&self, _app: &App) -> Vec<u16> {
        vec![]
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>>;
    fn env(&self, _app: &App, _v: &Version) -> Option<HashMap<String, String>> {
        None
    }
    fn cwd(&self, _app: &App, v: &Version) -> PathBuf {
        v.path.clone()
    }
    /// Create folders, initialize data. Runs before every start.
    fn prepare(&self, _app: &App, _v: &Version, _log: Log) -> Result<()> {
        Ok(())
    }
    /// Fail if the generated config is invalid.
    fn check_config(&self, _app: &App, _v: &Version) -> Result<()> {
        Ok(())
    }
    /// Ask the program to shut down. Ok(true) if the request was sent.
    fn clean_stop(&self, _app: &App, _v: &Version) -> Result<bool> {
        Ok(false)
    }
    /// Add info (e.g. the port) to process records after spawning.
    fn annotate(&self, _app: &App, _recs: &mut [ProcRec]) {}

    fn log_path(&self, app: &App, i: usize, n: usize) -> PathBuf {
        if n <= 1 {
            app.paths.logs.join(format!("{}.log", self.id()))
        } else {
            app.paths.logs.join(format!("{}-{i}.log", self.id()))
        }
    }

    fn records(&self, app: &App) -> Vec<ProcRec> {
        app.state.procs(self.id())
    }
    fn running(&self, app: &App) -> bool {
        self.records(app).iter().any(alive)
    }
    fn status(&self, app: &App) -> String {
        generic_status(self, app)
    }
    fn start(&self, app: &App, log: Log) -> Result<()> {
        generic_start(self, app, log)
    }
    fn stop(&self, app: &App, log: Log, force: bool) -> Result<()> {
        generic_stop(self, app, log, force)
    }
    fn restart(&self, app: &App, log: Log) -> Result<()> {
        self.stop(app, log, false)?;
        self.start(app, log)
    }
    fn reload(&self, app: &App, log: Log) -> Result<()> {
        self.restart(app, log)
    }
}

pub fn generic_status<S: Service + ?Sized>(s: &S, app: &App) -> String {
    if !s.installed(app) {
        return "not installed".into();
    }
    let recs = s.records(app);
    let up = recs.iter().filter(|r| alive(r)).count();
    if up == 0 {
        "stopped".into()
    } else if up == recs.len() {
        "running".into()
    } else {
        "degraded".into()
    }
}

pub fn full_env<S: Service + ?Sized>(s: &S, app: &App, v: &Version) -> Option<HashMap<String, String>> {
    s.env(app, v).map(|extra| crate::util::env_with(&extra))
}

pub fn generic_start<S: Service + ?Sized>(s: &S, app: &App, log: Log) -> Result<()> {
    if s.running(app) {
        log(&format!("{} is already running", s.name()));
        return Ok(());
    }
    let v = s.version(app).ok_or_else(|| service_err(format!("{} is not installed. Add it on the Install page.", s.name())))?;
    let table = listening();
    for p in s.ports(app) {
        if let Some(owner) = port_owner(p, &table) {
            return Err(DsError::PortInUse { sid: s.id().into(), name: s.name().into(), port: p, owner }.into());
        }
    }
    s.prepare(app, &v, log)?;
    s.check_config(app, &v)?;
    let env = full_env(s, app, &v);
    let cmds = s.commands(app, &v);
    let n = cmds.len();
    let mut recs = Vec::new();
    for (i, cmd) in cmds.iter().enumerate() {
        match spawn(cmd, &s.cwd(app, &v), env.as_ref(), &s.log_path(app, i, n)) {
            Ok(r) => recs.push(r),
            Err(e) => {
                abort(s, app, &recs);
                return Err(e);
            }
        }
    }
    s.annotate(app, &mut recs);
    app.state.set_procs(s.id(), &recs)?;
    wait_ready(s, app, &recs, n)?;
    log(&format!("{} {} started{}", s.name(), v.number(), describe_ports(&s.ports(app))));
    Ok(())
}

fn abort<S: Service + ?Sized>(s: &S, app: &App, recs: &[ProcRec]) {
    for r in recs {
        kill_tree(r.pid, Duration::from_secs(5));
    }
    let _ = app.state.set_procs(s.id(), &[]);
}

fn wait_ready<S: Service + ?Sized>(s: &S, app: &App, recs: &[ProcRec], n: usize) -> Result<()> {
    let start = Instant::now();
    let ports = s.ports(app);
    let dead = |recs: &[ProcRec]| recs.iter().position(|r| !alive(r));
    while start.elapsed() < Duration::from_secs(s.start_timeout()) {
        if let Some(i) = dead(recs) {
            abort(s, app, recs);
            return Err(service_err(format!(
                "{} exited during startup. Last log lines:\n{}",
                s.name(),
                tail(&s.log_path(app, i, n), 20)
            )));
        }
        if ports.iter().all(|p| port_open(*p)) {
            thread::sleep(Duration::from_millis(750)); // catch programs that bind and then abort
            if let Some(i) = dead(recs) {
                abort(s, app, recs);
                return Err(service_err(format!(
                    "{} stopped right after starting. Last log lines:\n{}",
                    s.name(),
                    tail(&s.log_path(app, i, n), 20)
                )));
            }
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
    abort(s, app, recs);
    Err(service_err(format!(
        "{} did not become ready within {}s. Last log lines:\n{}",
        s.name(),
        s.start_timeout(),
        tail(&s.log_path(app, 0, n), 20)
    )))
}

pub fn generic_stop<S: Service + ?Sized>(s: &S, app: &App, log: Log, force: bool) -> Result<()> {
    let recs: Vec<ProcRec> = s.records(app).into_iter().filter(alive).collect();
    if recs.is_empty() {
        app.state.set_procs(s.id(), &[])?;
        return Ok(());
    }
    let mut sent = false;
    if let Some(v) = s.version(app) {
        match s.clean_stop(app, &v) {
            Ok(b) => sent = b,
            Err(e) => log(&format!("{}: clean shutdown failed: {e}", s.name())),
        }
    }
    if !(sent && wait_exit(&recs, Duration::from_secs(s.stop_timeout()))) {
        if s.database() && !force {
            return Err(DsError::NeedsForce {
                sid: s.id().to_string(),
                msg: format!(
                    "{} did not shut down cleanly. Force it to stop? Unsaved data may be lost (it will recover on next start).",
                    s.name()
                ),
            }
            .into());
        }
        for r in &recs {
            kill_tree(r.pid, Duration::from_secs(5));
        }
    }
    app.state.set_procs(s.id(), &[])?;
    log(&format!("{} stopped", s.name()));
    Ok(())
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn record_port(recs: &mut [ProcRec], port: u16) {
    if let Some(r) = recs.first_mut() {
        r.port = Some(port);
    }
}

/// The port a running single-process service was started on (recorded at start).
fn started_port<S: Service + ?Sized>(s: &S, app: &App) -> Option<u16> {
    s.records(app).iter().find(|r| alive(r)).and_then(|r| r.port)
}

/// The last `max` bytes of a message, cut on a character boundary.
fn last_bytes(msg: &str, max: usize) -> &str {
    let mut start = msg.len().saturating_sub(max);
    while !msg.is_char_boundary(start) {
        start += 1;
    }
    &msg[start..]
}

fn check(out: Result<crate::util::CmdOut>, what: &str) -> Result<()> {
    let out = out?;
    if out.ok() {
        Ok(())
    } else {
        Err(service_err(format!("{what} config test failed:\n{}", out.message())))
    }
}

// =========================================================================== Apache
pub struct Apache;

impl Apache {
    fn conf(app: &App) -> PathBuf {
        app.paths.etc.join("apache").join("httpd.conf")
    }
    fn args(app: &App, v: &Version) -> Vec<String> {
        vec!["-d".into(), fwd(&v.path), "-f".into(), fwd(Self::conf(app))]
    }
}

impl Service for Apache {
    fn id(&self) -> &'static str { "apache" }
    fn name(&self) -> &'static str { "Apache" }
    fn tool(&self) -> &'static str { "apache" }
    fn order(&self) -> u32 { 90 }

    fn enabled(&self, app: &App) -> bool {
        app.settings.str("web_server") == "apache"
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set("web_server", json!(if on { "apache" } else { "" }))
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        web_ports(app)
    }
    fn env(&self, app: &App, _v: &Version) -> Option<HashMap<String, String>> {
        // PHP's folder on PATH so the embedded PHP module's extension DLLs load.
        let php = app.active("php")?;
        let path = format!("{}{}{}", php.path.display(), path_sep(), std::env::var("PATH").unwrap_or_default());
        Some(HashMap::from([("PATH".to_string(), path)]))
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.tmp.join("apache"))?;
        Ok(())
    }
    fn check_config(&self, app: &App, v: &Version) -> Result<()> {
        let mut c = command(&v.exe, Self::args(app, v));
        c.arg("-t").current_dir(&v.path);
        if let Some(env) = full_env(self, app, v) {
            c.env_clear().envs(env);
        }
        check(run(c, secs(30)), "Apache")
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let mut a = vec![fwd(&v.exe)];
        a.extend(Self::args(app, v));
        a.push("-DFOREGROUND".into());
        vec![a]
    }
}

fn web_ports(app: &App) -> Vec<u16> {
    let mut p = vec![app.settings.port("http")];
    if app.settings.bool("ssl") {
        p.push(app.settings.port("https"));
    }
    // Plus each site's own network port ("port" in usr/sites.json).
    p.extend(app.sites().into_iter().filter_map(|s| s.port));
    p
}

// =========================================================================== Nginx
pub struct Nginx;

impl Nginx {
    fn args(app: &App) -> Vec<String> {
        vec!["-p".into(), format!("{}/", fwd(&app.paths.root)), "-c".into(), fwd(app.paths.etc.join("nginx").join("nginx.conf"))]
    }
    fn ctl(app: &App, v: &Version, extra: &[&str]) -> Result<crate::util::CmdOut> {
        let mut c = command(&v.exe, Self::args(app));
        c.args(extra).current_dir(&v.path);
        run(c, secs(30))
    }
}

impl Service for Nginx {
    fn id(&self) -> &'static str { "nginx" }
    fn name(&self) -> &'static str { "Nginx" }
    fn tool(&self) -> &'static str { "nginx" }
    fn order(&self) -> u32 { 90 }

    fn enabled(&self, app: &App) -> bool {
        app.settings.str("web_server") == "nginx"
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set("web_server", json!(if on { "nginx" } else { "" }))
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        web_ports(app)
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        for d in ["client_body", "proxy", "fastcgi", "uwsgi", "scgi"] {
            fs::create_dir_all(app.paths.tmp.join("nginx").join(d))?;
        }
        Ok(())
    }
    fn check_config(&self, app: &App, v: &Version) -> Result<()> {
        check(Self::ctl(app, v, &["-t"]), "Nginx")
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let mut a = vec![fwd(&v.exe)];
        a.extend(Self::args(app));
        if !IS_WIN {
            a.extend(["-g".to_string(), "daemon off;".to_string()]); // Windows nginx never daemonizes
        }
        vec![a]
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        Ok(Self::ctl(app, v, &["-s", "quit"])?.ok())
    }
    fn reload(&self, app: &App, log: Log) -> Result<()> {
        let Some(v) = self.version(app) else { return self.restart(app, log) };
        if !self.running(app) {
            return self.restart(app, log);
        }
        self.check_config(app, &v)?;
        if !Self::ctl(app, &v, &["-s", "reload"])?.ok() {
            return self.restart(app, log);
        }
        thread::sleep(Duration::from_millis(600)); // workers swap asynchronously after the signal
        log("Nginx reloaded");
        Ok(())
    }
}

// =========================================================================== PHP pool
/// A pool of php-cgi processes on consecutive ports. Nginx always uses it; Apache only when
/// the PHP build has no Apache module (non-thread-safe builds). Enabled automatically.
pub struct Php;

pub fn php_children(app: &App) -> u16 {
    u16::try_from(app.settings.u64("php.children", 10).clamp(4, 64)).unwrap_or(10)
}

/// The main pool's ports. While it runs they come from its process records (so a changed
/// `php.children` can't make the configs point at ports with no process behind them);
/// otherwise from the planned base and the current size.
pub fn php_pool_ports(app: &App) -> Vec<u16> {
    let recorded: Vec<u16> = Php.records(app).iter().filter(|r| alive(r)).filter_map(|r| r.port).collect();
    if !recorded.is_empty() {
        let mut p = recorded;
        p.sort_unstable();
        return p;
    }
    let base = app
        .state
        .value("php_port_base")
        .as_u64()
        .and_then(|b| u16::try_from(b).ok())
        .filter(|b| *b != 0)
        .unwrap_or_else(|| app.settings.port("php"));
    (0..php_children(app)).filter_map(|i| base.checked_add(i)).collect()
}

// ------------------------------------------------------------------ extra PHP pools
// A site can pin its own PHP ("php" in usr/sites.json). Every pinned version that differs from
// the main PHP runs as its own pool of php-cgi processes on a block of ports after the main
// pool. Records live under procs key "php:<version>", port blocks under state "php_pools".

/// Processes per extra pool (`php.site_children`, 1-32, default 4).
pub fn php_site_children(app: &App) -> u16 {
    u16::try_from(app.settings.u64("php.site_children", 4).clamp(1, 32)).unwrap_or(4)
}

/// "php-7.4.33-ts" -> "php_7_4_33_ts": the pool's name in Apache and Nginx configs.
pub fn pool_slug(version: &str) -> String {
    let s: String = version.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("php_{}", s.trim_start_matches("php_"))
}

fn pool_key(version: &str) -> String {
    format!("php:{version}")
}

/// One extra PHP version in use: its version, the sites on it, and its ports.
#[derive(Clone, Debug)]
pub struct ExtraPool {
    pub version: Version,
    pub slug: String,
    pub sites: Vec<String>,
    pub ports: Vec<u16>,
}

/// Sites pinned to a PHP version that isn't installed (they run on the main PHP).
pub fn missing_pins(app: &App, sites: &[crate::sites::Site]) -> Vec<(String, String)> {
    let installed: Vec<String> = app.versions("php").into_iter().map(|v| v.name).collect();
    sites.iter().filter_map(|s| s.php.clone().filter(|p| !installed.contains(p)).map(|p| (s.host.clone(), p))).collect()
}

/// The extra pools the sites need right now: one per distinct pinned, installed version that
/// isn't the main PHP. Empty when no web server is chosen.
pub fn extra_pools(app: &App, sites: &[crate::sites::Site]) -> Vec<ExtraPool> {
    if app.web().is_none() {
        return vec![];
    }
    let main = app.active("php").map(|v| v.name);
    let all = app.versions("php");
    let mut out: Vec<ExtraPool> = vec![];
    for s in sites {
        let Some(pin) = s.php.as_deref() else { continue };
        if Some(pin) == main.as_deref() {
            continue;
        }
        let Some(v) = all.iter().find(|v| v.name == pin) else { continue };
        match out.iter_mut().find(|p| p.version.name == pin) {
            Some(p) => p.sites.push(s.host.clone()),
            None => out.push(ExtraPool { version: v.clone(), slug: pool_slug(pin), sites: vec![s.host.clone()], ports: vec![] }),
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.version.key()));
    // Two folder names can give the same config name ("php-8.3.1-nts", "php-8.3.1.nts").
    let mut seen: Vec<String> = vec![];
    for p in &mut out {
        let mut n = 2;
        while seen.contains(&p.slug) {
            p.slug = format!("{}_{n}", pool_slug(&p.version.name));
            n += 1;
        }
        seen.push(p.slug.clone());
        p.ports = extra_pool_ports(app, &p.version.name);
    }
    out
}

fn pool_blocks(app: &App) -> serde_json::Map<String, serde_json::Value> {
    match app.state.value("php_pools") {
        serde_json::Value::Object(o) => o,
        _ => serde_json::Map::new(),
    }
}

/// A pool's ports: from its records while it runs, else its planned block.
pub fn extra_pool_ports(app: &App, version: &str) -> Vec<u16> {
    let recorded: Vec<u16> = app.state.procs(&pool_key(version)).iter().filter(|r| alive(r)).filter_map(|r| r.port).collect();
    if !recorded.is_empty() {
        let mut p = recorded;
        p.sort_unstable();
        return p;
    }
    let Some(base) = pool_blocks(app).get(version).and_then(serde_json::Value::as_u64).and_then(|b| u16::try_from(b).ok()) else {
        return vec![];
    };
    (0..php_site_children(app)).filter_map(|i| base.checked_add(i)).collect()
}

pub fn extra_pool_running(app: &App, version: &str) -> bool {
    app.state.procs(&pool_key(version)).iter().any(alive)
}

/// Versions that have pool records (running or not).
pub fn recorded_pools(app: &App) -> Vec<String> {
    match app.state.value("procs") {
        serde_json::Value::Object(o) => o.keys().filter_map(|k| k.strip_prefix("php:").map(str::to_string)).collect(),
        _ => vec![],
    }
}

/// Give every needed pool a stable block of ports before configs are generated: running pools
/// keep theirs, new ones get the lowest free block after the main pool. Blocks of pools that
/// are no longer needed and not running are freed.
pub fn php_plan_pools(app: &App, needed: &[String]) -> Result<()> {
    let mut blocks = pool_blocks(app);
    let size = php_site_children(app);
    let main = php_pool_ports(app);
    let start = main.iter().max().map_or_else(|| app.settings.port("php").saturating_add(php_children(app)), |m| m.saturating_add(1));
    blocks.retain(|v, _| needed.contains(v) || extra_pool_running(app, v));
    let table = listening();
    for v in needed {
        if extra_pool_running(app, v) {
            let ports = extra_pool_ports(app, v);
            if let Some(b) = ports.first() {
                blocks.insert(v.clone(), json!(b));
            }
            continue;
        }
        let taken: Vec<(u16, u16)> = blocks
            .iter()
            .filter(|(k, _)| *k != v)
            .filter_map(|(k, b)| {
                let b = u16::try_from(b.as_u64()?).ok()?;
                let n = if extra_pool_running(app, k) { u16::try_from(extra_pool_ports(app, k).len()).unwrap_or(size) } else { size };
                Some((b, b.saturating_add(n)))
            })
            .collect();
        let clashes = |base: u16| {
            let end = base.saturating_add(size);
            taken.iter().any(|(b, e)| base < *e && *b < end) || (base..end).any(|p| table.contains_key(&p) || main.contains(&p))
        };
        // A pool that was stopped (a restart) goes back to its own block when that is still
        // free, so the running web server's config stays right.
        let kept = blocks.get(v).and_then(serde_json::Value::as_u64).and_then(|b| u16::try_from(b).ok()).filter(|b| *b >= start && !clashes(*b));
        let mut base = kept.unwrap_or(start);
        while clashes(base) {
            if base.saturating_add(size) == u16::MAX {
                return Err(service_err("No free ports left for another PHP pool."));
            }
            base = base.saturating_add(1);
        }
        blocks.insert(v.clone(), json!(base));
    }
    app.state.put("php_pools", serde_json::Value::Object(blocks))
}

/// Start one extra pool on its planned block.
pub fn start_extra_pool(app: &App, pool: &ExtraPool, log: Log) -> Result<()> {
    if extra_pool_running(app, &pool.version.name) {
        return Ok(());
    }
    if pool.ports.is_empty() {
        return Err(service_err(format!("PHP {}: no ports planned for its pool.", pool.version.number())));
    }
    let table = listening();
    for p in &pool.ports {
        if let Some(owner) = port_owner(*p, &table) {
            return Err(service_err(format!("PHP {}: port {p} is already in use by {owner}.", pool.version.number())));
        }
    }
    let v = &pool.version;
    let env = full_env(&Php, app, v);
    let n = pool.ports.len();
    let launch = |i: usize, port: u16| -> Result<ProcRec> {
        let mut r = spawn(&php_command(app, v, port), &v.path, env.as_ref(), &pool_log(app, &v.name, i, n))?;
        r.port = Some(port);
        Ok(r)
    };
    let kill_all = |recs: &[ProcRec]| {
        for r in recs {
            kill_tree(r.pid, Duration::from_secs(5));
        }
    };
    // The first process alone, until it answers: a PHP build that never ran here sets up
    // shared state (OPcache) on its first start, and processes started at the same instant
    // were seen to die silently while racing for it.
    let mut recs = vec![launch(0, pool.ports[0])?];
    let first = Instant::now();
    while first.elapsed() < Duration::from_secs(10) && alive(&recs[0]) && !port_open(pool.ports[0]) {
        thread::sleep(Duration::from_millis(100));
    }
    for (i, port) in pool.ports.iter().enumerate().skip(1) {
        match launch(i, *port) {
            Ok(r) => recs.push(r),
            Err(e) => {
                kill_all(&recs);
                return Err(e);
            }
        }
    }
    app.state.set_procs(&pool_key(&v.name), &recs)?;
    let start = Instant::now();
    let mut retried = vec![false; n];
    while start.elapsed() < Duration::from_secs(15) {
        if let Some(i) = recs.iter().position(|r| !alive(r)) {
            // One more try for a member that died while starting; a second death is real.
            if !retried[i] {
                retried[i] = true;
                match launch(i, pool.ports[i]) {
                    Ok(r) => {
                        recs[i] = r;
                        app.state.set_procs(&pool_key(&v.name), &recs)?;
                        continue;
                    }
                    Err(e) => {
                        kill_all(&recs);
                        app.state.set_procs(&pool_key(&v.name), &[])?;
                        return Err(e);
                    }
                }
            }
            kill_all(&recs);
            app.state.set_procs(&pool_key(&v.name), &[])?;
            return Err(service_err(format!(
                "PHP {} exited during startup. Last log lines:\n{}",
                v.number(),
                tail(&pool_log(app, &v.name, i, n), 20)
            )));
        }
        if pool.ports.iter().all(|p| port_open(*p)) {
            log(&format!(
                "PHP {}: started {n} php-cgi processes for {} on ports {}",
                v.number(),
                pool.sites.join(", "),
                port_range(&pool.ports)
            ));
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    kill_all(&recs);
    app.state.set_procs(&pool_key(&v.name), &[])?;
    Err(service_err(format!("PHP {} did not become ready within 15s.", v.number())))
}

/// Stop one extra pool (php-cgi has no clean shutdown; it holds no data).
pub fn stop_extra_pool(app: &App, version: &str, log: Log) -> Result<()> {
    let key = pool_key(version);
    let recs: Vec<ProcRec> = app.state.procs(&key).into_iter().filter(alive).collect();
    for r in &recs {
        kill_tree(r.pid, Duration::from_secs(5));
    }
    app.state.set_procs(&key, &[])?;
    if !recs.is_empty() {
        log(&format!("PHP {}: pool stopped", crate::util::parse_version(version).unwrap_or_else(|| version.to_string())));
    }
    Ok(())
}

fn pool_log(app: &App, version: &str, i: usize, n: usize) -> PathBuf {
    let base = format!("php-{}", version.trim_start_matches("php-"));
    if n <= 1 {
        app.paths.logs.join(format!("{base}.log"))
    } else {
        app.paths.logs.join(format!("{base}-{i}.log"))
    }
}

/// "10997–11000", or a single port.
pub fn port_range(ports: &[u16]) -> String {
    match (ports.first(), ports.last()) {
        (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
        (Some(a), _) => a.to_string(),
        _ => String::new(),
    }
}

/// Restart dead members of the extra pools (the main pool is healed by `php_heal`).
fn heal_extra_pools(app: &App, log: Log) -> Result<usize> {
    let mut fixed = 0;
    for version in recorded_pools(app) {
        let key = pool_key(&version);
        let mut recs = app.state.procs(&key);
        if !recs.iter().any(alive) {
            continue;
        }
        let Some(v) = app.versions("php").into_iter().find(|v| v.name == version) else { continue };
        let env = full_env(&Php, app, &v);
        let n = recs.len();
        let mut here = 0;
        let mut failed = None;
        for (i, rec) in recs.iter_mut().enumerate() {
            if !alive(rec) {
                if let Some(port) = rec.port {
                    match spawn(&php_command(app, &v, port), &v.path, env.as_ref(), &pool_log(app, &version, i, n)) {
                        Ok(mut new) => {
                            new.port = Some(port);
                            *rec = new;
                            here += 1;
                        }
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
            }
        }
        if here > 0 {
            // Saved even when a later spawn failed: an unrecorded process would hold its port.
            app.state.set_procs(&key, &recs)?;
            log(&format!("PHP {}: restarted {here} pool process(es)", v.number()));
            fixed += here;
        }
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(fixed)
}

/// Pick the pool's base port before configs are generated.
pub fn php_plan_ports(app: &App) -> Result<()> {
    if Php.running(app) {
        return Ok(());
    }
    let mut base = app.settings.port("php");
    let n = php_children(app);
    let table = listening();
    if (base..base.saturating_add(n)).any(|p| table.contains_key(&p)) {
        base = app.settings.port("php_fallback");
    }
    app.state.put("php_port_base", json!(base))
}

pub fn php_in_apache(app: &App) -> bool {
    app.settings.str("web_server") == "apache" && crate::configs::php_apache_module(app, None).is_some()
}

fn php_command(app: &App, v: &Version, port: u16) -> Vec<String> {
    let ini = crate::configs::php_ini_dir(app, v).join("php.ini");
    vec![fwd(&v.exe), "-b".into(), format!("127.0.0.1:{port}"), "-c".into(), fwd(ini)]
}

/// Restart pool members that died, in the main pool and every extra pool. Called
/// periodically by the GUI. A pool with no live member at all is left alone: its records may
/// be from before a reboot, and starting PHP on its own would surprise the user.
pub fn php_heal(app: &App, log: Log) -> Result<usize> {
    let extra = heal_extra_pools(app, log).unwrap_or_else(|e| {
        log(&format!("PHP: couldn't restart a pool process: {e:#}"));
        0
    });
    Ok(extra + heal_main_pool(app, log)?)
}

fn heal_main_pool(app: &App, log: Log) -> Result<usize> {
    let mut recs = Php.records(app);
    if !recs.iter().any(alive) {
        return Ok(0);
    }
    let Some(v) = Php.version(app) else { return Ok(0) };
    let env = full_env(&Php, app, &v);
    let n = recs.len();
    let mut fixed = 0;
    let mut failed = None;
    for (i, rec) in recs.iter_mut().enumerate() {
        if !alive(rec) {
            if let Some(port) = rec.port {
                match spawn(&php_command(app, &v, port), &v.path, env.as_ref(), &Php.log_path(app, i, n)) {
                    Ok(mut new) => {
                        new.port = Some(port);
                        *rec = new;
                        fixed += 1;
                    }
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
        }
    }
    if fixed > 0 {
        app.state.set_procs("php", &recs)?;
        log(&format!("PHP: restarted {fixed} pool process(es)"));
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(fixed),
    }
}

impl Service for Php {
    fn id(&self) -> &'static str { "php" }
    fn name(&self) -> &'static str { "PHP" }
    fn tool(&self) -> &'static str { "php" }
    fn order(&self) -> u32 { 80 }
    fn start_timeout(&self) -> u64 { 15 }

    fn enabled(&self, app: &App) -> bool {
        match app.settings.str("web_server").as_str() {
            "nginx" => true,
            "apache" => !php_in_apache(app),
            _ => false,
        }
    }
    fn set_enabled(&self, _app: &App, _on: bool) -> Result<()> {
        Ok(()) // follows the web server choice
    }
    fn status(&self, app: &App) -> String {
        if !self.running(app) && self.installed(app) && php_in_apache(app) {
            return "in Apache".into();
        }
        generic_status(self, app)
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        php_pool_ports(app)
    }
    fn env(&self, app: &App, v: &Version) -> Option<HashMap<String, String>> {
        Some(HashMap::from([
            ("PHP_FCGI_MAX_REQUESTS".into(), app.settings.u64("php.max_requests", 0).to_string()),
            ("PHP_FCGI_CHILDREN".into(), "0".into()),
            ("PHPRC".into(), crate::configs::php_ini_dir(app, v).display().to_string()),
            ("PHP_INI_SCAN_DIR".into(), String::new()),
        ]))
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        for d in ["sessions", "uploads"] {
            fs::create_dir_all(app.paths.tmp.join("php").join(d))?;
        }
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        php_pool_ports(app).into_iter().map(|p| php_command(app, v, p)).collect()
    }
    fn annotate(&self, app: &App, recs: &mut [ProcRec]) {
        for (r, p) in recs.iter_mut().zip(php_pool_ports(app)) {
            r.port = Some(p);
        }
    }
}

// =========================================================================== MySQL / MariaDB
pub struct MySql;

pub fn mysql_is_mariadb(v: &Version) -> bool {
    v.path.join("bin").join(exe("mariadb-install-db")).exists() || v.path.join("bin").join(exe("mariadbd")).exists()
}

pub const VC2010_URL: &str = "https://download.microsoft.com/download/1/6/5/165255E7-1014-4D0A-B094-B6A430A6BFFC/vcredist_x64.exe";

/// MySQL 5.6 builds link against the Visual C++ 2010 runtime (newer ones use the current
/// one). Without it mysqld dies with a "MSVCR100.dll not found" popup; say so up front.
pub fn mysql_missing_runtime(v: &Version) -> Option<String> {
    if !IS_WIN || mysql_is_mariadb(v) || v.key() >= vec![5, 7] {
        return None;
    }
    let present = crate::winutil::system_dir().join("msvcr100.dll").exists();
    (!present).then(|| format!("{} needs the Visual C++ 2010 runtime (x64). Install it from {VC2010_URL}", v.name))
}

/// The data folder for this MySQL/MariaDB series: Laragon's matching folder when "Use
/// Laragon's databases" is on and it has one, else devstack's own data/<kind>-<series>.
pub fn mysql_data_dir(app: &App, v: &Version) -> PathBuf {
    let prefix = if mysql_is_mariadb(v) { "mariadb" } else { "mysql" };
    crate::laragon::data_dir(app, prefix, &v.series()).unwrap_or_else(|| app.paths.data.join(format!("{prefix}-{}", v.series())))
}

pub fn mysql_client_cnf(app: &App) -> PathBuf {
    app.paths.etc.join("mysql").join("client.cnf")
}

/// First existing tool among `names` in the version's bin folder.
pub fn mysql_bin(v: &Version, names: &[&str]) -> PathBuf {
    for n in names {
        let p = v.path.join("bin").join(exe(n));
        if p.exists() {
            return p;
        }
    }
    v.path.join("bin").join(exe(names[0]))
}

impl MySql {
    fn ini(app: &App) -> PathBuf {
        app.paths.etc.join("mysql").join("my.ini")
    }
}

impl Service for MySql {
    fn id(&self) -> &'static str { "mysql" }
    fn name(&self) -> &'static str { "MySQL" }
    fn tool(&self) -> &'static str { "mysql" }
    fn order(&self) -> u32 { 10 }
    fn database(&self) -> bool { true }
    fn start_timeout(&self) -> u64 { 90 }
    fn stop_timeout(&self) -> u64 { 60 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("mysql")]
    }
    fn prepare(&self, app: &App, v: &Version, log: Log) -> Result<()> {
        if let Some(msg) = mysql_missing_runtime(v) {
            return Err(service_err(msg));
        }
        fs::create_dir_all(app.paths.tmp.join("mysql"))?;
        let dd = mysql_data_dir(app, v);
        crate::laragon::check_data_version(app, v, &dd)?;
        if dd.exists() {
            return Ok(());
        }
        log(&format!("Initializing {} {} data folder (first run, can take a minute)…", self.name(), v.series()));
        if let Some(parent) = dd.parent() {
            fs::create_dir_all(parent)?;
        }
        if !mysql_is_mariadb(v) && v.key() < vec![5, 7] {
            // MySQL 5.6 and older have no --initialize; the zip ships a ready data folder.
            let template = v.path.join("data");
            if !template.join("mysql").is_dir() {
                return Err(service_err(format!("{} has no data folder to start from.", v.name)));
            }
            crate::util::copy_dir(&template, &dd).inspect_err(|_| {
                let _ = fs::remove_dir_all(&dd);
            })?;
            return Ok(());
        }
        let c = if mysql_is_mariadb(v) {
            command(mysql_bin(v, &["mariadb-install-db", "mysql_install_db"]), [format!("--datadir={}", dd.display())])
        } else {
            command(&v.exe, [format!("--defaults-file={}", Self::ini(app).display()), "--initialize-insecure".into(), "--console".into()])
        };
        let mut c = c;
        c.current_dir(&v.path);
        let out = run(c, secs(600))?;
        if !out.ok() {
            let _ = fs::remove_dir_all(&dd);
            let msg = out.message();
            return Err(service_err(format!("{} initialization failed:\n{}", self.name(), last_bytes(&msg, 3000))));
        }
        if !app.secrets.str("mysql_root_password").is_empty() {
            log("New data folder: root password is empty again.");
            app.secrets.set("mysql_root_password", json!(""))?;
            app.generate_locked(log)?; // runs inside start: the operation lock is held
        }
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        vec![vec![fwd(&v.exe), format!("--defaults-file={}", Self::ini(app).display()), "--console".into()]]
    }
    fn annotate(&self, app: &App, recs: &mut [ProcRec]) {
        record_port(recs, self.ports(app)[0]);
    }
    /// Shuts down on the port MySQL was started with: after a port change in Settings the
    /// regenerated client.cnf already names the new one.
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        let port = started_port(self, app).unwrap_or_else(|| self.ports(app)[0]);
        let c = command(
            mysql_bin(v, &["mysqladmin", "mariadb-admin"]),
            [
                format!("--defaults-extra-file={}", mysql_client_cnf(app).display()),
                "--host=127.0.0.1".into(),
                format!("--port={port}"),
                "shutdown".into(),
            ],
        );
        Ok(run(c, secs(30))?.ok())
    }
}

// =========================================================================== PostgreSQL
pub struct Postgres;

pub fn pg_data_dir(app: &App, v: &Version) -> PathBuf {
    crate::laragon::data_dir(app, "postgresql", &v.major()).unwrap_or_else(|| app.paths.data.join(format!("postgresql-{}", v.major())))
}

impl Postgres {
    fn bin(v: &Version, name: &str) -> PathBuf {
        v.path.join("bin").join(exe(name))
    }
    fn ctl_log(app: &App) -> PathBuf {
        app.paths.logs.join("postgresql-ctl.log")
    }
}

impl Service for Postgres {
    fn id(&self) -> &'static str { "postgresql" }
    fn name(&self) -> &'static str { "PostgreSQL" }
    fn tool(&self) -> &'static str { "postgresql" }
    fn order(&self) -> u32 { 10 }
    fn database(&self) -> bool { true }
    fn start_timeout(&self) -> u64 { 60 }
    fn stop_timeout(&self) -> u64 { 60 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("postgresql")]
    }
    fn commands(&self, _app: &App, _v: &Version) -> Vec<Vec<String>> {
        vec![] // started through pg_ctl, see start()
    }
    fn prepare(&self, app: &App, v: &Version, log: Log) -> Result<()> {
        let dd = pg_data_dir(app, v);
        if dd.exists() {
            return Ok(());
        }
        log(&format!("Initializing PostgreSQL {} data folder (first run)…", v.major()));
        let mut c = command(Self::bin(v, "initdb"), ["-D".to_string(), dd.display().to_string(), "-U".into(), "postgres".into(),
                                                    "-A".into(), "trust".into(), "-E".into(), "UTF8".into(), "--no-locale".into()]);
        c.current_dir(&v.path);
        let out = run(c, secs(600))?;
        if !out.ok() {
            let _ = fs::remove_dir_all(&dd);
            return Err(service_err(format!("initdb failed:\n{}", out.message())));
        }
        let mut conf = fs::OpenOptions::new().append(true).open(dd.join("postgresql.conf"))?;
        use std::io::Write;
        writeln!(conf, "\n# devstack: your settings go in usr/postgresql.conf\ninclude_if_exists = '../../usr/postgresql.conf'")?;
        Ok(())
    }
    fn start(&self, app: &App, log: Log) -> Result<()> {
        // pg_ctl handles running from an admin account; postgres.exe alone refuses to.
        if self.running(app) {
            log("PostgreSQL is already running");
            return Ok(());
        }
        let v = self.version(app).ok_or_else(|| service_err("PostgreSQL is not installed. Add it on the Install page."))?;
        let port = self.ports(app)[0];
        if let Some(owner) = port_owner(port, &listening()) {
            return Err(DsError::PortInUse { sid: self.id().into(), name: self.name().into(), port, owner }.into());
        }
        self.prepare(app, &v, log)?;
        let dd = pg_data_dir(app, &v);
        let mut c = command(Self::bin(&v, "pg_ctl"), [
            "start".to_string(), "-w".into(), "-t".into(), "60".into(), "-D".into(), dd.display().to_string(),
            "-l".into(), self.log_path(app, 0, 1).display().to_string(),
            "-o".into(), format!("-p {port} -c listen_addresses=127.0.0.1"),
        ]);
        c.current_dir(&v.path);
        if run_logged(c, &Self::ctl_log(app), secs(90))? != 0 {
            return Err(service_err(format!(
                "PostgreSQL failed to start:\n{}\n{}",
                tail(&Self::ctl_log(app), 10),
                tail(&self.log_path(app, 0, 1), 10)
            )));
        }
        let pid: u32 = fs::read_to_string(dd.join("postmaster.pid"))?
            .lines()
            .next()
            .and_then(|l| l.trim().parse().ok())
            .filter(|p| *p != 0)
            .ok_or_else(|| service_err("PostgreSQL started, but its postmaster.pid couldn't be read; stop it with pg_ctl."))?;
        let mut rec = record(pid);
        rec.port = Some(port);
        app.state.set_procs(self.id(), &[rec])?;
        log(&format!("PostgreSQL {} started on port {port}", v.number()));
        Ok(())
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        let mut c = command(Self::bin(v, "pg_ctl"), ["stop".to_string(), "-D".into(), pg_data_dir(app, v).display().to_string(),
                                                      "-m".into(), "fast".into(), "-w".into()]);
        c.current_dir(&v.path);
        Ok(run_logged(c, &Self::ctl_log(app), secs(90))? == 0)
    }
}

// =========================================================================== MongoDB
/// Not marked as a database: mongod has no CLI shutdown on Windows. A hard stop is safe
/// because WiredTiger journals every write and recovers on the next start.
pub struct Mongo;

impl Service for Mongo {
    fn id(&self) -> &'static str { "mongodb" }
    fn name(&self) -> &'static str { "MongoDB" }
    fn tool(&self) -> &'static str { "mongodb" }
    fn order(&self) -> u32 { 15 }
    fn start_timeout(&self) -> u64 { 60 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("mongodb")]
    }
    fn prepare(&self, app: &App, v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.data.join(format!("mongodb-{}", v.major())))?;
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        vec![vec![fwd(&v.exe), "--dbpath".into(), fwd(app.paths.data.join(format!("mongodb-{}", v.major()))),
                  "--port".into(), self.ports(app)[0].to_string(), "--bind_ip".into(), "127.0.0.1".into()]]
    }
}

// =========================================================================== Redis
pub struct Redis;

impl Service for Redis {
    fn id(&self) -> &'static str { "redis" }
    fn name(&self) -> &'static str { "Redis" }
    fn tool(&self) -> &'static str { "redis" }
    fn order(&self) -> u32 { 20 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("redis")]
    }
    fn cwd(&self, app: &App, _v: &Version) -> PathBuf {
        app.paths.data.join("redis")
    }
    fn commands(&self, _app: &App, v: &Version) -> Vec<Vec<String>> {
        // redis.conf is generated into data/redis/ and loaded by relative path, because some
        // Windows builds of Redis don't understand C:/ paths.
        vec![vec![fwd(&v.exe), "redis.conf".into()]]
    }
    fn annotate(&self, app: &App, recs: &mut [ProcRec]) {
        record_port(recs, self.ports(app)[0]);
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        let cli = v.path.join(exe("redis-cli"));
        if !cli.exists() {
            return Ok(false);
        }
        let port = started_port(self, app).unwrap_or_else(|| self.ports(app)[0]);
        let _ = run(command(cli, ["-h".to_string(), "127.0.0.1".into(), "-p".into(), port.to_string(), "shutdown".into()]), secs(15));
        Ok(true)
    }
}

// =========================================================================== Memcached
pub struct Memcached;

impl Service for Memcached {
    fn id(&self) -> &'static str { "memcached" }
    fn name(&self) -> &'static str { "Memcached" }
    fn tool(&self) -> &'static str { "memcached" }
    fn order(&self) -> u32 { 20 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("memcached")]
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        vec![vec![fwd(&v.exe), "-l".into(), "127.0.0.1".into(), "-p".into(), self.ports(app)[0].to_string(),
                  "-m".into(), app.settings.u64("memcached.memory_mb", 64).to_string()]]
    }
}

// =========================================================================== Mailpit
pub struct Mailpit;

impl Service for Mailpit {
    fn id(&self) -> &'static str { "mailpit" }
    fn name(&self) -> &'static str { "Mailpit" }
    fn tool(&self) -> &'static str { "mailpit" }
    fn order(&self) -> u32 { 30 }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("mailpit_smtp"), app.settings.port("mailpit_ui")]
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.data.join("mailpit"))?;
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let p = self.ports(app);
        vec![vec![fwd(&v.exe), "--smtp".into(), format!("127.0.0.1:{}", p[0]), "--listen".into(), format!("127.0.0.1:{}", p[1]),
                  "--database".into(), fwd(app.paths.data.join("mailpit").join("mailpit.db"))]]
    }
}

/// Every service, in start order.
pub fn all() -> Vec<Box<dyn Service>> {
    let mut v: Vec<Box<dyn Service>> = vec![
        Box::new(MySql), Box::new(Postgres), Box::new(Mongo), Box::new(Redis), Box::new(Memcached),
        Box::new(Mailpit), Box::new(Php), Box::new(Apache), Box::new(Nginx),
    ];
    v.sort_by_key(|s| s.order());
    v
}

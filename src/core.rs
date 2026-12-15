//! [`App`] ties everything together. The CLI and the GUI both drive it.
//!
//! Locking: public operations that change running services take `op_lock` so the GUI's
//! background jobs never run two of them at once. Internal `*_inner` functions assume the
//! lock is held, which is how operations call each other without deadlocking.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use anyhow::{anyhow, Result};
use serde_json::{json, Value};

use crate::error::{service_err, DsError};
use crate::paths::{find_root, Paths};
use crate::services::{self, php_plan_ports, Service};
use crate::settings::{defaults, secret_defaults, JsonStore, State};
use crate::sites::{self, Site};
use crate::util::{fwd, path_sep, IS_WIN};
use crate::versions::{self, Version};
use crate::{configs, hosts, share, ssl, updates, winutil, Log};

/// Tools a project can pin to its own version.
pub const PROJECT_TOOLS: &[&str] = &["php", "mysql", "postgresql", "nodejs", "python"];

/// Tools exposed on PATH (via bin/current/<tool> junctions) and the subfolders that hold executables.
pub const PATH_TOOLS: &[(&str, &[&str])] = &[
    ("php", &[""]), ("composer", &[""]), ("nodejs", &[""]), ("python", &["", "Scripts"]), ("git", &["cmd"]),
    ("go", &["bin"]), ("mysql", &["bin"]), ("postgresql", &["bin"]), ("mongodb", &["bin"]), ("ngrok", &[""]), ("redis", &[""]),
];

thread_local! {
    /// See `App::with_versions_memo`.
    static VERSIONS_MEMO: std::cell::RefCell<Option<HashMap<String, Vec<Version>>>> = const { std::cell::RefCell::new(None) };
}

pub struct App {
    /// Folders derived from the root. `www` is the startup value; use [`App::paths`] for the
    /// current one (it can change in Settings).
    pub paths: Paths,
    pub settings: JsonStore,
    pub secrets: JsonStore,
    pub state: State,
    services: Vec<Box<dyn Service>>,
    op_lock: Mutex<()>,
}

impl App {
    pub fn new(root: Option<PathBuf>) -> Result<Self> {
        // Config files need absolute paths, so a relative --root is resolved here.
        let root = match root {
            Some(r) => {
                fs::create_dir_all(&r)?;
                r.canonicalize().map(crate::paths::strip_verbatim).unwrap_or(r)
            }
            None => find_root(),
        };
        let mut paths = Paths::new(root);
        fs::create_dir_all(&paths.root)?;
        let settings = JsonStore::open(paths.settings_file.clone(), defaults())?;
        if !settings.exists() {
            settings.save()?;
        }
        paths.set_www(&settings.str("www_dir"));
        paths.ensure()?;
        let secrets = JsonStore::open(paths.usr.join("secrets.json"), secret_defaults())?;
        let state = State::open(paths.tmp.join("state.json"))?;
        Ok(App { paths, settings, secrets, state, services: services::all(), op_lock: Mutex::new(()) })
    }

    pub fn lock(&self) -> MutexGuard<'_, ()> {
        self.op_lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The operation lock if nothing else holds it (background maintenance uses this).
    pub fn try_lock(&self) -> Option<MutexGuard<'_, ()>> {
        match self.op_lock.try_lock() {
            Ok(g) => Some(g),
            // A panic while the lock was held poisons it; the guard still works, and treating
            // it as busy would stop PHP healing for the rest of the session.
            Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// Paths with the current projects folder.
    pub fn paths(&self) -> Paths {
        let mut p = self.paths.clone();
        p.set_www(&self.settings.str("www_dir"));
        p
    }

    pub fn log_line(&self, msg: &str) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(self.paths.logs.join("devstack.log")) {
            let _ = writeln!(f, "{} {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    }

    // ------------------------------------------------------------------ lookups
    pub fn services(&self) -> &[Box<dyn Service>] {
        &self.services
    }

    pub fn svc(&self, id: &str) -> &dyn Service {
        self.services.iter().find(|s| s.id() == id).map(|b| b.as_ref()).unwrap_or_else(|| panic!("unknown service {id}"))
    }

    pub fn find_svc(&self, id: &str) -> Result<&dyn Service> {
        self.services.iter().find(|s| s.id() == id).map(|b| b.as_ref()).ok_or_else(|| anyhow!("Unknown service '{id}'"))
    }

    pub fn service_for_tool(&self, tool: &str) -> Option<&dyn Service> {
        self.services.iter().find(|s| s.tool() == tool).map(|b| b.as_ref())
    }

    /// Installed versions, newest first: devstack's own plus Laragon's (when that's turned on).
    pub fn versions(&self, tool: &str) -> Vec<Version> {
        if let Some(hit) = VERSIONS_MEMO.with(|m| m.borrow().as_ref().and_then(|m| m.get(tool).cloned())) {
            return hit;
        }
        let mut all = versions::list(&self.paths.bin, tool);
        for v in crate::laragon::versions(self, tool) {
            if !all.iter().any(|x| x.name == v.name) {
                all.push(v);
            }
        }
        versions::sort(&mut all);
        VERSIONS_MEMO.with(|m| {
            if let Some(m) = m.borrow_mut().as_mut() {
                m.insert(tool.to_string(), all.clone());
            }
        });
        all
    }

    /// Run `f` with each tool's version list read from disk at most once, on this thread only
    /// (the window's snapshot asks for the same lists dozens of times). Other threads, such as
    /// an install finishing meanwhile, always read the folders afresh.
    pub fn with_versions_memo<R>(&self, f: impl FnOnce() -> R) -> R {
        VERSIONS_MEMO.with(|m| *m.borrow_mut() = Some(HashMap::new()));
        let r = f();
        VERSIONS_MEMO.with(|m| *m.borrow_mut() = None);
        r
    }

    pub fn versions_root(&self, tool: &str) -> PathBuf {
        versions::root(&self.paths.bin, tool)
    }

    /// The version in use: the active project's choice for this tool, else the default.
    pub fn active(&self, tool: &str) -> Option<Version> {
        let all = self.versions(tool);
        if let Some(wanted) = self.project_versions().get(tool) {
            if let Some(v) = all.iter().find(|v| &v.name == wanted) {
                return Some(v.clone());
            }
        }
        let wanted = self.settings.str(&format!("versions.{tool}"));
        all.iter().find(|v| v.name == wanted).cloned().or_else(|| all.into_iter().next())
    }

    /// The default version (what's used when no project is chosen).
    pub fn default_version(&self, tool: &str) -> Option<Version> {
        let all = self.versions(tool);
        let wanted = self.settings.str(&format!("versions.{tool}"));
        all.iter().find(|v| v.name == wanted).cloned().or_else(|| all.into_iter().next())
    }

    /// The chosen project, if any.
    pub fn project(&self) -> Option<String> {
        self.state.value("project")["name"].as_str().map(str::to_string)
    }

    /// Versions the chosen project uses (empty with no project). Stored in tmp/state.json when
    /// the project is chosen, so every lookup doesn't re-read usr/sites.json.
    pub fn project_versions(&self) -> BTreeMap<String, String> {
        serde_json::from_value(self.state.value("project")["versions"].clone()).unwrap_or_default()
    }

    pub fn sites(&self) -> Vec<Site> {
        sites::discover(self)
    }

    /// The host name template in use: the setting if it is valid, else {name}.test.
    pub fn hostname_template(&self) -> String {
        sites::template_or_default(&self.settings.str("hostname_template"))
    }

    pub fn web(&self) -> Option<&dyn Service> {
        match self.settings.str("web_server").as_str() {
            w @ ("apache" | "nginx") => Some(self.svc(w)),
            _ => None,
        }
    }

    // ------------------------------------------------------------------ config
    fn prepare_ssl(&self, sites: &mut [Site], log: Log) -> Result<bool> {
        // The CA is limited to the zones the sites live in; widen it first if a site needs that.
        let mut hosts: Vec<String> = vec![];
        for s in sites.iter().filter(|s| s.ssl) {
            hosts.push(s.host.clone());
            hosts.extend(s.aliases.iter().cloned());
        }
        let template = self.hostname_template();
        let suffix = template.split_once("{name}.").map(|(_, rest)| rest.to_string()).unwrap_or_default();
        if ssl::ensure_ca_covers(&self.paths, &hosts, &suffix)? {
            log("The local certificate authority was made again (it only vouches for your local host names). Trust it once more: Tools > Trust the local CA.");
        }
        let mut changed = ssl::ensure_cert(&self.paths, "localhost", &["localhost".into(), "127.0.0.1".into()])?.2;
        for s in sites.iter_mut().filter(|s| s.ssl) {
            let mut names = vec![s.host.clone(), format!("*.{}", s.host)];
            names.extend(s.aliases.iter().cloned());
            let (crt, key, ch) = ssl::ensure_cert(&self.paths, &s.host, &names)?;
            s.cert = fwd(crt);
            s.key = fwd(key);
            changed |= ch;
        }
        Ok(changed)
    }

    fn generate_with_sites(&self, log: Log) -> Result<(HashSet<String>, Vec<Site>)> {
        let mut sites = self.sites();
        let ssl_changed = if self.settings.bool("ssl") { self.prepare_ssl(&mut sites, log)? } else { false };
        let mut changed = configs::generate(self, &sites)?;
        if ssl_changed {
            changed.insert("apache".into());
            changed.insert("nginx".into());
        }
        self.mark_dirty(&changed);
        Ok((changed, sites))
    }

    /// Render all configs. Returns ids of configs that changed. Takes the operation lock; a
    /// running service picks the change up at the next Reload (it is remembered as not
    /// applied yet, see `mark_dirty`).
    pub fn generate(&self, log: Log) -> Result<HashSet<String>> {
        let _g = self.lock();
        self.generate_locked(log)
    }

    /// `generate` for code that already holds the operation lock (a service's prepare step).
    pub(crate) fn generate_locked(&self, log: Log) -> Result<HashSet<String>> {
        Ok(self.generate_with_sites(log)?.0)
    }

    // ------------------------------------------------------------------ configs not applied yet
    /// Remember configs that changed while their service may be running with the old one.
    /// Reload applies them even when its own generate finds nothing new.
    fn mark_dirty(&self, ids: &HashSet<String>) {
        if ids.is_empty() {
            return;
        }
        let mut all = self.dirty();
        all.extend(ids.iter().cloned());
        let mut list: Vec<String> = all.into_iter().collect();
        list.sort();
        let _ = self.state.put("config_dirty", json!(list));
    }

    fn dirty(&self) -> HashSet<String> {
        self.state.value("config_dirty").as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    fn clear_dirty<'a>(&self, ids: impl IntoIterator<Item = &'a str>) {
        let mut all = self.dirty();
        let before = all.len();
        for id in ids {
            all.remove(id);
        }
        if all.len() != before {
            let mut list: Vec<String> = all.into_iter().collect();
            list.sort();
            let _ = self.state.put("config_dirty", json!(list));
        }
    }

    /// Everything that must happen before services start or reload. Returns the configs that
    /// changed now or earlier without being applied.
    fn prepare(&self, log: Log) -> Result<HashSet<String>> {
        if self.settings.bool("updates.cacert") && !self.paths.ssl.join("cacert.pem").exists() {
            if let Err(e) = updates::update_cacert(self, log) {
                log(&format!("Couldn't download cacert.pem ({e:#}); continuing without it."));
            }
        }
        // devstack's own folder ends up inside quoted paths in every config.
        let root = fwd(&self.paths.root);
        if root.chars().any(|c| c.is_control() || matches!(c, '"' | '$' | ';' | '{' | '}')) {
            return Err(service_err(format!(
                "devstack's folder ({root}) has a character web servers can't take in a path (\" $ ; {{ or }}). Move devstack to a folder without it."
            )));
        }
        php_plan_ports(self)?;
        let needed: Vec<String> = services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect();
        services::php_plan_pools(self, &needed)?;
        let (_, sites) = self.generate_with_sites(log)?;
        for (host, pin) in services::missing_pins(self, &sites) {
            log(&format!("WARNING: {host} is set to {pin}, which isn't installed; it runs on the main PHP."));
        }
        let names: Vec<String> = sites.iter().flat_map(|s| std::iter::once(s.host.clone()).chain(s.aliases.iter().cloned())).collect();
        if let Err(e) = hosts::sync(self, &names, log) {
            log(&format!("WARNING: {e:#}"));
        }
        self.rebuild_links();
        Ok(self.dirty())
    }

    // ------------------------------------------------------------------ extra PHP pools
    fn web_running(&self) -> bool {
        self.web().is_some_and(|w| w.running(self))
    }

    /// Start the extra PHP pools the sites need (while a web server runs). Failures are
    /// logged: one broken pool must not keep the other sites from being served.
    fn start_pools(&self, log: Log) {
        if !self.web_running() {
            return;
        }
        for p in services::extra_pools(self, &self.sites()) {
            self.start_pool(&p, log);
        }
    }

    /// Stop pools no site needs any more (or every pool when no web server runs).
    fn stop_unneeded_pools(&self, log: Log) -> Result<()> {
        let needed: Vec<String> = if self.web_running() {
            services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect()
        } else {
            vec![]
        };
        for v in services::recorded_pools(self) {
            if !needed.contains(&v) && services::extra_pool_running(self, &v) {
                services::stop_extra_pool(self, &v, log)?;
                log(&format!("PHP {}: no site needs this pool now", crate::util::parse_version(&v).unwrap_or(v.clone())));
            } else if !needed.contains(&v) {
                services::stop_extra_pool(self, &v, &|_| {})?; // forget stale records
            }
        }
        Ok(())
    }

    fn stop_all_pools(&self, log: Log) -> Result<()> {
        for v in services::recorded_pools(self) {
            services::stop_extra_pool(self, &v, log)?;
        }
        Ok(())
    }

    /// Restart the pools whose php.ini changed or whose size no longer matches the setting.
    fn restart_changed_pools(&self, changed: &HashSet<String>, log: Log) -> Result<()> {
        let size = usize::from(services::php_site_children(self));
        let mut again = false;
        for v in services::recorded_pools(self) {
            if !services::extra_pool_running(self, &v) {
                continue;
            }
            let resized = services::extra_pool_ports(self, &v).len() != size;
            if changed.contains(&format!("php:{v}")) || resized {
                services::stop_extra_pool(self, &v, log)?;
                again = true;
            }
        }
        if again {
            let needed: Vec<String> = services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect();
            services::php_plan_pools(self, &needed)?;
            // Through generate_with_sites, never configs::generate on bare sites: only it
            // fills in the certificate paths (a config without them stops Apache).
            self.generate_with_sites(log)?;
        }
        Ok(())
    }

    /// Start a service, or, when it is already running with a config that changed since,
    /// apply that config. Clears the service's "not applied yet" mark only when it really
    /// picked the config up.
    fn start_or_apply(&self, s: &dyn Service, log: Log) -> Result<()> {
        if s.running(self) {
            if self.dirty().contains(s.id()) {
                log(&format!("Applying new config to {}…", s.name()));
                s.reload(self, log)?;
                self.clear_dirty([s.id()]);
            } else {
                log(&format!("{} is already running", s.name()));
            }
            return Ok(());
        }
        s.start(self, log)?;
        self.clear_dirty([s.id()]);
        Ok(())
    }

    /// Start one extra pool; a pool that starts reads its php.ini afresh.
    fn start_pool(&self, p: &services::ExtraPool, log: Log) {
        let was = services::extra_pool_running(self, &p.version.name);
        match services::start_extra_pool(self, p, log) {
            Ok(()) if !was => self.clear_dirty([format!("php:{}", p.version.name).as_str()]),
            Ok(()) => {}
            Err(e) => log(&format!("ERROR: {e:#}")),
        }
    }

    /// Reload the running services whose config changed and forget the marks that need no
    /// restart. Returns true if a service was reloaded.
    fn apply_dirty(&self, log: Log) -> bool {
        let changed = self.dirty();
        let mut touched = false;
        let mut applied: Vec<String> = vec![];
        for s in &self.services {
            if !changed.contains(s.id()) {
                continue;
            }
            if s.running(self) {
                touched = true;
                log(&format!("Applying new config to {}…", s.name()));
                match s.reload(self, log) {
                    Ok(()) => applied.push(s.id().into()),
                    Err(e) => log(&format!("ERROR: {e:#}")),
                }
            } else {
                applied.push(s.id().into()); // it reads the new config when it starts
            }
        }
        // Configs that belong to no service (dashboard, phpMyAdmin, client.cnf) need no
        // restart; a pool's php.ini mark is cleared when that pool (re)starts, or here when
        // the pool isn't running.
        let services: Vec<&str> = self.services.iter().map(|s| s.id()).collect();
        for id in changed.iter().filter(|id| !services.contains(&id.as_str())) {
            match id.strip_prefix("php:") {
                Some(v) if services::extra_pool_running(self, v) => {}
                _ => applied.push(id.clone()),
            }
        }
        self.clear_dirty(applied.iter().map(String::as_str));
        touched
    }

    /// The main php-cgi pool restarts here, not through the generic reload: its ports are
    /// planned again first (a bigger pool must not run into a site's own pool) and the web
    /// config is rendered again with the new ports.
    fn restart_main_pool_if_changed(&self, changed: &HashSet<String>, log: Log) -> Result<()> {
        let php = self.svc("php");
        if !php.running(self) {
            return Ok(());
        }
        let resized = services::php_pool_ports(self).len() != usize::from(services::php_children(self));
        if !(resized || changed.contains("php")) {
            return Ok(());
        }
        log("Applying new config to PHP…");
        php.stop(self, log, false)?;
        php_plan_ports(self)?;
        self.generate_with_sites(log)?;
        if php.enabled(self) {
            php.start(self, log)?;
        }
        self.clear_dirty(["php"]);
        Ok(())
    }

    // ------------------------------------------------------------------ lifecycle
    /// Start every enabled service. Returns the names of the ones that failed.
    pub fn start_all(&self, log: Log) -> Result<Vec<String>> {
        Ok(self.start_all_detailed(log)?.into_iter().map(|(_, name, _)| name).collect())
    }

    /// Like `start_all`, with (service id, name, error) for each service that failed.
    pub fn start_all_detailed(&self, log: Log) -> Result<Vec<(String, String, anyhow::Error)>> {
        let _g = self.lock();
        self.prepare(log)?;
        let mut failed = vec![];
        for s in &self.services {
            if !s.enabled(self) {
                continue;
            }
            if !s.installed(self) {
                log(&format!("{} is enabled but not installed; skipped (Install page).", s.name()));
                continue;
            }
            if matches!(s.id(), "apache" | "nginx") {
                // The extra pools first, so the web server's first requests find them.
                self.start_pools_for_web(log);
            }
            match self.start_or_apply(s.as_ref(), log) {
                Ok(()) => {}
                Err(e) => {
                    log(&format!("ERROR: {e:#}"));
                    failed.push((s.id().to_string(), s.name().to_string(), e));
                }
            }
        }
        if !self.web_running() {
            self.stop_all_pools(log)?;
        }
        Ok(failed)
    }

    /// Start the extra pools ahead of the web server (it isn't running yet).
    fn start_pools_for_web(&self, log: Log) {
        for p in services::extra_pools(self, &self.sites()) {
            self.start_pool(&p, log);
        }
    }

    /// Returns ids of databases that refused to stop cleanly (call again with force).
    pub fn stop_all(&self, log: Log, force: bool) -> Result<Vec<String>> {
        let _g = self.lock();
        let mut pending = vec![];
        for s in self.services.iter().rev() {
            if let Err(e) = s.stop(self, log, force) {
                match e.downcast_ref::<DsError>() {
                    Some(DsError::NeedsForce { sid, msg }) => {
                        pending.push(sid.clone());
                        log(msg);
                    }
                    _ => log(&format!("ERROR: {e:#}")),
                }
            }
            if matches!(s.id(), "apache" | "nginx") && !self.web_running() {
                self.stop_all_pools(log)?;
            }
        }
        self.stop_all_pools(log)?;
        share::stop(self, log)?;
        Ok(pending)
    }

    pub fn start(&self, id: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        self.start_inner(id, log)
    }

    fn start_inner(&self, id: &str, log: Log) -> Result<()> {
        let s = self.find_svc(id)?;
        self.prepare(log)?;
        let web = id == "apache" || id == "nginx";
        if web {
            self.sync_php_pool(log)?;
            self.start_pools_for_web(log);
        }
        let r = self.start_or_apply(s, log);
        if web && !s.running(self) {
            self.stop_all_pools(log)?;
        }
        if r.is_ok() && id == "php" && self.web_running() {
            self.apply_dirty(log); // the pool may sit on other ports than the web config says
        }
        r
    }

    /// Run the php-cgi pool only when the chosen web server needs it.
    fn sync_php_pool(&self, log: Log) -> Result<()> {
        let php = self.svc("php");
        if php.running(self) && !php.enabled(self) {
            php.stop(self, log, false)?;
        } else if php.enabled(self) && php.installed(self) && !php.running(self) {
            php.start(self, log)?;
        }
        Ok(())
    }

    pub fn stop(&self, id: &str, log: Log, force: bool) -> Result<()> {
        let _g = self.lock();
        self.find_svc(id)?.stop(self, log, force)?;
        if matches!(id, "apache" | "nginx") && !self.web_running() {
            self.stop_all_pools(log)?;
        }
        Ok(())
    }

    pub fn restart(&self, id: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        let s = self.find_svc(id)?;
        s.stop(self, log, false)?;
        self.prepare(log)?;
        s.start(self, log)?;
        self.clear_dirty([id]);
        if matches!(id, "apache" | "nginx") {
            self.start_pools(log);
        } else if id == "php" && self.web_running() {
            self.apply_dirty(log); // new ports reach the running web server
        }
        Ok(())
    }

    /// Restart one extra PHP pool (the PHP page's Restart button). The pool keeps its ports
    /// when they are still free; if it had to move, the web server is reloaded too.
    pub fn restart_pool(&self, version: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        if !self.web_running() {
            return Err(service_err("This PHP starts with the web server. Start the web server first."));
        }
        if !services::extra_pools(self, &self.sites()).iter().any(|p| p.version.name == version) {
            return Err(service_err(format!("No site uses {version} right now.")));
        }
        services::stop_extra_pool(self, version, &|_| {})?;
        self.reload_inner(log)?;
        if services::extra_pool_running(self, version) {
            log(&format!("PHP {}: pool restarted", crate::util::parse_version(version).unwrap_or_else(|| version.to_string())));
            Ok(())
        } else {
            Err(service_err(format!("The {version} pool didn't start again. The Logs page has the details.")))
        }
    }

    /// Regenerate configs/hosts/certs and restart only what changed.
    pub fn reload(&self, log: Log) -> Result<()> {
        let _g = self.lock();
        self.reload_inner(log)
    }

    fn reload_inner(&self, log: Log) -> Result<()> {
        let changed = self.prepare(log)?;
        // Pools first: a running pool with a new php.ini or size restarts, new pools start, so
        // the web server's new config finds them when it reloads.
        self.restart_main_pool_if_changed(&changed, log)?;
        self.restart_changed_pools(&changed, log)?;
        self.start_pools(log);
        let touched = self.apply_dirty(log);
        self.stop_unneeded_pools(log)?;
        if !touched {
            log("Reloaded");
        }
        Ok(())
    }

    // ------------------------------------------------------------------ changes
    /// Change the default version of a tool (and restart its service if it's running).
    pub fn switch_version(&self, tool: &str, name: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        if !self.versions(tool).iter().any(|v| v.name == name) {
            return Err(service_err(format!("{name} is not installed. Run 'ds versions {tool}'.")));
        }
        if let (Some(project), Some(theirs)) = (self.project(), self.project_versions().get(tool).cloned()) {
            // The chosen project decides this tool; only the default changes, for later.
            self.settings.set(&format!("versions.{tool}"), json!(name))?;
            log(&format!("Default {tool} is now {name}. Project {project} keeps using {theirs} until you choose another project."));
            return Ok(());
        }
        let svc = self.service_for_tool(tool);
        let was = svc.is_some_and(|s| s.running(self));
        if let (Some(s), true) = (svc, was) {
            s.stop(self, log, false)?;
        }
        let before = self.settings.str(&format!("versions.{tool}"));
        self.settings.set(&format!("versions.{tool}"), json!(name))?;
        if let Err(e) = self.reload_inner(log) {
            // Don't leave the service down: back to the version that worked, start it again.
            let _ = self.settings.set(&format!("versions.{tool}"), json!(before));
            if let (Some(s), true) = (svc, was) {
                let _ = self.prepare(log);
                if let Err(e2) = s.start(self, log) {
                    log(&format!("ERROR: {e2:#}"));
                }
            }
            return Err(e);
        }
        if let Some(s) = svc {
            if was && s.enabled(self) {
                s.start(self, log)?;
                self.clear_dirty([s.id()]);
                if matches!(s.id(), "apache" | "nginx") {
                    self.start_pools(log); // the reload above stopped them with the web server
                }
            }
        }
        if tool == "php" && self.web().map(|w| w.running(self)).unwrap_or(false) {
            self.sync_php_pool(log)?; // e.g. switched between ts and nts builds
        }
        if tool == "mysql" {
            if let Some(folder) = self.active("mysql").and_then(|v| services::mysql_data_dir(self, &v).file_name().map(|n| n.to_string_lossy().into_owned())) {
                log(&format!("Note: each MySQL series keeps its own data folder ({folder})."));
            }
        }
        log(&format!("{tool}: now using {name}"));
        Ok(())
    }

    // ------------------------------------------------------------------ projects
    /// Choose a project (a site with its own versions in usr/sites.json), or `None` for the
    /// default versions. Running services whose version changes are stopped and started again
    /// with the new one; the rest just get their configs refreshed. Start all afterwards uses
    /// the project's versions.
    pub fn set_project(&self, name: Option<&str>, log: Log) -> Result<()> {
        let _g = self.lock();
        let wanted: BTreeMap<String, String> = match name {
            None => BTreeMap::new(),
            Some(n) => {
                let site = self
                    .sites()
                    .into_iter()
                    .find(|s| s.name == n)
                    .ok_or_else(|| service_err(format!("There's no project called {n} in www.")))?;
                for (tool, v) in &site.versions {
                    if !self.versions(tool).iter().any(|x| &x.name == v) {
                        return Err(service_err(format!("{n} uses {v}, which isn't installed. Install it, or change the project's versions on the Sites page.")));
                    }
                }
                site.versions
            }
        };
        let after = |tool: &str| wanted.get(tool).cloned().or_else(|| self.default_version(tool).map(|v| v.name));
        let mut restart: Vec<&str> = vec![];
        for s in self.services.iter().rev() {
            if s.running(self) && s.version(self).map(|v| v.name) != after(s.tool()) {
                // A database that won't stop asks the user (NeedsForce). Nothing has changed
                // yet: start again what this loop already stopped, then hand the question on.
                if let Err(e) = s.stop(self, log, false) {
                    for id in restart.iter().rev() {
                        if let Err(e2) = self.find_svc(id).and_then(|s| s.start(self, log)) {
                            log(&format!("ERROR: {e2:#}"));
                        }
                    }
                    return Err(e);
                }
                restart.push(s.id());
            }
        }
        match name {
            Some(n) => self.state.put("project", json!({"name": n, "versions": wanted}))?,
            None => self.state.put("project", Value::Null)?,
        }
        // New php.ini, Apache's PHP module path, PATH links, … If that fails, what was stopped
        // above is started again (with whatever configs are on disk) before the error goes up.
        let reloaded = self.reload_inner(log);
        if reloaded.is_err() {
            for id in restart.iter().rev() {
                if let Err(e2) = self.find_svc(id).and_then(|s| s.start(self, log)) {
                    log(&format!("ERROR: {e2:#}"));
                }
            }
        }
        reloaded?;
        for id in restart.iter().rev() {
            let s = self.find_svc(id)?;
            if s.enabled(self) {
                s.start(self, log)?;
                if matches!(*id, "apache" | "nginx") {
                    self.start_pools(log);
                }
            }
        }
        if self.web_running() {
            self.sync_php_pool(log)?; // e.g. a project with a non-thread-safe PHP under Apache
            self.stop_unneeded_pools(log)?;
        }
        match name {
            Some(n) if wanted.is_empty() => log(&format!("Project {n} (it uses the default versions)")),
            Some(n) => log(&format!(
                "Project {n}: {}",
                wanted.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ")
            )),
            None => log("Using the default versions"),
        }
        Ok(())
    }

    /// Save a project's web folder and versions, then apply them: the web server picks up the
    /// folder, and if it's the chosen project its versions are switched to.
    pub fn save_project_settings(&self, name: &str, docroot: Option<&str>, versions: &BTreeMap<String, String>, log: Log) -> Result<()> {
        let mut set = self.sites().iter().find(|s| s.name == name).map(sites::SiteSettings::of).unwrap_or_default();
        set.docroot = docroot.map(str::to_string);
        set.versions = versions.clone();
        self.save_site(name, &set, log)
    }

    /// Save everything the Sites page edits for one site: web folder, project versions, its
    /// own PHP and its environment values; then apply them (reload, or switch to the project's
    /// versions if it is the chosen project). A site with its own PHP drops a project PHP
    /// version: its own always wins.
    pub fn save_site(&self, name: &str, set: &sites::SiteSettings, log: Log) -> Result<()> {
        let (docroot, php, env) = (set.docroot.as_deref(), set.php.as_deref(), set.env.as_slice());
        let before = self.sites().into_iter().find(|s| s.name == name);
        let host = before.as_ref().map(|s| s.host.clone()).unwrap_or_else(|| name.to_string());
        let mut versions = set.versions.clone();
        if php.is_some() {
            versions.remove("php");
        }
        // Everything is checked before anything is written, so a bad value saves nothing.
        if let Some(p) = sites::env_problem(env) {
            return Err(anyhow!(p));
        }
        if let Some(problem) = set.port.and_then(|p| sites::port_problem(self, name, p)) {
            return Err(anyhow!(problem));
        }
        sites::set_docroot(self, name, docroot)?;
        sites::set_versions(self, name, &versions)?;
        sites::set_php(self, name, php)?;
        sites::set_env(self, name, env)?;
        sites::set_port(self, name, set.port)?;
        if before.as_ref().and_then(|s| s.port) != set.port {
            match set.port {
                Some(p) => log(&format!("{host} is also served on port {p} to your network")),
                None => log(&format!("{host} is no longer served on a network port")),
            }
        }
        let old_php = before.as_ref().and_then(|s| s.php.clone());
        if old_php.as_deref() != php {
            match php {
                Some(v) => log(&format!("{host} now runs on PHP {}", crate::util::parse_version(v).unwrap_or_else(|| v.to_string()))),
                None => log(&format!("{host} follows the main PHP again")),
            }
        }
        if before.as_ref().map(|s| s.env.as_slice()) != Some(env) {
            let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
            log(&if names.is_empty() { format!("{host}: environment values removed") } else { format!("{host}: environment set ({})", names.join(", ")) });
        }
        log(&format!("Saved the settings for {name}"));
        if self.project().as_deref() == Some(name) {
            self.set_project(Some(name), log)
        } else {
            self.reload(log)
        }
    }

    /// Save a project's versions; if it's the chosen project, switch to them right away.
    pub fn save_project_versions(&self, name: &str, versions: &BTreeMap<String, String>, log: Log) -> Result<()> {
        sites::set_versions(self, name, versions)?;
        log(&format!("Saved the versions for {name}"));
        if self.project().as_deref() == Some(name) {
            self.set_project(Some(name), log)?;
        }
        Ok(())
    }

    pub fn set_web_server(&self, which: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        let old = self.web();
        let was = old.is_some_and(|o| o.running(self));
        if let (Some(o), true) = (old, was) {
            o.stop(self, log, false)?;
            self.stop_all_pools(log)?;
        }
        self.settings.set("web_server", json!(which))?;
        match self.web() {
            Some(new) if was => self.start_inner(new.id(), log)?,
            _ => {
                let php = self.svc("php");
                if php.running(self) && !php.enabled(self) {
                    php.stop(self, log, false)?;
                }
            }
        }
        log(&format!("Web server: {}", self.web().map(|w| w.name()).unwrap_or("none")));
        Ok(())
    }

    pub fn set_ssl(&self, on: bool, log: Log) -> Result<()> {
        let _g = self.lock();
        let web = self.web();
        let was = web.map(|w| w.running(self)).unwrap_or(false);
        if let (Some(w), true) = (web, was) {
            w.stop(self, log, false)?;
        }
        self.settings.set("ssl", json!(on))?;
        if let Err(e) = self.reload_inner(log) {
            let _ = self.settings.set("ssl", json!(!on));
            if let (Some(w), true) = (web, was) {
                let _ = self.prepare(log);
                if let Err(e2) = w.start(self, log) {
                    log(&format!("ERROR: {e2:#}"));
                }
                self.start_pools(log);
            }
            return Err(e);
        }
        if let (Some(w), true) = (web, was) {
            w.start(self, log)?;
            self.clear_dirty([w.id()]);
            self.start_pools(log);
        }
        Ok(())
    }

    /// Turn a PHP extension on or off for the main PHP (`version` None) or for one installed
    /// version (an extra pool's). Extensions are stored per series (8.4, 7.4), so every
    /// version of that series follows; only what uses that series restarts.
    pub fn toggle_extension(&self, ext: &str, on: bool, version: Option<&str>, log: Log) -> Result<()> {
        let _g = self.lock();
        let v = match version {
            None => self.active("php").ok_or_else(|| service_err("PHP is not installed."))?,
            Some(name) => {
                self.versions("php").into_iter().find(|v| v.name == name).ok_or_else(|| service_err(format!("{name} is not installed.")))?
            }
        };
        if ext == "xdebug" {
            self.settings.set("php.xdebug", json!(on))?;
        } else {
            let mut enabled = configs::php_enabled_extensions(self, &v);
            if on && !enabled.iter().any(|e| e == ext) {
                enabled.push(ext.to_string());
            }
            if !on {
                enabled.retain(|e| e != ext);
            }
            enabled.sort();
            self.settings.set(&format!("php.extensions.{}", v.series()), json!(enabled))?;
        }
        self.reload_inner(log)?;
        log(&format!("PHP extension {ext} {}", if on { "enabled" } else { "disabled" }));
        Ok(())
    }

    // ------------------------------------------------------------------ PATH / env
    pub fn rebuild_links(&self) {
        let cur = self.paths.bin.join("current");
        for (tool, _) in PATH_TOOLS {
            let link = cur.join(tool);
            let r = match self.active(tool) {
                Some(v) => winutil::make_link(&link, &v.path),
                None => winutil::remove_link(&link),
            };
            if let Err(e) = r {
                self.log_line(&format!("link {} failed: {e:#}", link.display()));
            }
        }
    }

    pub fn path_dirs(&self, via_links: bool) -> Vec<PathBuf> {
        let mut dirs = vec![];
        for (tool, subs) in PATH_TOOLS {
            let Some(v) = self.active(tool) else { continue };
            let base = if via_links { self.paths.bin.join("current").join(tool) } else { v.path.clone() };
            for s in *subs {
                dirs.push(if s.is_empty() { base.clone() } else { base.join(s) });
            }
        }
        dirs.push(self.paths.usr.join("composer").join("vendor").join("bin"));
        dirs
    }

    /// Environment for terminals, Composer and Quick app commands.
    pub fn tool_env(&self) -> HashMap<String, String> {
        let mut env: HashMap<String, String> = std::env::vars().collect();
        let path_key = env.keys().find(|k| k.eq_ignore_ascii_case("PATH")).cloned().unwrap_or_else(|| "PATH".into());
        let old = env.remove(&path_key).unwrap_or_default();
        let ours: Vec<String> = self.path_dirs(false).iter().map(|d| d.display().to_string()).collect();
        env.insert("PATH".into(), format!("{}{}{}", ours.join(path_sep()), path_sep(), old));
        env.insert("COMPOSER_HOME".into(), self.paths.usr.join("composer").display().to_string());
        if let Some(php) = self.active("php") {
            env.insert("PHPRC".into(), configs::php_ini_dir(self, &php).display().to_string());
        }
        env
    }

    pub fn add_to_path(&self, log: Log) -> Result<()> {
        self.rebuild_links();
        winutil::update_user_path(&self.path_dirs(true), &[])?;
        log("Added to your user PATH. Open a new terminal to use php, composer, node, mysql, ...");
        Ok(())
    }

    pub fn remove_from_path(&self, log: Log) -> Result<()> {
        let cur = self.paths.bin.join("current");
        let mut every: Vec<PathBuf> = vec![];
        for (t, subs) in PATH_TOOLS {
            for s in *subs {
                every.push(if s.is_empty() { cur.join(t) } else { cur.join(t).join(s) });
            }
        }
        every.push(self.paths.usr.join("composer").join("vendor").join("bin"));
        winutil::update_user_path(&[], &every)?;
        log("Removed from your user PATH");
        Ok(())
    }

    /// A terminal in www with every tool on PATH. Slow (it renders configs first): call it
    /// from a background job, never on the window's thread.
    pub fn open_terminal(&self) -> Result<()> {
        self.open_terminal_in(&self.paths().www)
    }

    /// A terminal in `folder` (a project) with every tool on PATH.
    pub fn open_terminal_in(&self, folder: &Path) -> Result<()> {
        let _ = self.generate(&|_| {}); // php.ini must exist for `php` in the terminal
        winutil::open_terminal(folder, &self.tool_env(), &self.settings.str("terminal"))
    }

    pub fn edit(&self, path: &Path) -> Result<()> {
        winutil::edit_file(path, &self.settings.str("editor"))
    }

    pub fn set_autostart(&self, on: bool) -> Result<()> {
        self.settings.set("run_on_startup", json!(on))?;
        winutil::set_autostart(if on { Some(winutil::gui_command(&self.paths.root)) } else { None }.as_deref())
    }

    // ------------------------------------------------------------------ diagnostics
    pub fn doctor(&self) -> Vec<(bool, String)> {
        let mut out = vec![(true, format!("devstack {}", crate::VERSION))];
        let table = crate::procs::listening();
        for s in &self.services {
            let v = s.version(self);
            if s.enabled(self) || v.is_some() {
                out.push((v.is_some(), format!("{}: {}{}", s.name(), v.as_ref().map(|v| v.name.clone()).unwrap_or_else(|| "not installed".into()),
                                                if s.enabled(self) { "" } else { " (disabled)" })));
            }
            if s.enabled(self) && v.is_some() && !s.running(self) {
                for p in s.ports(self).into_iter().take(2) {
                    if let Some(owner) = crate::procs::port_owner(p, &table) {
                        out.push((false, format!("Port {p} for {} is taken by {owner}", s.name())));
                    }
                }
            }
        }
        out.push((self.paths.ssl.join("cacert.pem").exists(), "cacert.pem present".into()));
        if self.settings.bool("ssl") && IS_WIN {
            match ssl::is_trusted(&self.paths) {
                Ok(t) => out.push((t, "Local CA trusted by Windows".into())),
                Err(e) => out.push((false, format!("Couldn't check CA trust: {e:#}"))),
            }
        }
        if IS_WIN {
            const VC_URL: &str = "https://aka.ms/vc14/vc_redist.x64.exe";
            // Apache Lounge's current (VS2026 / VS18) builds need a 14.50+ runtime.
            out.push(match winutil::vc_runtime_version() {
                Some((14, minor, bld)) if minor >= 50 => (true, format!("Visual C++ runtime 14.{minor}.{bld} installed")),
                Some((maj, minor, bld)) => (false, format!("Visual C++ runtime {maj}.{minor}.{bld} is too old for current Apache builds: update from {VC_URL}")),
                None => (false, format!("Visual C++ runtime missing: install it from {VC_URL}")),
            });
            if let Some(msg) = self.active("mysql").and_then(|v| services::mysql_missing_runtime(&v)) {
                out.push((false, msg));
            }
        }
        if self.active("ngrok").is_some() {
            out.push((!self.secrets.str("ngrok_authtoken").is_empty(), "ngrok authtoken set".into()));
        }
        // Sites with their own PHP.
        let sites = self.sites();
        for (host, pin) in services::missing_pins(self, &sites) {
            out.push((false, format!("{host} is set to {pin}, which isn't installed; it runs on the main PHP")));
        }
        for p in services::extra_pools(self, &sites) {
            if services::extra_pool_running(self, &p.version.name) {
                continue;
            }
            for port in &p.ports {
                if let Some(owner) = crate::procs::port_owner(*port, &table) {
                    out.push((false, format!("Port {port} for the PHP {} pool is taken by {owner}", p.version.number())));
                }
            }
        }
        for k in sites::skipped(self) {
            out.push((false, format!("{} is not served: {}", k.folder, k.reason)));
        }
        if winutil::others_can_write(&self.paths.root) == Some(true) {
            out.push((
                true,
                format!(
                    "Note: other Windows accounts on this PC can change files in {} (devstack's programs, passwords, databases). Fine on a PC only you use; on a shared one, move devstack into your user folder.",
                    self.paths.root.display()
                ),
            ));
        }
        out
    }
}

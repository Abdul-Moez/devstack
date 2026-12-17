//! [`App`] ties everything together. The CLI and the GUI both drive it.
//!
//! Locking: public operations that change running services take `op_lock` so the GUI's
//! background jobs never run two of them at once. Internal `*_inner` functions assume the
//! lock is held, which is how operations call each other without deadlocking.

mod apply;
mod configuration;
pub mod launch;
mod lifecycle;
mod preferences;
mod projects;
pub mod report;
mod switching;
use report::{Report, Step};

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
use crate::settings::{defaults, JsonStore, State};
use crate::sites::{self, Site};
use crate::util::{fwd, path_sep, IS_WIN};
use crate::versions::{self, Version};
use crate::{configs, hosts, share, ssl, updates, winutil, Log};

/// Tools a project can pin to its own version.
pub const PROJECT_TOOLS: &[&str] = &["php", "mysql", "postgresql", "nodejs", "python"];

/// Tools exposed on PATH (via bin/current/<tool> junctions) and the subfolders that hold executables.
pub const PATH_TOOLS: &[(&str, &[&str])] = &[
    ("php", &[""]),
    ("composer", &[""]),
    ("nodejs", &[""]),
    ("python", &["", "Scripts"]),
    ("git", &["cmd"]),
    ("go", &["bin"]),
    ("mysql", &["bin"]),
    ("postgresql", &["bin"]),
    ("mongodb", &["bin"]),
    ("ngrok", &[""]),
    ("redis", &[""]),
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
    pub secrets: crate::secrets::Secrets,
    pub state: State,
    services: Vec<Box<dyn Service>>,
    op_lock: Mutex<()>,
}

/// Undo only our own version selection. Other preferences may have changed during startup.
fn restore_version(settings: &mut Value, tool: &str, rejected: &str, previous: Option<Value>) -> Result<()> {
    let versions = settings
        .get_mut("versions")
        .and_then(Value::as_object_mut)
        .ok_or_else(|| anyhow!("Invalid versions setting"))?;
    if versions.get(tool) == previous.as_ref() {
        return Ok(());
    }
    if versions.get(tool).and_then(Value::as_str) != Some(rejected) {
        return Err(anyhow!("The {tool} preference was changed elsewhere."));
    }
    if let Some(v) = previous {
        versions.insert(tool.into(), v);
    } else {
        versions.remove(tool);
    }
    Ok(())
}

impl App {
    #[cfg(test)]
    pub(crate) fn preview(theme: &str, density: &str) -> Self {
        let paths = Paths::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join("preview-in-memory"));
        let mut base = defaults();
        base["appearance"]["theme"] = json!(theme);
        base["appearance"]["density"] = json!(density);
        Self {
            settings: JsonStore::memory(base),
            state: State::memory(),
            secrets: crate::secrets::Secrets::memory(),
            paths,
            services: vec![],
            op_lock: Mutex::new(()),
        }
    }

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
            settings.update(|_| Ok(()))?;
        }
        paths.set_www(&settings.str("www_dir"));
        paths.ensure()?;
        let secrets = crate::secrets::Secrets::open(paths.usr.join("secrets.json"))?;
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
        self.services
            .iter()
            .find(|s| s.id() == id)
            .map(|b| b.as_ref())
            .unwrap_or_else(|| panic!("unknown service {id}"))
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
        self.apply_preferences(&self.settings.snapshot(), &[("run_on_startup".into(), json!(on))], None, &|_| {})
    }

    // ------------------------------------------------------------------ diagnostics
    pub fn doctor(&self) -> Vec<(bool, String)> {
        let mut out = vec![(true, format!("devstack {}", crate::VERSION))];
        let table = crate::procs::listening();
        for s in &self.services {
            let v = s.version(self);
            if s.enabled(self) || v.is_some() {
                out.push((
                    v.is_some(),
                    format!(
                        "{}: {}{}",
                        s.name(),
                        v.as_ref().map(|v| v.name.clone()).unwrap_or_else(|| "not installed".into()),
                        if s.enabled(self) { "" } else { " (disabled)" }
                    ),
                ));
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
                    out.push((
                        false,
                        format!("Port {port} for the PHP {} pool is taken by {owner}", p.version.number()),
                    ));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_switch_restores_an_implicit_default_and_keeps_other_tools() {
        let mut settings = json!({"versions": {"php": "new", "mysql": "8.4"}});
        restore_version(&mut settings, "php", "new", None).unwrap();
        assert_eq!(settings, json!({"versions": {"mysql": "8.4"}}));
        restore_version(&mut settings, "php", "new", None).unwrap();
    }

    #[test]
    fn failed_switch_preserves_a_newer_choice() {
        let mut settings = json!({"versions": {"php": "new"}});
        restore_version(&mut settings, "php", "new", Some(json!("old"))).unwrap();
        assert_eq!(settings["versions"]["php"], "old");
        settings["versions"]["php"] = json!("chosen elsewhere");
        assert!(restore_version(&mut settings, "php", "new", Some(json!("old"))).is_err());
        assert_eq!(settings["versions"]["php"], "chosen elsewhere");
    }
}

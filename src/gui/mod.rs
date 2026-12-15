//! Tray icon + main window (eframe/egui). All real work happens in `core::App`; this module
//! wires the window and the tray to it and runs slow work on background threads.
//!
//! The window is a sidebar of pages (pages.rs) under a control strip, so nothing pops up over
//! anything else; the tray keeps the native right-click menu (menu.rs). The look lives in
//! theme.rs.
//!
//! The window thread never reads the disk, lists processes or touches the network while
//! drawing: everything the pages show comes from a `Snapshot` built on a background thread
//! (every 2 s and after every job), and slow one-off facts (is the CA trusted, is devstack on
//! PATH, who holds a port) from a `Probe` job.

pub mod menu;
mod pages;
mod theme;
mod tray;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use eframe::egui::{self, Margin, RichText, Stroke};
use serde_json::json;

use crate::core::App;
use crate::error::{needs_force, port_in_use};
use crate::packages::Package;
use crate::procs::alive;
use crate::quickapp::Recipe;
use crate::services::{self, php_heal};
use crate::settings::ProcRec;
use crate::sites::{Site, Skipped};
use crate::{assets, configs, database, packages, quickapp, share, ssl, updates, winutil, Log, APP_NAME};
use menu::Action;
use theme::{icon, Kind, Light};

// ------------------------------------------------------------------------- background jobs
/// A service that failed to start, as the Overview banner shows it.
#[derive(Clone, Debug)]
pub struct Problem {
    pub name: String,
    pub message: String,
    /// Set when another program holds the service's port.
    pub port: Option<(u16, String)>,
}

pub enum Outcome {
    Nothing,
    /// (service id, problem) for each service that didn't start.
    StartFailed(Vec<(String, Problem)>),
    StopPending(Vec<String>, bool),
    /// A new project: its folder name and URL.
    Created(String, String),
    ShareUrl(String),
    Doctor(Vec<(bool, String)>),
    Recovered(Option<PathBuf>),
    Probe(Probe),
    /// The last lines of a log file (source name, lines).
    FileLog(String, Vec<String>),
}

pub enum Msg {
    Log(String),
    Done { quiet: bool, result: std::result::Result<Outcome, (String, Option<String>)> },
    Action(Action),
    Snapshot(Box<Snapshot>),
    /// Bring the window back (see `Jobs::show`).
    Show,
}

/// Shared by the window, the tray handlers and the ticker thread.
#[derive(Clone)]
pub struct Jobs {
    pub app: Arc<App>,
    tx: Sender<Msg>,
    pub ctx: egui::Context,
    busy: Arc<AtomicUsize>,
    /// Keys of jobs in progress that the window shows as such ("quickadd:<id>", "quickapp").
    pending: Arc<Mutex<HashSet<String>>>,
    pub hwnd: Arc<AtomicIsize>,
    /// When the window last ran a frame (it asks for one every second; see `start_ticker`).
    last_frame: Arc<Mutex<Instant>>,
    /// A snapshot is being built.
    snapping: Arc<AtomicBool>,
    /// Another snapshot was asked for meanwhile.
    snap_again: Arc<AtomicBool>,
}

impl Jobs {
    pub fn log(&self, m: &str) {
        self.app.log_line(m);
        let _ = self.tx.send(Msg::Log(m.to_string()));
        self.ctx.request_repaint();
    }

    /// Shows the window on the next frame, never right here. Called from tray handlers and
    /// job threads: showing it synchronously inside a tray handler makes eframe paint a whole
    /// frame inside that handler (tray-icon's window procedure is still on the stack). Frames
    /// keep coming while the window is in the tray (`winutil::hide_window` keeps it drawing).
    fn show(&self) {
        let _ = self.tx.send(Msg::Show);
        self.ctx.request_repaint();
    }

    fn is_pending(&self, key: &str) -> bool {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).contains(key)
    }

    /// Run `f` on a background thread. `busy` greys out Start/Stop/Reload while it runs. A
    /// panic in `f` is reported as an error; it can't leave the buttons greyed out.
    pub fn spawn(&self, busy: bool, f: impl FnOnce(&App, Log) -> Result<Outcome> + Send + 'static) {
        if busy {
            self.busy.fetch_add(1, Ordering::SeqCst);
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let log = |m: &str| me.log(m);
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&me.app, &log)));
            let result = match run {
                Ok(r) => r.map_err(|e| (format!("{e:#}"), needs_force(&e).map(str::to_string))),
                Err(p) => {
                    let what = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
                    Err((format!("Something went wrong inside devstack: {what}"), None))
                }
            };
            if busy {
                me.busy.fetch_sub(1, Ordering::SeqCst);
            }
            let needs_attention = match &result {
                Err(_) => true,
                Ok(Outcome::ShareUrl(_) | Outcome::Doctor(_)) | Ok(Outcome::Recovered(Some(_))) => true,
                Ok(Outcome::StopPending(p, _)) => !p.is_empty(),
                Ok(Outcome::StartFailed(f)) => !f.is_empty(),
                _ => false,
            };
            let _ = me.tx.send(Msg::Done { quiet: false, result });
            if needs_attention {
                me.show();
            }
            me.ctx.request_repaint();
        });
    }

    /// Like `spawn`, with `key` marked as in progress until the job ends. A key that is
    /// already running is not started twice (a Quick add clicked again from the tray).
    fn spawn_keyed(&self, key: String, f: impl FnOnce(&App, Log) -> Result<Outcome> + Send + 'static) {
        if !self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(key.clone()) {
            return;
        }
        // Released when the job ends, also by a panic (the guard is dropped while unwinding):
        // otherwise "Installing…" or "Creating…" would stay until devstack is restarted.
        struct Release(Arc<Mutex<HashSet<String>>>, String);
        impl Drop for Release {
            fn drop(&mut self) {
                self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.1);
            }
        }
        let release = Release(self.pending.clone(), key);
        self.spawn(false, move |app, log| {
            let _release = release;
            f(app, log)
        });
    }

    /// Build a fresh snapshot in the background (skipped if one is already being built).
    /// `urgent` (after a job or an action) asks for a frame as soon as it is ready; the
    /// routine one every 2 s does not, the once-a-second frame picks it up. Every extra frame
    /// costs real CPU in the graphics driver, and forcing one per snapshot tripled the
    /// window's idle CPU.
    fn snapshot(&self, urgent: bool) {
        if self.snapping.swap(true, Ordering::SeqCst) {
            // One is being built from older state (a job just finished): build again after it.
            if urgent {
                self.snap_again.store(true, Ordering::SeqCst);
            }
            return;
        }
        let me = self.clone();
        let mut urgent = urgent;
        std::thread::spawn(move || loop {
            me.snap_again.store(false, Ordering::SeqCst);
            let snap = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| build_snapshot(&me.app)));
            let again = me.snap_again.load(Ordering::SeqCst);
            if !again {
                me.snapping.store(false, Ordering::SeqCst);
            }
            if let (Ok(snap), false) = (snap, again) {
                let _ = me.tx.send(Msg::Snapshot(Box::new(snap)));
                if urgent {
                    me.ctx.request_repaint();
                }
            }
            if !again {
                break;
            }
            urgent = true; // the rebuild was asked for by a job
        });
    }
}

/// Start one service; a failure is reported like Start all's (the Overview banner).
fn start_one(app: &App, id: &str, log: Log) -> Result<Outcome> {
    match app.start(id, log) {
        Ok(()) => Ok(Outcome::StartFailed(vec![])),
        Err(e) if needs_force(&e).is_some() => Err(e),
        Err(e) => {
            log(&format!("ERROR: {e:#}"));
            let name = app.find_svc(id).map(|s| s.name().to_string()).unwrap_or_else(|_| id.to_string());
            Ok(Outcome::StartFailed(vec![(id.to_string(), problem(&name, &e))]))
        }
    }
}

fn problem(name: &str, e: &anyhow::Error) -> Problem {
    let port = port_in_use(e).map(|(_, p, owner)| (p, owner.to_string()));
    Problem { name: name.to_string(), message: format!("{e:#}"), port }
}

/// Actions that don't need the window. Returns false if the window must handle it.
fn background(jobs: &Jobs, action: &Action) -> bool {
    let a = action.clone();
    match a {
        Action::StartAll => jobs.spawn(true, |app, log| {
            let failed = app.start_all_detailed(log)?;
            Ok(Outcome::StartFailed(failed.iter().map(|(id, name, e)| (id.clone(), problem(name, e))).collect()))
        }),
        Action::StopAll => jobs.spawn(true, |app, log| Ok(Outcome::StopPending(app.stop_all(log, false)?, false))),
        Action::Reload => jobs.spawn(true, |app, log| app.reload(log).map(|_| Outcome::Nothing)),
        Action::ToggleService(id) => jobs.spawn(true, move |app, log| {
            if app.svc(&id).running(app) {
                app.stop(&id, log, false)?;
                Ok(Outcome::Nothing)
            } else {
                start_one(app, &id, log)
            }
        }),
        Action::Restart(id) => jobs.spawn(true, move |app, log| app.restart(&id, log).map(|_| Outcome::Nothing)),
        Action::RestartPool(v) => jobs.spawn(true, move |app, log| app.restart_pool(&v, log).map(|_| Outcome::Nothing)),
        Action::WebServer(w) => jobs.spawn(true, move |app, log| app.set_web_server(&w, log).map(|_| Outcome::Nothing)),
        Action::Ssl(on) => jobs.spawn(true, move |app, log| app.set_ssl(on, log).map(|_| Outcome::Nothing)),
        Action::Lan(on) => jobs.spawn(true, move |app, log| {
            app.settings.set("lan_access", json!(on))?;
            app.reload(log)?;
            log(if on { "Sites can now be opened from other devices on your network." } else { "Sites are reachable from this computer only." });
            Ok(Outcome::Nothing)
        }),
        Action::Version(tool, name) => jobs.spawn(true, move |app, log| app.switch_version(&tool, &name, log).map(|_| Outcome::Nothing)),
        Action::Project(name) => jobs.spawn(true, move |app, log| app.set_project(name.as_deref(), log).map(|_| Outcome::Nothing)),
        Action::SaveProject(name, docroot, versions) => {
            jobs.spawn(true, move |app, log| app.save_project_settings(&name, docroot.as_deref(), &versions, log).map(|_| Outcome::Nothing))
        }
        Action::SaveSite(e) => jobs.spawn(true, move |app, log| {
            let set = crate::sites::SiteSettings { docroot: e.docroot, versions: e.versions, php: e.php, env: e.env, port: e.port };
            app.save_site(&e.name, &set, log).map(|_| Outcome::Nothing)
        }),
        Action::Discover => jobs.spawn_keyed("discover".into(), |app, log| {
            if packages::discover(app, log)? == 0 {
                log("No new versions since the last check.");
            }
            Ok(Outcome::Nothing)
        }),
        Action::Ext(e, on) => jobs.spawn(true, move |app, log| app.toggle_extension(&e, on, None, log).map(|_| Outcome::Nothing)),
        Action::ExtFor(v, e, on) => jobs.spawn(true, move |app, log| app.toggle_extension(&e, on, Some(&v), log).map(|_| Outcome::Nothing)),
        Action::TrustCa => jobs.spawn_keyed("trust".into(), |app, log| {
            log(if ssl::trust(&app.paths)? { "Local CA trusted. Restart your browser if it still warns." } else { "The CA was not trusted (cancelled)." });
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::UntrustCa => jobs.spawn(false, |app, log| {
            log(if ssl::untrust(&app.paths)? { "The local CA is no longer trusted." } else { "The CA was left as it is (cancelled)." });
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::CheckUpdates => jobs.spawn(false, |app, log| {
            if updates::daily(app, log, true)?.is_empty() {
                log("Everything is up to date");
            }
            Ok(Outcome::Nothing)
        }),
        Action::UpdateCacert => jobs.spawn(false, |app, log| {
            if !updates::update_cacert(app, log)? {
                log("cacert.pem is current");
            }
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::BackupNow => jobs.spawn_keyed("backup".into(), |app, log| database::auto_backup(app, log, true).map(|_| Outcome::Nothing)),
        Action::SetBackups(on) => jobs.spawn(false, move |app, log| {
            app.settings.set("backup.enabled", json!(on))?;
            log(if on { "Automatic backups are on" } else { "Automatic backups are off" });
            Ok(Outcome::Nothing)
        }),
        Action::CreateDbNamed(name) => jobs.spawn(false, move |app, log| {
            database::MySqlTools::new(app).create_database(&name)?;
            log(&format!("Created database {name}"));
            Ok(Outcome::Nothing)
        }),
        Action::PathAdd => jobs.spawn(false, |app, log| {
            app.add_to_path(log)?;
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::PathRemove => jobs.spawn(false, |app, log| {
            app.remove_from_path(log)?;
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::QuickAdd(id) => jobs.spawn_keyed(format!("quickadd:{id}"), move |app, log| {
            let pkg = packages::find(app, &id)?;
            packages::install(app, &pkg, log)?;
            app.reload(log)?; // a running web server picks the new tool up (phpMyAdmin, ...)
            Ok(Outcome::Nothing)
        }),
        Action::InstallUsualSet => jobs.spawn_keyed("usualset".into(), |app, log| {
            let failed = packages::install_set(app, packages::USUAL_SET, log)?;
            if failed.is_empty() {
                log("Installed. Press Start all to run everything.");
            } else {
                log(&format!("Some downloads failed: {}. Try them again on the Install page.", failed.join(", ")));
            }
            Ok(Outcome::Nothing)
        }),
        Action::Share(name) => jobs.spawn_keyed("share".into(), move |app, log| {
            let site = app.sites().into_iter().find(|s| s.name == name).ok_or_else(|| anyhow::anyhow!("No site named {name}"))?;
            Ok(Outcome::ShareUrl(share::start(app, &site, log)?))
        }),
        Action::StopShare => jobs.spawn(false, |app, log| share::stop(app, log).map(|_| Outcome::Nothing)),
        Action::Doctor => jobs.spawn(false, |app, _| Ok(Outcome::Doctor(app.doctor()))),
        // Opening a terminal renders configs first: never on the window's thread.
        Action::Terminal => jobs.spawn(false, |app, _| app.open_terminal().map(|_| Outcome::Nothing)),
        Action::TerminalIn(p) => jobs.spawn(false, move |app, _| app.open_terminal_in(&p).map(|_| Outcome::Nothing)),
        Action::OpenUrl(u) => report(jobs, winutil::open_url(&u)),
        Action::OpenPath(p) => report(jobs, winutil::open_path(&p)),
        Action::Edit(p) => report(jobs, jobs.app.edit(&p)),
        Action::OpenWeb => report(jobs, winutil::open_url(&local_url(&jobs.app, "/"))),
        Action::OpenMail => report(jobs, winutil::open_url(&format!("http://127.0.0.1:{}/", jobs.app.settings.port("mailpit_ui")))),
        Action::OpenDatabase => report(jobs, open_database(&jobs.app)),
        Action::ShowWindow => jobs.show(),
        _ => return false,
    }
    true
}

fn report(jobs: &Jobs, r: Result<()>) {
    if let Err(e) = r {
        jobs.log(&format!("ERROR: {e:#}"));
    }
}

fn local_url(app: &App, path: &str) -> String {
    let port = app.settings.port("http");
    if port == 80 { format!("http://localhost{path}") } else { format!("http://localhost:{port}{path}") }
}

fn open_database(app: &App) -> Result<()> {
    for tool in ["heidisql", "dbeaver"] {
        if let Some(v) = app.active(tool) {
            return winutil::open_path(&v.exe);
        }
    }
    if app.active("phpmyadmin").is_some() {
        return winutil::open_url(&local_url(app, "/phpmyadmin/"));
    }
    anyhow::bail!("Add HeidiSQL, DBeaver or phpMyAdmin from the Install page.")
}

/// Ends the process on purpose. The log line tells an Exit apart from a crash afterwards.
fn leave(app: &App) -> ! {
    app.log_line("devstack closed");
    tray::remove(); // takes the icon out of the notification area now, not on hover
    std::process::exit(0)
}

/// Called by the tray menu on the UI thread, even while the window is hidden.
pub(crate) fn tray_action(jobs: &Jobs, action: Action) {
    // Exit with nothing to stop: leave right here, without waiting for a frame (tray events
    // arrive on the UI thread; tray::remove only hides the icon, it drops nothing). Otherwise
    // the window stops the services without showing itself (the tray tells), and only comes
    // up if a database has to be force-stopped.
    if matches!(action, Action::Exit) {
        let app = &jobs.app;
        app.log_line("Exit: chosen in the tray menu");
        if !(app.settings.bool("stop_all_on_exit") && app.services().iter().any(|s| s.running(app))) {
            leave(app);
        }
        let _ = jobs.tx.send(Msg::Action(action));
        jobs.ctx.request_repaint();
        return;
    }
    if !background(jobs, &action) {
        jobs.show();
        let _ = jobs.tx.send(Msg::Action(action));
        jobs.ctx.request_repaint();
    }
}

// ------------------------------------------------------------------------- what pages show
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Overview,
    Sites,
    NewProject,
    Install,
    Php,
    Databases,
    Tools,
    Logs,
    Settings,
}

impl Page {
    /// Sidebar order; the inner arrays are visual groups. New project opens from Sites.
    const GROUPS: [&'static [Page]; 3] =
        [&[Page::Overview, Page::Sites], &[Page::Php, Page::Databases, Page::Install], &[Page::Tools, Page::Logs, Page::Settings]];

    fn title(self) -> &'static str {
        match self {
            Page::Overview => "Overview",
            Page::Sites => "Sites",
            Page::NewProject => "New project",
            Page::Install => "Install",
            Page::Php => "PHP",
            Page::Databases => "Databases",
            Page::Tools => "Tools",
            Page::Logs => "Logs",
            Page::Settings => "Settings",
        }
    }

    fn icon(self) -> char {
        match self {
            Page::Overview => icon::HOME,
            Page::Sites | Page::NewProject => icon::GLOBE,
            Page::Install => icon::DOWNLOAD,
            Page::Php => icon::CODE,
            Page::Databases => icon::DATABASE,
            Page::Tools => icon::TOOLS,
            Page::Logs => icon::LIST,
            Page::Settings => icon::SETTINGS,
        }
    }

    /// "install" or "install:php" (page plus a detail, e.g. the tool to show).
    fn parse(s: &str) -> Option<(Page, Option<String>)> {
        let (name, detail) = match s.split_once(':') {
            Some((n, d)) => (n, Some(d.to_string())),
            None => (s, None),
        };
        let page = match name.to_lowercase().as_str() {
            "overview" | "home" => Page::Overview,
            "sites" => Page::Sites,
            "new" | "newproject" | "quickapp" => Page::NewProject,
            "install" | "quickadd" => Page::Install,
            "php" => Page::Php,
            "databases" | "mysql" => Page::Databases,
            "tools" => Page::Tools,
            "logs" => Page::Logs,
            "settings" | "preferences" => Page::Settings,
            _ => return None,
        };
        Some((page, detail))
    }
}

#[derive(Clone, Default)]
pub struct Row {
    id: String,
    name: String,
    tool: String,
    status: String,
    ports: String,
    enabled: bool,
    installed: bool,
    versions: Vec<String>,
    active: Option<String>,
    /// The chosen project sets this tool's version.
    overridden: bool,
    /// Versions that are Laragon's (used in place).
    laragon: Vec<String>,
    /// Seconds since it started (when it runs).
    uptime: Option<u64>,
}

impl Row {
    fn up(&self) -> bool {
        self.status == "running" || self.status == "degraded"
    }
}

/// An extra PHP pool (a version some site pins).
#[derive(Clone)]
pub struct PoolRow {
    version: String,
    number: String,
    sites: Vec<String>,
    ports: Vec<u16>,
    running: bool,
}

/// One PHP version's extensions (the main one first, then each extra pool's).
#[derive(Clone)]
pub struct PhpInfo {
    version: String,
    number: String,
    thread_safe: bool,
    /// (enabled, name), sorted by name
    extensions: Vec<(bool, String)>,
}

/// A site with what the pages show about it, read off the window thread.
#[derive(Clone)]
pub struct SiteInfo {
    site: Site,
    stack: Vec<&'static str>,
    /// `.env.<name>` files next to artisan (names only).
    env_files: Vec<String>,
    /// The web folder's .htaccess has php_value / php_flag lines.
    htaccess_php: bool,
    /// A subfolder that holds the index file when the web folder has none.
    hint: Option<String>,
    has_public: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    rows: Vec<Row>,
    pools: Vec<PoolRow>,
    /// (host, version) of sites pinned to a PHP that isn't installed.
    missing_pins: Vec<(String, String)>,
    sites: Vec<SiteInfo>,
    skipped: Vec<Skipped>,
    sharing: Option<ProcRec>,
    /// The main PHP first, then the extra pools' versions.
    php: Vec<PhpInfo>,
    catalogue: Vec<Package>,
    recipes: Vec<Recipe>,
    /// tool -> (installed versions, active version)
    installed: HashMap<String, (Vec<String>, Option<String>)>,
    /// tool -> default version (what Default means in a project's settings)
    defaults: HashMap<String, String>,
    external: HashSet<String>,
    project: Option<String>,
    ssl_on: bool,
    lan_on: bool,
    web: String,
    template: String,
    www: PathBuf,
    root: PathBuf,
    /// The active MySQL's data folder and whether it is Laragon's.
    mysql_data: Option<(PathBuf, bool)>,
    backup_enabled: bool,
    backup_hours: u64,
    backup_keep: u64,
    last_backup: Option<u64>,
    php_limits: String,
    xdebug: bool,
    /// .log files in the logs folder (for the Logs page's source list).
    log_files: Vec<String>,
    /// Ports devstack's own services are set to.
    reserved_ports: Vec<u16>,
    /// This computer's address on the local network, when it has one.
    lan_ip: Option<String>,
}

impl Snapshot {
    fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }
    fn web_up(&self) -> bool {
        self.rows.iter().any(|r| (r.id == "apache" || r.id == "nginx") && r.status == "running")
    }
    fn main_php(&self) -> Option<&PhpInfo> {
        self.php.first()
    }
}

/// Everything the pages draw from. Runs on a background thread.
fn build_snapshot(app: &App) -> Snapshot {
    // Version folders and the state file are read once for the whole snapshot.
    app.with_versions_memo(|| app.state.read_once(|| snapshot_inner(app)))
}

fn snapshot_inner(app: &App) -> Snapshot {
    // Pick up changes made with `ds` (or by hand) while the window is open.
    app.settings.refresh();
    app.secrets.refresh();
    let project_versions = app.project_versions();
    let now = crate::util::now_secs();
    let rows: Vec<Row> = app
        .services()
        .iter()
        .map(|s| {
            let status = s.status(app);
            let installed = s.installed(app);
            let ports = if installed && status != "in Apache" { s.ports(app) } else { vec![] };
            let ports = match ports.len() {
                0 => String::new(),
                1 => ports[0].to_string(),
                _ if s.id() == "php" => services::port_range(&ports),
                _ => ports.iter().map(u16::to_string).collect::<Vec<_>>().join(" · "),
            };
            let all = app.versions(s.tool());
            let uptime = s.records(app).iter().find(|r| alive(r)).filter(|r| r.ctime > 0).map(|r| now.saturating_sub(r.ctime));
            Row {
                id: s.id().into(),
                name: s.name().into(),
                tool: s.tool().into(),
                status,
                ports,
                enabled: s.enabled(app),
                installed,
                versions: all.iter().map(|v| v.name.clone()).collect(),
                active: app.active(s.tool()).map(|v| v.name),
                overridden: project_versions.contains_key(s.tool()),
                laragon: all.iter().filter(|v| v.external).map(|v| v.name.clone()).collect(),
                uptime,
            }
        })
        .collect();
    let (sites, skipped) = crate::sites::discover_all(app);
    let pools: Vec<PoolRow> = services::extra_pools(app, &sites)
        .into_iter()
        .map(|p| PoolRow {
            number: p.version.number(),
            running: services::extra_pool_running(app, &p.version.name),
            version: p.version.name,
            sites: p.sites,
            ports: p.ports,
        })
        .collect();
    let missing_pins = services::missing_pins(app, &sites);
    let site_infos = sites
        .into_iter()
        .map(|s| {
            let htaccess = std::fs::read_to_string(s.docroot.join(".htaccess")).unwrap_or_default().to_lowercase();
            // Walking a project's folders is the costly part of a snapshot: only for a site
            // whose web folder has no index file (the hint). The editor's list of folders is
            // read when a site is opened (`SiteDraft::new`).
            let hint = (s.proxy.is_none() && s.docroot_rel.is_none() && !crate::sites::has_index(&s.docroot))
                .then(|| crate::sites::docroot_candidates(&s.path, 1).into_iter().next())
                .flatten();
            SiteInfo {
                stack: s.stack(),
                env_files: crate::sites::env_files(&s.path),
                htaccess_php: htaccess.lines().any(|l| {
                    let l = l.trim_start();
                    l.starts_with("php_value") || l.starts_with("php_flag") || l.starts_with("php_admin_")
                }),
                hint,
                has_public: s.path.join("public").is_dir(),
                site: s,
            }
        })
        .collect();
    let catalogue = packages::catalogue(app);
    let mut installed = HashMap::new();
    let mut defaults = HashMap::new();
    let mut external = HashSet::new();
    let mut tools: Vec<String> = catalogue.iter().map(|p| p.tool.clone()).collect();
    tools.extend(crate::core::PROJECT_TOOLS.iter().map(|t| t.to_string()));
    tools.sort();
    tools.dedup();
    for t in &tools {
        let all = app.versions(t);
        external.extend(all.iter().filter(|v| v.external).map(|v| v.name.clone()));
        installed.insert(t.clone(), (all.iter().map(|v| v.name.clone()).collect(), app.active(t).map(|v| v.name)));
        if let Some(d) = app.default_version(t) {
            defaults.insert(t.clone(), d.name);
        }
    }
    let php_info = |v: &crate::versions::Version| {
        let mut on = configs::php_enabled_extensions(app, v);
        if app.settings.bool("php.xdebug") {
            on.push("xdebug".into());
        }
        PhpInfo {
            version: v.name.clone(),
            number: v.number(),
            thread_safe: configs::php_apache_module(app, Some(v)).is_some(),
            extensions: configs::php_available_extensions(v).into_iter().filter(|e| e != "opcache").map(|e| (on.contains(&e), e)).collect(),
        }
    };
    let mut php: Vec<PhpInfo> = app.active("php").iter().map(php_info).collect();
    for p in &pools {
        if let Some(v) = app.versions("php").into_iter().find(|v| v.name == p.version) {
            php.push(php_info(&v));
        }
    }
    let s = &app.settings;
    let php_limits = format!(
        "{} memory · {} uploads · {} s · {}",
        human_size(&s.str("php.memory_limit")),
        human_size(&s.str("php.upload_max_filesize")),
        s.u64("php.max_execution_time", 300),
        s.str("php.timezone")
    );
    let paths = app.paths();
    Snapshot {
        rows,
        pools,
        missing_pins,
        sites: site_infos,
        skipped,
        sharing: share::running(app),
        php,
        recipes: quickapp::recipes(app),
        catalogue,
        installed,
        defaults,
        external,
        project: app.project(),
        ssl_on: s.bool("ssl"),
        lan_on: s.bool("lan_access"),
        web: s.str("web_server"),
        template: app.hostname_template(),
        www: paths.www.clone(),
        root: paths.root.clone(),
        mysql_data: app.active("mysql").map(|v| {
            let dd = services::mysql_data_dir(app, &v);
            let theirs = crate::laragon::owns(app, &dd);
            (dd, theirs)
        }),
        backup_enabled: s.bool("backup.enabled"),
        backup_hours: s.u64("backup.interval_hours", 8),
        backup_keep: s.u64("backup.keep", 5),
        last_backup: app.state.value("last_backup").as_u64(),
        php_limits,
        xdebug: s.bool("php.xdebug"),
        reserved_ports: crate::sites::reserved_ports(app),
        lan_ip: lan_ip(),
        log_files: {
            let mut f: Vec<String> = std::fs::read_dir(&app.paths.logs)
                .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".log")).collect())
                .unwrap_or_default();
            f.sort();
            f
        },
    }
}

/// This computer's address on the local network. Asks the system which local address a
/// packet to a private address would leave from; nothing is sent (a UDP socket is only
/// "connected", which just picks the route).
fn lan_ip() -> Option<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("10.255.255.255:9").ok()?;
    let ip = s.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then(|| ip.to_string())
}

/// The last `n` lines of a log file (read by a job).
fn tail_lines(path: &std::path::Path, n: usize) -> Vec<String> {
    crate::util::tail(path, n).lines().map(str::to_string).collect()
}

/// How long one snapshot and its main parts take (`examples/snapshot_timing.rs`).
#[cfg(feature = "shots")]
pub fn time_snapshot() -> Result<Vec<(String, Duration)>> {
    let app = App::new(None)?;
    let mut out = vec![];
    let mut t = |name: &str, f: &mut dyn FnMut()| {
        let start = Instant::now();
        for _ in 0..5 {
            f();
        }
        out.push((name.to_string(), start.elapsed() / 5));
    };
    t("whole snapshot", &mut || {
        build_snapshot(&app);
    });
    t("service rows (status, ports, versions)", &mut || {
        for s in app.services() {
            let _ = (s.status(&app), s.installed(&app), s.ports(&app), s.enabled(&app), app.versions(s.tool()), app.active(s.tool()));
        }
    });
    t("sites::discover_all", &mut || {
        crate::sites::discover_all(&app);
    });
    t("extra_pools", &mut || {
        services::extra_pools(&app, &app.sites());
    });
    t("catalogue + recipes", &mut || {
        let _ = (packages::catalogue(&app), quickapp::recipes(&app));
    });
    t("versions of every catalogue tool", &mut || {
        let mut tools: Vec<String> = packages::catalogue(&app).into_iter().map(|p| p.tool).collect();
        tools.dedup();
        for tool in &tools {
            let _ = (app.versions(tool), app.active(tool), app.default_version(tool));
        }
    });
    t("one process list (alive check)", &mut || {
        let _ = crate::procs::alive(&ProcRec { pid: std::process::id(), ..Default::default() });
    });
    t("state.json read", &mut || {
        let _ = app.state.value("project");
    });
    Ok(out)
}

/// "512M" -> "512 MB".
fn human_size(s: &str) -> String {
    let s = s.trim();
    match s.char_indices().last() {
        Some((i, 'M' | 'm')) => format!("{} MB", &s[..i]),
        Some((i, 'G' | 'g')) => format!("{} GB", &s[..i]),
        Some((i, 'K' | 'k')) => format!("{} KB", &s[..i]),
        _ if s == "-1" => "no limit".into(),
        _ => s.to_string(),
    }
}

/// Slow facts, checked by a job when a page that shows them opens.
#[derive(Clone, Default)]
pub struct Probe {
    ca_trusted: Option<bool>,
    on_path: Option<bool>,
    /// Days since cacert.pem was written.
    cacert_days: Option<u64>,
    /// port -> program holding it (not devstack's own running services).
    busy_ports: HashMap<u16, String>,
}

fn run_probe(app: &App) -> Probe {
    let own: HashSet<u16> = app
        .services()
        .iter()
        .filter(|s| s.running(app))
        .flat_map(|s| s.ports(app))
        .collect();
    let table = crate::procs::listening();
    let mut busy_ports = HashMap::new();
    if let Some(o) = app.settings.get("ports").as_object() {
        for k in o.keys() {
            let p = app.settings.port(k);
            if !own.contains(&p) {
                if let Some(owner) = crate::procs::port_owner(p, &table) {
                    busy_ports.insert(p, owner);
                }
            }
        }
    }
    let cacert_days = std::fs::metadata(app.paths.ssl.join("cacert.pem"))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|d| d.as_secs() / 86400);
    Probe {
        ca_trusted: if crate::util::IS_WIN { ssl::is_trusted(&app.paths).ok() } else { None },
        on_path: winutil::on_user_path(&app.path_dirs(true)),
        cacert_days,
        busy_ports,
    }
}

// ------------------------------------------------------------------------- dialogs
enum InputThen {
    ChangePw,
    KnownPw,
}

enum ConfirmThen {
    ForceStop(String),
    ForceStopAll { then_exit: bool },
    Recover,
    Restore(PathBuf),
    UseLaragon(PathBuf),
}

enum Dialog {
    Input { title: String, prompt: String, value: String, password: bool, then: InputThen },
    Confirm { title: String, text: String, yes: String, then: ConfirmThen },
    Info { title: String, text: String },
}

struct ShareView {
    url: String,
    tex: egui::TextureHandle,
}

// ------------------------------------------------------------------------- the window
pub struct GuiApp {
    jobs: Jobs,
    rx: Receiver<Msg>,
    log: Vec<String>,
    page: Page,
    snap: Snapshot,
    last_refresh: Instant,
    probe: Probe,
    probe_at: Option<Instant>,
    /// Services that failed to start (service id -> problem); cleared when seen running.
    problems: BTreeMap<String, Problem>,
    // Sites page
    selected: Option<String>,
    draft: Option<pages::SiteDraft>,
    site_filter: String,
    show_skipped: bool,
    env_help: bool,
    /// A site clicked while the open one has unsaved changes.
    blocked_switch: bool,
    // New project
    new_name: String,
    new_recipe: Option<String>,
    // Other pages
    install_tool: String,
    ext_filter: String,
    ext_version: Option<String>,
    db_name: String,
    log_problems: bool,
    log_source: String,
    log_find: String,
    file_log: Vec<String>,
    last_doctor: Option<(String, usize)>,
    prefs: Option<pages::Prefs>,
    // window behaviour
    start_hidden: bool,
    first_frame: bool,
    /// Exit is stopping the services; quits when they're down.
    stopping_to_exit: bool,
    tray_hint_shown: bool,
    dialogs: VecDeque<Dialog>,
    share: Option<ShareView>,
    logo: egui::TextureHandle,
}

impl GuiApp {
    fn new(cc: &eframe::CreationContext<'_>, app: Arc<App>, start_hidden: bool, page: Option<String>) -> Self {
        let mut hwnd = 0;
        #[cfg(windows)]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(h) = cc.window_handle() {
                if let RawWindowHandle::Win32(w) = h.as_raw() {
                    hwnd = w.hwnd.get();
                }
            }
        }
        Self::build(&cc.egui_ctx, hwnd, app, start_hidden, page, true)
    }

    /// `live` = the real window: with the tray icon, the ticker and Start all on launch. The
    /// page renderer (`render_pages`) builds one without them.
    fn build(ctx: &egui::Context, hwnd: isize, app: Arc<App>, start_hidden: bool, page: Option<String>, live: bool) -> Self {
        theme::install(ctx);
        let (tx, rx) = mpsc::channel();
        let jobs = Jobs {
            app,
            tx,
            ctx: ctx.clone(),
            busy: Arc::new(AtomicUsize::new(0)),
            pending: Arc::new(Mutex::new(HashSet::new())),
            hwnd: Arc::new(AtomicIsize::new(hwnd)),
            last_frame: Arc::new(Mutex::new(Instant::now())),
            snapping: Arc::new(AtomicBool::new(false)),
            snap_again: Arc::new(AtomicBool::new(false)),
        };
        if live {
            if cfg!(windows) {
                if let Err(e) = tray::create(jobs.clone()) {
                    jobs.log(&format!("Couldn't create the tray icon: {e:#}"));
                }
            }
            start_ticker(jobs.clone());
            if jobs.app.settings.bool("start_all_on_launch") {
                background(&jobs, &Action::StartAll);
            }
        }
        let logo = ctx.load_texture(
            "logo",
            egui::ColorImage::from_rgba_unmultiplied([assets::ICON_BRAND_SIZE as usize; 2], assets::ICON_BRAND),
            egui::TextureOptions::LINEAR,
        );
        // The first snapshot is built here, once, before the window shows.
        let snap = build_snapshot(&jobs.app);
        tray::set_running(snap.rows.iter().any(Row::up));
        let mut me = GuiApp {
            jobs,
            rx,
            log: vec![],
            page: Page::Overview,
            snap,
            last_refresh: Instant::now(),
            probe: Probe::default(),
            probe_at: None,
            problems: BTreeMap::new(),
            selected: None,
            draft: None,
            site_filter: String::new(),
            show_skipped: false,
            env_help: false,
            blocked_switch: false,
            new_name: String::new(),
            new_recipe: None,
            install_tool: String::new(),
            ext_filter: String::new(),
            ext_version: None,
            db_name: String::new(),
            log_problems: false,
            log_source: String::new(),
            log_find: String::new(),
            file_log: vec![],
            last_doctor: None,
            prefs: None,
            start_hidden,
            first_frame: true,
            stopping_to_exit: false,
            tray_hint_shown: false,
            dialogs: VecDeque::new(),
            share: None,
            logo,
        };
        if let Some(p) = page {
            me.go(&p);
        }
        let app = me.jobs.app.clone();
        if !app.settings.bool("laragon.asked") && crate::laragon::root(&app).is_none() {
            if let Some(found) = crate::laragon::detect(&app) {
                me.dialogs.push_back(Dialog::Confirm {
                    title: "Laragon found".into(),
                    text: format!(
                        "devstack found Laragon at {}. Use its projects (www), its installed PHP, MySQL, Node.js and Python versions, and its databases?\n\nThey're used in place; devstack doesn't change Laragon's folders. Don't run Laragon and devstack at the same time. You can change this later in Settings > Laragon.",
                        found.display()
                    ),
                    yes: "Use Laragon's folders".into(),
                    then: ConfirmThen::UseLaragon(found),
                });
            }
        }
        me
    }

    fn app(&self) -> &App {
        &self.jobs.app
    }

    fn busy(&self) -> bool {
        self.jobs.busy.load(Ordering::SeqCst) > 0
    }

    fn push_log(&mut self, m: String) {
        let time = chrono::Local::now().format("%H:%M:%S");
        for line in m.lines() {
            self.log.push(format!("{time}  {line}"));
        }
        let n = self.log.len();
        if n > 3000 {
            self.log.drain(..n - 3000);
        }
    }

    /// Switch page; "install:php" also selects the tool, "settings:php" the tab, "sites:x" the site.
    fn go(&mut self, target: &str) {
        let Some((page, detail)) = Page::parse(target) else { return };
        self.set_page(page);
        match (page, detail) {
            (Page::Install, Some(tool)) => self.install_tool = tool,
            (Page::Sites, Some(site)) => self.select_site(&site),
            (Page::Settings, Some(tab)) => {
                let app = self.jobs.app.clone();
                let prefs = self.prefs.get_or_insert_with(|| pages::Prefs::load(&app));
                prefs.tab = match tab.as_str() {
                    "php" => 1,
                    "ports" => 2,
                    "backups" | "sharing" => 3,
                    "laragon" => 4,
                    _ => 0,
                };
            }
            _ => {}
        }
    }

    fn set_page(&mut self, page: Page) {
        if self.page == Page::Settings && page != Page::Settings && self.prefs.as_ref().is_some_and(|p| !p.dirty()) {
            // Coming back shows current values, never a stale copy (see Prefs::save).
            self.prefs = None;
        }
        self.page = page;
        if matches!(page, Page::Tools | Page::Settings) && self.probe_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10)) {
            self.probe_at = Some(Instant::now());
            self.jobs.spawn(false, |app, _| Ok(Outcome::Probe(run_probe(app))));
        }
    }

    fn select_site(&mut self, name: &str) {
        if self.draft.as_ref().is_some_and(|d| d.dirty() && d.name != name) {
            self.blocked_switch = true;
            return;
        }
        self.blocked_switch = false;
        self.selected = Some(name.to_string());
        self.draft = self.snap.sites.iter().find(|s| s.site.name == name).map(pages::SiteDraft::new);
    }

    /// After a job or an action: a new snapshot, shown as soon as it is ready.
    fn refresh(&mut self) {
        self.last_refresh = Instant::now();
        self.jobs.snapshot(true);
    }

    fn take_snapshot(&mut self, snap: Snapshot) {
        tray::set_running(snap.rows.iter().any(Row::up));
        for r in &snap.rows {
            // Running again, or no longer meant to run (another web server was chosen, it was
            // taken out of Start all, it was uninstalled): its banner goes.
            if r.up() || !r.enabled || !r.installed {
                self.problems.remove(&r.id);
            }
        }
        self.snap = snap;
        // Keep the open site's editor unless it has unsaved changes.
        if let Some(name) = self.selected.clone() {
            match self.snap.sites.iter().find(|s| s.site.name == name) {
                Some(s) => match self.draft.as_mut() {
                    Some(d) if d.name == name && d.dirty() => {}
                    Some(d) if d.name == name => d.refresh_from(s),
                    _ => self.draft = Some(pages::SiteDraft::new(s)),
                },
                None if self.draft.as_ref().is_some_and(|d| d.dirty()) => {} // keep unsaved edits
                None => {
                    self.selected = None;
                    self.draft = None;
                }
            }
        }
    }

    fn hide(&mut self, ctx: &egui::Context) {
        let hwnd = self.jobs.hwnd.load(Ordering::SeqCst);
        if hwnd != 0 {
            winutil::hide_window(hwnd);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if !self.tray_hint_shown {
            self.jobs.log("devstack is still running in the tray. Right-click the icon for the menu.");
            self.tray_hint_shown = true;
        }
    }

    /// Leave for good. Asking eframe to close (ViewportCommand::Close) needs one more frame,
    /// which never comes when the window is hidden or idle, so the process stayed in Task
    /// Manager. Nothing is left to save at this point (services run detached, settings are
    /// written as they change), so end the process directly.
    fn quit(&mut self) -> ! {
        leave(&self.jobs.app);
    }

    fn exit(&mut self) {
        let app = self.app();
        let anything = app.services().iter().any(|s| s.running(app));
        if app.settings.bool("stop_all_on_exit") && anything {
            if std::mem::replace(&mut self.stopping_to_exit, true) {
                return; // already on its way
            }
            tray::set_exiting();
            self.jobs.log("Stopping services, then closing…");
            self.jobs.spawn(true, |app, log| {
                // closing either way: a failure here (ngrok) mustn't leave devstack half-exited
                let pending = app.stop_all(log, false).unwrap_or_else(|e| {
                    log(&format!("ERROR: {e:#}"));
                    vec![]
                });
                Ok(Outcome::StopPending(pending, true))
            });
        } else {
            self.quit();
        }
    }

    fn drain(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.rx.try_recv() {
            match msg {
                Msg::Log(m) => self.push_log(m),
                Msg::Action(a) => self.dispatch(a),
                Msg::Snapshot(s) => self.take_snapshot(*s),
                Msg::Show => winutil::show_window(self.jobs.hwnd.load(Ordering::SeqCst)),
                Msg::Done { quiet, result } => {
                    self.refresh();
                    match result {
                        Ok(o) => self.outcome(ctx, o),
                        Err((msg, force)) => {
                            if let Some(sid) = force {
                                // Force-stop questions go first: a later message must never
                                // hide one (Exit waits for its answer).
                                self.dialogs.push_front(Dialog::Confirm {
                                    title: "Force stop?".into(),
                                    text: msg,
                                    yes: "Force stop".into(),
                                    then: ConfirmThen::ForceStop(sid),
                                });
                            } else {
                                self.stopping_to_exit = false; // a failed stop must not block Exit
                                self.push_log(format!("ERROR: {msg}"));
                                if !quiet {
                                    self.dialogs.push_back(Dialog::Info { title: "That didn't work".into(), text: msg });
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    fn outcome(&mut self, ctx: &egui::Context, o: Outcome) {
        match o {
            Outcome::Nothing | Outcome::Recovered(None) => {}
            Outcome::StartFailed(f) => {
                if !f.is_empty() {
                    self.set_page(Page::Overview);
                }
                for (id, p) in f {
                    self.problems.insert(id, p);
                }
            }
            Outcome::StopPending(p, then_exit) => {
                if p.is_empty() {
                    if then_exit {
                        self.quit();
                    }
                } else {
                    self.dialogs.push_front(Dialog::Confirm {
                        title: "Force stop?".into(),
                        text: "Some databases didn't shut down cleanly. Force them to stop? Unsaved data may be lost; they recover on the next start.".into(),
                        yes: "Force stop".into(),
                        then: ConfirmThen::ForceStopAll { then_exit },
                    });
                }
            }
            Outcome::Created(name, url) => {
                self.new_name.clear();
                self.set_page(Page::Sites);
                if self.draft.as_ref().is_some_and(|d| d.dirty()) {
                    self.blocked_switch = true; // the open site has unsaved edits: stay on it
                } else {
                    self.selected = Some(name);
                    self.draft = None;
                }
                if self.app().settings.bool("quick_app.open_browser") {
                    let _ = winutil::open_url(&url);
                }
            }
            Outcome::ShareUrl(url) => {
                let tex = qr_texture(ctx, &url);
                self.share = Some(ShareView { url, tex });
            }
            Outcome::Doctor(results) => {
                let bad = results.iter().filter(|(ok, _)| !ok).count();
                self.last_doctor = Some((chrono::Local::now().format("%H:%M").to_string(), bad));
                let text = results.iter().map(|(ok, m)| format!("{}  {m}", if *ok { "ok" } else { "!!" })).collect::<Vec<_>>().join("\n");
                self.dialogs.push_back(Dialog::Info { title: "Setup check".into(), text });
            }
            Outcome::Recovered(Some(newest)) => {
                self.dialogs.push_back(Dialog::Confirm {
                    title: "Restore a backup?".into(),
                    text: format!("Restore the backup from {}?", newest.file_name().unwrap_or_default().to_string_lossy()),
                    yes: "Restore".into(),
                    then: ConfirmThen::Restore(newest),
                });
            }
            Outcome::Probe(p) => self.probe = p,
            Outcome::FileLog(source, lines) => {
                if source == self.log_source {
                    self.file_log = lines;
                }
            }
        }
    }

    fn dispatch(&mut self, action: Action) {
        if background(&self.jobs, &action) {
            return;
        }
        match action {
            Action::Exit => self.exit(),
            Action::Page(target) => self.go(&target),
            Action::Preferences => self.go("settings"),
            Action::QuickApp(i) => {
                self.set_page(Page::NewProject);
                // The tray built its menu from the recipes as they are now, not the snapshot's.
                self.new_recipe = quickapp::recipes(self.app()).get(i).map(|r| r.name.clone());
            }
            Action::CreateProject(i, name) => {
                let Some(recipe) = self.snap.recipes.get(i).cloned() else { return };
                self.jobs.spawn_keyed("quickapp".into(), move |app, log| {
                    let url = quickapp::create(app, &recipe, &name, log)?;
                    Ok(Outcome::Created(name, url))
                });
            }
            Action::Enable(id, false) if matches!(id.as_str(), "apache" | "nginx") => {
                // Taking the web server out of Start all means "no web server": stop it
                // properly instead of only clearing the setting under a running server.
                background(&self.jobs, &Action::WebServer(String::new()));
            }
            Action::Enable(id, on) => {
                let app = self.jobs.app.clone();
                match app.find_svc(&id).and_then(|s| s.set_enabled(&app, on).map(|_| s.name())) {
                    Ok(name) => self.push_log(format!("{name} {}", if on { "is included in Start all" } else { "is left out of Start all" })),
                    Err(e) => self.push_log(format!("ERROR: {e:#}")),
                }
                self.refresh();
            }
            Action::ChangePw => {
                self.dialogs.push_back(Dialog::Input {
                    title: "MySQL root password".into(),
                    prompt: "New password (leave empty for none)".into(),
                    value: String::new(),
                    password: true,
                    then: InputThen::ChangePw,
                });
            }
            Action::KnownPw => {
                self.dialogs.push_back(Dialog::Input {
                    title: "Existing root password".into(),
                    prompt: "The root password your databases already use".into(),
                    value: String::new(),
                    password: true,
                    then: InputThen::KnownPw,
                });
            }
            Action::CreateDb => self.set_page(Page::Databases),
            Action::CopyPw => {
                self.jobs.ctx.copy_text(self.app().secrets.str("mysql_root_password"));
                self.jobs.log("MySQL root password copied to the clipboard");
            }
            Action::RecoverMysql => {
                self.dialogs.push_back(Dialog::Confirm {
                    title: "Move the data folder aside?".into(),
                    text: "MySQL's data folder is moved into backup/ (nothing is deleted) and MySQL starts with an empty one. Restore your databases from a backup afterwards. Use this when MySQL won't start.".into(),
                    yes: "Move it aside".into(),
                    then: ConfirmThen::Recover,
                });
            }
            _ => {}
        }
    }

    fn input_done(&mut self, then: InputThen, value: String) {
        // Passwords are taken as typed: a leading or trailing space is part of them.
        match then {
            InputThen::ChangePw => {
                self.jobs.spawn(false, move |app, log| database::MySqlTools::new(app).change_root_password(&value, log).map(|_| Outcome::Nothing));
            }
            InputThen::KnownPw => {
                self.jobs.spawn(false, move |app, log| database::MySqlTools::new(app).remember_root_password(&value, log).map(|_| Outcome::Nothing));
            }
        }
    }

    fn confirm_done(&mut self, then: ConfirmThen) {
        match then {
            ConfirmThen::ForceStop(sid) => self.jobs.spawn(true, move |app, log| app.stop(&sid, log, true).map(|_| Outcome::Nothing)),
            ConfirmThen::ForceStopAll { then_exit } => self.jobs.spawn(true, move |app, log| {
                if let Err(e) = app.stop_all(log, true) {
                    if !then_exit {
                        return Err(e);
                    }
                    log(&format!("ERROR: {e:#}")); // closing anyway, as asked
                }
                Ok(Outcome::StopPending(vec![], then_exit))
            }),
            ConfirmThen::Recover => self.jobs.spawn(true, |app, log| Ok(Outcome::Recovered(database::MySqlTools::new(app).recover(log)?))),
            ConfirmThen::Restore(p) => self.jobs.spawn(true, move |app, log| database::MySqlTools::new(app).restore(&p, log).map(|_| Outcome::Nothing)),
            ConfirmThen::UseLaragon(p) => self.jobs.spawn(true, move |app, log| crate::laragon::use_all(app, &p, log).map(|_| Outcome::Nothing)),
        }
    }

    // ---------------------------------------------------------------- drawing
    fn sidebar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(theme::SURFACE).inner_margin(Margin { left: 12, right: 12, top: 16, bottom: 12 });
        let mut actions = vec![];
        egui::SidePanel::left("nav").resizable(false).exact_width(212.0).frame(frame).show_separator_line(false).show(ctx, |ui| {
            // A hairline on the right edge only.
            let r = ui.max_rect();
            let x = r.right() + 11.5;
            ui.painter().with_clip_rect(ctx.screen_rect()).vline(x, (r.top() - 16.0)..=(r.bottom() + 12.0), Stroke::new(1.0_f32, theme::LINE));
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.add(egui::Image::new((self.logo.id(), egui::vec2(28.0, 28.0))));
                ui.add_space(2.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("devstack").font(theme::strong(16.0)).color(theme::TEXT));
                    ui.label(RichText::new(crate::VERSION).size(12.0).color(theme::TEXT_3));
                });
            });
            ui.add_space(12.0);
            for (g, group) in Page::GROUPS.iter().enumerate() {
                if g > 0 {
                    ui.add_space(6.0);
                    theme::hairline(ui);
                    ui.add_space(6.0);
                }
                for &p in *group {
                    let count = if p == Page::Sites && !self.snap.sites.is_empty() { self.snap.sites.len().to_string() } else { String::new() };
                    let selected = self.page == p || (p == Page::Sites && self.page == Page::NewProject);
                    if theme::nav_item(ui, p.icon(), p.title(), &count, selected).clicked() {
                        self.set_page(p);
                    }
                    ui.add_space(2.0);
                }
            }
            // The shortcuts only when they fit under the pages (a short window leaves them out).
            if ui.available_height() < 140.0 {
                return;
            }
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let www = self.snap.www.clone();
                for (glyph, label, a) in [
                    (icon::FOLDER, "www folder", Action::OpenPath(www)),
                    (icon::MAIL, "Mail inbox", Action::OpenMail),
                    (icon::TERMINAL, "Terminal", Action::Terminal),
                    (icon::OPEN, "localhost", Action::OpenWeb),
                ] {
                    if theme::quick_item(ui, glyph, label).clicked() {
                        actions.push(a);
                    }
                }
                ui.add_space(4.0);
                ui.label(RichText::new("Open").size(12.0).color(theme::TEXT_3));
                ui.add_space(6.0);
                theme::hairline(ui);
            });
        });
        for a in actions {
            self.dispatch(a);
        }
    }

    /// The bar above every page: one light per installed service, what's going on in one
    /// sentence, and Reload / Stop all / Start all.
    fn strip(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(theme::CANVAS).inner_margin(Margin::symmetric(24, 0));
        let mut actions = vec![];
        let mut left_actions = vec![];
        let busy = self.busy();
        egui::TopBottomPanel::top("strip").exact_height(54.0).frame(frame).show_separator_line(false).show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().with_clip_rect(ctx.screen_rect()).hline((r.left() - 24.0)..=(r.right() + 24.0), r.top() + 53.5, Stroke::new(1.0_f32, theme::LINE));
            ui.add_space(11.0);
            let installed: Vec<&Row> = self.snap.rows.iter().filter(|r| r.installed && r.id != "php").collect();
            let up: Vec<&&Row> = installed.iter().filter(|r| r.up()).collect();
            let wanted: Vec<&&Row> = installed.iter().filter(|r| r.enabled).collect();
            let all_up = !wanted.is_empty() && wanted.iter().all(|r| r.up());
            let first_problem = self.problems.values().next().cloned();
            ui.horizontal_centered(|ui| {
                theme::sides(
                    ui,
                    |ui| {
                        if !installed.is_empty() {
                            egui::Frame::new()
                                .fill(theme::SURFACE)
                                .stroke(Stroke::new(1.0_f32, theme::LINE))
                                .corner_radius(7)
                                .inner_margin(Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    for r in &installed {
                                        let l = if self.problems.contains_key(&r.id) {
                                            Light::Err
                                        } else if r.status == "running" {
                                            Light::On
                                        } else if r.status == "degraded" {
                                            Light::Warn
                                        } else {
                                            Light::Off
                                        };
                                        let state = match l {
                                            Light::Err => "couldn't start",
                                            Light::On => "running",
                                            Light::Warn => "partly running",
                                            Light::Off => "stopped",
                                        };
                                        let resp = theme::light(ui, l).interact(egui::Sense::click()).on_hover_text(format!("{}: {state}", r.name));
                                        if resp.clicked() {
                                            left_actions.push(Action::Page("overview".into()));
                                        }
                                    }
                                });
                            ui.add_space(8.0);
                        }
                        let (say, more, bad) = if installed.is_empty() {
                            ("Nothing installed yet".to_string(), String::new(), false)
                        } else if let Some(p) = &first_problem {
                            (format!("{} couldn't start", p.name), p.port.as_ref().map_or_else(|| first_line(&p.message), |(port, owner)| format!("Port {port} is in use by {owner}")), true)
                        } else if up.is_empty() {
                            ("Everything is stopped".to_string(), String::new(), false)
                        } else {
                            let mut names: Vec<String> = up.iter().map(|r| r.name.clone()).collect();
                            let mut php: Vec<String> = self.snap.main_php().filter(|_| self.snap.web_up()).map(|p| p.number.clone()).into_iter().collect();
                            php.extend(self.snap.pools.iter().filter(|p| p.running).map(|p| p.number.clone()));
                            if !php.is_empty() {
                                names.push(format!("PHP {}", php.join(" · ")));
                            }
                            (format!("{} running", up.len()), names.join(", "), false)
                        };
                        ui.label(RichText::new(say).font(theme::strong(14.0)).color(theme::TEXT));
                        if !more.is_empty() {
                            ui.add(egui::Label::new(RichText::new(more).color(if bad { theme::LED_ERR } else { theme::TEXT_2 })).truncate());
                        }
                    },
                    |ui| {
                        if installed.is_empty() {
                            return;
                        }
                        if !all_up {
                            let label = if up.is_empty() { "Start all" } else { "Start the rest" };
                            let r = theme::button(ui, Kind::Primary, Some(icon::PLAY), label, !busy);
                            if busy {
                                r.on_hover_text("Wait for the current task to finish");
                            } else if r.clicked() {
                                actions.push(Action::StartAll);
                            }
                        }
                        if !up.is_empty() && theme::button(ui, Kind::Secondary, Some(icon::STOP), "Stop all", !busy).clicked() {
                            actions.push(Action::StopAll);
                        }
                        if theme::button(ui, Kind::Ghost, Some(icon::REFRESH), "Reload", !busy)
                            .on_hover_text("Regenerate configs and restart only what changed")
                            .clicked()
                        {
                            actions.push(Action::Reload);
                        }
                        if busy {
                            ui.spinner();
                        }
                    },
                );
            });
        });
        actions.extend(left_actions);
        for a in actions {
            if matches!(a, Action::StartAll) {
                self.problems.clear();
            }
            if let Action::Page(p) = &a {
                self.go(p);
                continue;
            }
            self.dispatch(a);
        }
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new()
            .fill(theme::SURFACE)
            .stroke(Stroke::new(1.0_f32, theme::LINE_STRONG))
            .corner_radius(10)
            .inner_margin(Margin::same(24))
            .shadow(egui::Shadow { offset: [0, 18], blur: 48, spread: 0, color: theme::SHADOW });
        let backdrop = theme::BACKDROP;

        let mut close = false;
        let mut input_result = None;
        let mut confirmed = false;
        if let Some(d) = self.dialogs.front_mut() {
            let modal = egui::Modal::new(egui::Id::new("dialog")).frame(frame).backdrop_color(backdrop).show(ctx, |ui| {
                ui.set_width(440.0);
                let title = match d {
                    Dialog::Input { title, .. } | Dialog::Confirm { title, .. } | Dialog::Info { title, .. } => title.clone(),
                };
                ui.label(RichText::new(title).font(theme::strong(18.0)).color(theme::TEXT));
                ui.add_space(8.0);
                match d {
                    Dialog::Input { prompt, value, password, .. } => {
                        ui.label(theme::muted(prompt.as_str()));
                        let r = ui.add(
                            egui::TextEdit::singleline(value).password(*password).desired_width(f32::INFINITY).margin(Margin::symmetric(10, 7)),
                        );
                        r.request_focus();
                        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        ui.add_space(14.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::button(ui, Kind::Primary, None, "OK", true).clicked() || enter {
                                input_result = Some(value.clone());
                                close = true;
                            }
                            if theme::button(ui, Kind::Ghost, None, "Cancel", true).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Confirm { text, yes, .. } => {
                        ui.label(theme::muted(text.as_str()));
                        ui.add_space(14.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::button(ui, Kind::Primary, None, yes, true).clicked() {
                                confirmed = true;
                                close = true;
                            }
                            if theme::button(ui, Kind::Ghost, None, "Cancel", true).clicked() {
                                close = true;
                            }
                        });
                    }
                    Dialog::Info { text, .. } => {
                        egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                            ui.label(RichText::new(text.as_str()).font(theme::mono(theme::SMALL)).color(theme::TEXT_2));
                        });
                        ui.add_space(14.0);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::button(ui, Kind::Primary, None, "OK", true).clicked() {
                                close = true;
                            }
                        });
                    }
                }
            });
            if modal.should_close() {
                close = true;
            }
        }
        if close {
            match self.dialogs.pop_front() {
                Some(Dialog::Input { then, .. }) => {
                    if let Some(v) = input_result {
                        self.input_done(then, v);
                    }
                }
                Some(Dialog::Confirm { then, .. }) => {
                    if confirmed {
                        self.confirm_done(then);
                    } else if let ConfirmThen::ForceStopAll { then_exit: true } = then {
                        self.quit();
                    } else if let ConfirmThen::UseLaragon(_) = then {
                        let _ = self.app().settings.set("laragon.asked", json!(true)); // don't ask again
                    }
                }
                _ => {}
            }
        }

        let mut close_share = false;
        let mut stop_share = false;
        if let Some(s) = &self.share {
            let modal = egui::Modal::new(egui::Id::new("share")).frame(frame).backdrop_color(backdrop).show(ctx, |ui| {
                ui.label(RichText::new("Shared on the internet").font(theme::strong(18.0)).color(theme::TEXT));
                ui.add_space(6.0);
                if theme::link(ui, s.url.clone(), 14.0).clicked() {
                    let _ = winutil::open_url(&s.url);
                }
                ui.add_space(12.0);
                ui.add(egui::Image::new((s.tex.id(), s.tex.size_vec2())).corner_radius(8));
                ui.add_space(10.0);
                ui.label(theme::muted("Scan it to open the site on your phone. The link works while sharing is on."));
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    if theme::button(ui, Kind::Secondary, Some(icon::COPY), "Copy link", true).clicked() {
                        ui.ctx().copy_text(s.url.clone());
                    }
                    if theme::button(ui, Kind::Secondary, Some(icon::STOP), "Stop sharing", true).clicked() {
                        stop_share = true;
                    }
                    if theme::button(ui, Kind::Ghost, None, "Close", true).clicked() {
                        close_share = true;
                    }
                });
            });
            if modal.should_close() {
                close_share = true;
            }
        }
        if stop_share {
            background(&self.jobs, &Action::StopShare);
        }
        if stop_share || close_share {
            self.share = None;
        }
    }
}

/// With DEVSTACK_FRAME_STATS set, logs how many frames the window drew in each 10 s.
fn frame_stats(app: &App) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static STATE: Mutex<Option<(Instant, u32)>> = Mutex::new(None);
    if !*ON.get_or_init(|| std::env::var_os("DEVSTACK_FRAME_STATS").is_some()) {
        return;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let (since, n) = s.get_or_insert((Instant::now(), 0));
    *n += 1;
    if since.elapsed() >= Duration::from_secs(10) {
        app.log_line(&format!("frames: {n} in {:.1} s", since.elapsed().as_secs_f32()));
        *s = Some((Instant::now(), 0));
    }
}

/// With DEVSTACK_FRAME_STATS set, logs the average time of one part of the work every 10 calls.
fn part_stats(app: &App, name: &str, d: Duration) {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    static STATE: Mutex<Option<HashMap<String, (Duration, u32)>>> = Mutex::new(None);
    if !*ON.get_or_init(|| std::env::var_os("DEVSTACK_FRAME_STATS").is_some()) {
        return;
    }
    let mut s = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let e = s.get_or_insert_with(HashMap::new).entry(name.to_string()).or_default();
    e.0 += d;
    e.1 += 1;
    if e.1 == 10 {
        app.log_line(&format!("{name}: {:.1} ms on average", e.0.as_secs_f64() * 100.0));
        *e = (Duration::ZERO, 0);
    }
}

fn first_line(s: &str) -> String {
    s.lines().next().unwrap_or("").to_string()
}

impl eframe::App for GuiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame(ctx);
    }
}

impl GuiApp {
    /// One frame of the window (eframe calls it through `update`; `render_pages` directly).
    fn frame(&mut self, ctx: &egui::Context) {
        *self.jobs.last_frame.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        frame_stats(&self.jobs.app);
        if self.first_frame {
            self.first_frame = false;
            if self.start_hidden {
                ctx.request_repaint(); // eframe shows the window after the first frame; hide on the next
            }
        } else if std::mem::take(&mut self.start_hidden) && tray::exists() {
            self.hide(ctx);
        }
        let t_drain = Instant::now();
        self.drain(ctx);
        part_stats(&self.jobs.app, "frame: drain (messages, snapshot applied)", t_drain.elapsed());
        // Every 2 s while the window is open; parked in the tray (minimized) every 15 s, which
        // is enough for the tray icon's running / stopped state.
        let parked = ctx.input(|i| i.viewport().minimized).unwrap_or(false);
        let every = Duration::from_secs(if parked { 15 } else { 2 });
        if self.last_refresh.elapsed() > every {
            self.last_refresh = Instant::now();
            self.jobs.snapshot(false);
        }
        if ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            let to_tray = self.app().settings.bool("minimize_to_tray");
            let tray = tray::exists();
            if to_tray && tray {
                self.hide(ctx);
            } else {
                self.app().log_line(&format!("Exit: the window was closed (keep in tray: {to_tray}, tray icon: {tray})"));
                self.exit();
            }
        }

        let mut actions = vec![];
        self.sidebar(ctx);
        self.strip(ctx);
        // Save bars sit at the bottom of the window, under the page.
        match self.page {
            Page::Settings => self.settings_bar(ctx, &mut actions),
            Page::Sites => self.site_bar(ctx, &mut actions),
            _ => {}
        }
        let frame = egui::Frame::new().fill(theme::CANVAS).inner_margin(Margin { left: 24, right: 8, top: 22, bottom: 8 });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| match self.page {
            // These manage their own scrolling.
            Page::Logs => self.page_logs(ui, &mut actions),
            Page::Sites => self.page_sites(ui, &mut actions),
            _ => {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 24 }).show(ui, |ui| match self.page {
                        Page::Overview => self.page_overview(ui, &mut actions),
                        Page::NewProject => self.page_new_project(ui, &mut actions),
                        Page::Install => self.page_install(ui, &mut actions),
                        Page::Php => self.page_php(ui, &mut actions),
                        Page::Databases => self.page_databases(ui, &mut actions),
                        Page::Tools => self.page_tools(ui, &mut actions),
                        Page::Settings => self.page_settings(ui, &mut actions),
                        Page::Logs | Page::Sites => {}
                    });
                });
            }
        });
        self.dialogs(ctx);
        for a in actions {
            self.dispatch(a);
        }
        part_stats(&self.jobs.app, "frame: whole (our code)", t_drain.elapsed());
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

fn qr_texture(ctx: &egui::Context, url: &str) -> egui::TextureHandle {
    let (w, colors) = match qrcode::QrCode::new(url.as_bytes()) {
        Ok(code) => (code.width(), code.to_colors()),
        Err(_) => (1, vec![qrcode::Color::Light]),
    };
    let (scale, border) = (6usize, 3usize);
    let size = (w + border * 2) * scale;
    let mut pixels = vec![255u8; size * size * 4];
    for y in 0..w {
        for x in 0..w {
            if colors[y * w + x] == qrcode::Color::Dark {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = ((y + border) * scale + dy) * size + (x + border) * scale + dx;
                        pixels[px * 4..px * 4 + 3].copy_from_slice(&[0, 0, 0]);
                    }
                }
            }
        }
    }
    ctx.load_texture("share-qr", egui::ColorImage::from_rgba_unmultiplied([size, size], &pixels), egui::TextureOptions::NEAREST)
}

/// Every 2 s: heal the PHP pools, and get the window drawing again if it stopped. Every 10
/// min: scheduled backups and daily update checks, on a thread of their own so a long dump or
/// a slow download never holds up healing or the repaint watchdog. Runs while the window is in
/// the tray.
fn start_ticker(jobs: Jobs) {
    let maintaining = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        let mut ticks: u64 = 0;
        loop {
            std::thread::sleep(Duration::from_secs(2));
            ticks += 1;
            // The window asks for a frame every second. None for 3 s means eframe lost its
            // redraw (winutil::repaint_window) and spins without drawing; anything handed to
            // the window (Exit, Show) would wait forever.
            if jobs.last_frame.lock().unwrap_or_else(|e| e.into_inner()).elapsed() > Duration::from_secs(3) {
                winutil::repaint_window(jobs.hwnd.load(Ordering::SeqCst));
            }
            let app = &jobs.app;
            let t_heal = Instant::now();
            if let Some(_g) = app.try_lock() {
                let log = |m: &str| jobs.log(m);
                if let Err(e) = php_heal(app, &log) {
                    jobs.log(&format!("PHP: couldn't restart a pool process: {e:#}"));
                }
            }
            part_stats(app, "ticker: php_heal", t_heal.elapsed());
            // Never under the operation lock: a backup can take an hour, and `daily` may
            // switch versions (which takes the lock itself).
            if ticks % 300 == 3 && !maintaining.swap(true, Ordering::SeqCst) {
                let jobs = jobs.clone();
                let maintaining = maintaining.clone();
                std::thread::spawn(move || {
                    let log = |m: &str| jobs.log(m);
                    if let Err(e) = database::auto_backup(&jobs.app, &log, false) {
                        jobs.log(&format!("Scheduled backup failed: {e:#}"));
                    }
                    if let Err(e) = updates::daily(&jobs.app, &log, false) {
                        jobs.log(&format!("Daily update check failed: {e:#}"));
                    }
                    maintaining.store(false, Ordering::SeqCst);
                });
            }
        }
    });
}

/// Settings keys the Settings page edits. "Other devices on your network" is not here: it is
/// switched on the Tools page only, and a stale copy of it must never be saved from Settings.
pub(crate) const PREF_KEYS: &[&str] = &[
    "hostname_template", "www_dir", "editor", "terminal", "start_all_on_launch", "run_on_startup", "minimize_to_tray",
    "stop_all_on_exit", "php.children", "php.site_children", "php.memory_limit", "php.upload_max_filesize", "php.post_max_size",
    "php.max_execution_time", "php.timezone", "php.build", "php.auto_update", "php.auto_switch", "ports",
    "backup.enabled", "backup.interval_hours", "backup.keep", "quick_app.create_database", "quick_app.open_browser", "updates.cacert",
    "laragon_dir", "laragon.versions", "laragon.data", "laragon.allow_upgrade",
];

/// Render pages of the window to PNG files without showing a window, for reviewing the UI
/// (`cargo run --example shots --features shots -- <out dir> <page>...`). Uses the root from
/// DEVSTACK_ROOT like the window. Pages are names as for `--page=`.
#[cfg(feature = "shots")]
pub fn render_pages(out: &std::path::Path, pages: &[String], size: (f32, f32)) -> Result<Vec<PathBuf>> {
    use egui_kittest::Harness;
    let app = Arc::new(App::new(None)?);
    std::fs::create_dir_all(out)?;
    let mut written = vec![];
    for page in pages {
        let app = app.clone();
        let target = page.clone();
        let mut harness = Harness::builder().with_size(egui::vec2(size.0, size.1)).build_state(
            move |ctx, gui: &mut Option<GuiApp>| match gui {
                Some(g) => g.frame(ctx),
                // Fonts set in this frame only apply from the next one (eframe builds the app
                // before its first frame for the same reason).
                None => *gui = Some(GuiApp::build(ctx, 0, app.clone(), false, Some(target.clone()), false)),
            },
            None,
        );
        // A few frames, with time for the background snapshot and probe to arrive.
        for _ in 0..4 {
            harness.step();
            std::thread::sleep(Duration::from_millis(900));
        }
        harness.step();
        let image = harness.render().map_err(|e| anyhow::anyhow!("rendering {page}: {e}"))?;
        let file = out.join(format!("{}.png", page.replace(':', "-")));
        image.save(&file)?;
        written.push(file);
    }
    Ok(written)
}

/// Clicks through Settings off-screen to check that saving writes only what was changed there
/// (the old window saved a stale copy of every setting, so "Other devices on your network",
/// switched on Tools after Settings was opened, came back as it was). Returns what it saw;
/// settings are put back afterwards. `field` is where the Time limit field is on the PHP tab.
#[cfg(feature = "shots")]
pub fn check_settings_save(out: &std::path::Path, field: (f32, f32)) -> Result<String> {
    use egui_kittest::kittest::Queryable;
    use egui_kittest::Harness;
    let app = Arc::new(App::new(None)?);
    let (lan_before, secs_before) = (app.settings.bool("lan_access"), app.settings.u64("php.max_execution_time", 300));
    // Whatever happens below (a missed click panics inside the harness), both settings go back.
    struct Restore(Arc<App>, bool, u64);
    impl Drop for Restore {
        fn drop(&mut self) {
            let _ = self.0.settings.set("lan_access", json!(self.1));
            let _ = self.0.settings.set("php.max_execution_time", json!(self.2));
        }
    }
    let _restore = Restore(app.clone(), lan_before, secs_before);
    let a = app.clone();
    let mut harness = Harness::builder().with_size(egui::vec2(1140.0, 760.0)).build_state(
        move |ctx, gui: &mut Option<GuiApp>| match gui {
            Some(g) => g.frame(ctx),
            None => *gui = Some(GuiApp::build(ctx, 0, a.clone(), false, Some("settings:php".into()), false)),
        },
        None,
    );
    for _ in 0..3 {
        harness.step();
    }
    // Meanwhile, elsewhere (the Tools page, `ds lan on`): LAN access changes.
    app.settings.set("lan_access", json!(!lan_before))?;
    // In Settings: Time limit 300 -> 3000.
    let pos = egui::pos2(field.0, field.1);
    let input = harness.input_mut();
    input.events.push(egui::Event::PointerMoved(pos));
    input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    input.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    harness.step();
    harness.input_mut().events.push(egui::Event::Key {
        key: egui::Key::End,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    harness.input_mut().events.push(egui::Event::Text("0".into()));
    for _ in 0..3 {
        harness.step();
    }
    std::fs::create_dir_all(out)?;
    harness.render().map_err(|e| anyhow::anyhow!("{e}"))?.save(out.join("settings-unsaved.png"))?;
    harness.get_by_label("Save changes").click();
    for _ in 0..3 {
        harness.step();
    }
    harness.render().map_err(|e| anyhow::anyhow!("{e}"))?.save(out.join("settings-saved.png"))?;
    app.settings.refresh();
    let (lan_after, secs_after) = (app.settings.bool("lan_access"), app.settings.u64("php.max_execution_time", 0));
    let report = format!(
        "LAN access: {lan_before} at the start, set to {} elsewhere, {lan_after} after saving Settings.\nTime limit: {secs_before} before, {secs_after} after saving.",
        !lan_before
    );
    app.settings.set("lan_access", json!(lan_before))?;
    app.settings.set("php.max_execution_time", json!(secs_before))?;
    Ok(report)
}

// ------------------------------------------------------------------------- entry point
pub fn run(start_hidden: bool, page: Option<String>) -> i32 {
    winutil::keep_std_handles_private();
    let app = match App::new(None) {
        Ok(a) => Arc::new(a),
        Err(e) => {
            let _ = rfd::MessageDialog::new().set_title(APP_NAME).set_description(format!("devstack couldn't start:\n{e:#}")).show();
            return 1;
        }
    };
    if !winutil::single_instance(&app.paths.root) {
        return 0;
    }
    let icon = egui::IconData { rgba: assets::ICON_BRAND.to_vec(), width: assets::ICON_BRAND_SIZE, height: assets::ICON_BRAND_SIZE };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1140.0, 760.0])
            .with_min_inner_size([940.0, 620.0])
            .with_icon(icon),
        ..Default::default()
    };
    let result = eframe::run_native(APP_NAME, options, Box::new(move |cc| Ok(Box::new(GuiApp::new(cc, app, start_hidden, page)))));
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = rfd::MessageDialog::new().set_title(APP_NAME).set_description(format!("devstack window error: {e}")).show();
            1
        }
    }
}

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
#[cfg(test)]
mod preview;
mod projects;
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
mod jobs;
pub use jobs::*;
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
    if matches!(&action, Action::Project(_) | Action::Version(..)) || !background(jobs, &action) {
        jobs.show();
        let _ = jobs.tx.send(Msg::Action(action));
        jobs.ctx.request_repaint();
    }
}

// ------------------------------------------------------------------------- what pages show
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Projects,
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
    const GROUPS: [&'static [Page]; 3] = [
        &[Page::Projects, Page::Overview, Page::Sites],
        &[Page::Php, Page::Databases, Page::Install],
        &[Page::Tools, Page::Logs, Page::Settings],
    ];

    fn title(self) -> &'static str {
        match self {
            Page::Projects => "Projects",
            Page::Overview => "Services",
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
            Page::Projects => icon::HOME,
            Page::Overview => icon::TOOLS,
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
            "overview" | "services" => Page::Overview,
            "projects" | "home" => Page::Projects,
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

mod snapshot;
pub use snapshot::*;
mod shell;
// ------------------------------------------------------------------------- dialogs
enum InputThen {
    ChangePw,
    KnownPw,
}

enum ConfirmThen {
    ForceStop(String),
    ForceStopAll { then_exit: bool },
    Recover,
    CredentialStorage(bool),
    Switch(Box<Action>),
    Restore(Box<database::history::Backup>),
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
    reload_error: Option<String>,
    // Sites page
    selected: Option<String>,
    draft: Option<pages::SiteDraft>,
    project_ui: projects::ProjectUi,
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
    history: database::history::History,
    db_tab: usize,
    history_filter: String,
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
    fn build(
        ctx: &egui::Context,
        hwnd: isize,
        app: Arc<App>,
        start_hidden: bool,
        page: Option<String>,
        live: bool,
    ) -> Self {
        Self::build_view(ctx, hwnd, app, start_hidden, page, live, None)
    }

    fn build_view(
        ctx: &egui::Context,
        hwnd: isize,
        app: Arc<App>,
        start_hidden: bool,
        page: Option<String>,
        live: bool,
        preview: Option<Snapshot>,
    ) -> Self {
        theme::install(ctx);
        theme::configure(ctx, &app);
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
        let snap = preview.unwrap_or_else(|| build_snapshot(&jobs.app));
        tray::set_running(snap.rows.iter().any(Row::up));
        let home = Page::parse(&jobs.app.settings.str("appearance.home")).map_or(Page::Projects, |p| p.0);
        let mut me = GuiApp {
            jobs,
            rx,
            log: vec![],
            page: home,
            snap,
            last_refresh: Instant::now(),
            probe: Probe::default(),
            probe_at: None,
            problems: BTreeMap::new(),
            reload_error: None,
            selected: None,
            draft: None,
            project_ui: Default::default(),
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
            history: Default::default(),
            db_tab: 0,
            history_filter: String::new(),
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
        if live && !app.settings.bool("laragon.asked") && crate::laragon::root(&app).is_none() {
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
            (Page::Databases, Some(tab)) => self.db_tab = usize::from(tab == "backups"),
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
                    "appearance" => 5,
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
        if page == Page::Databases {
            background(&self.jobs, &Action::BackupHistory);
        }
        if matches!(page, Page::Tools | Page::Settings)
            && self.probe_at.is_none_or(|t| t.elapsed() > Duration::from_secs(10))
        {
            self.probe_at = Some(Instant::now());
            self.jobs.spawn(false, |app, _| Ok(Outcome::Probe(run_probe(app))));
        }
    }

    fn select_site(&mut self, name: &str) {
        if let Some(draft) = self.draft.as_ref().filter(|d| d.dirty()) {
            self.blocked_switch = draft.name != name;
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
            // A one-time start failure matters even if the service isn't in Start all.
            if r.up() || !r.installed {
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
                                    self.dialogs
                                        .push_back(Dialog::Info { title: "That didn't work".into(), text: msg });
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
            Outcome::SettingsSaved(saved) => {
                if let Some(p) = &mut self.prefs {
                    p.acknowledge(*saved, &self.jobs.app);
                }
            }
            Outcome::Reloaded(error) => {
                if let Some(e) = &error {
                    self.push_log(format!("ERROR: {e}"));
                }
                self.reload_error = error;
            }
            Outcome::SiteSaved(edit) => {
                if let Some(draft) = self.draft.as_mut().filter(|d| d.name == edit.name) {
                    draft.acknowledge(*edit);
                }
            }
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
                let text = results
                    .iter()
                    .map(|(ok, m)| format!("{}  {m}", if *ok { "ok" } else { "!!" }))
                    .collect::<Vec<_>>()
                    .join("\n");
                self.dialogs.push_back(Dialog::Info { title: "Setup check".into(), text });
            }
            Outcome::Recovered(Some(newest)) => self.dispatch(Action::ReviewBackup(newest)),
            Outcome::History(h) => self.history = h,
            Outcome::Review(backup) => {
                self.dialogs.push_back(Dialog::Confirm {
                    title: "Restore this database backup?".into(),
                    text: backup.preview(),
                    yes: "Restore databases".into(),
                    then: ConfirmThen::Restore(backup),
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
        if let Some(text) = self.snap.switch_preview(&action) {
            self.dialogs.push_back(Dialog::Confirm {
                title: "Change shared versions?".into(),
                text,
                yes: "Apply changes".into(),
                then: ConfirmThen::Switch(Box::new(action)),
            });
            return;
        }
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
                    Ok(name) => self.push_log(format!(
                        "{name} {}",
                        if on { "is included in Start all" } else { "is left out of Start all" }
                    )),
                    Err(e) => self.push_log(format!("ERROR: {e:#}")),
                }
                self.refresh();
            }
            Action::CredentialStorage(on) => {
                self.dialogs.push_back(Dialog::Confirm{
                    title:if on{"Move secrets to Windows?"}else{"Use an encrypted local file?"}.into(),
                    text:if on{"Windows Credential Manager will store this installation's database password, ngrok token and phpMyAdmin secret under your Windows account. Run ds secrets export before changing computers. Generated client and project configuration can still contain passwords."}else{"Devstack encrypts usr/secrets.json for this Windows account, verifies it, then removes the Windows credential. Use ds secrets export before changing computers."}.into(),
                    yes:if on{"Move to Windows"}else{"Use encrypted file"}.into(),
                    then:ConfirmThen::CredentialStorage(on),
                });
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
            Action::CreateDb => {
                self.db_tab = 0;
                self.set_page(Page::Databases);
            }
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
                self.jobs.spawn(false, move |app, log| {
                    database::MySqlTools::new(app).change_root_password(&value, log).map(|_| Outcome::Nothing)
                });
            }
            InputThen::KnownPw => {
                self.jobs.spawn(false, move |app, log| {
                    database::MySqlTools::new(app).remember_root_password(&value, log).map(|_| Outcome::Nothing)
                });
            }
        }
    }

    fn confirm_done(&mut self, then: ConfirmThen) {
        match then {
            ConfirmThen::ForceStop(sid) => {
                self.jobs.spawn(true, move |app, log| app.stop(&sid, log, true).map(|_| Outcome::Nothing))
            }
            ConfirmThen::ForceStopAll { then_exit } => self.jobs.spawn(true, move |app, log| {
                if let Err(e) = app.stop_all(log, true) {
                    if !then_exit {
                        return Err(e);
                    }
                    log(&format!("ERROR: {e:#}")); // closing anyway, as asked
                }
                Ok(Outcome::StopPending(vec![], then_exit))
            }),
            ConfirmThen::CredentialStorage(on) => self.jobs.spawn(true, move |app, log| {
                app.secrets.use_windows(on)?;
                log("Credential storage updated");
                Ok(Outcome::Nothing)
            }),
            ConfirmThen::Switch(action) => {
                background(&self.jobs, &action);
            }
            ConfirmThen::Recover => {
                self.jobs.spawn(true, |app, log| Ok(Outcome::Recovered(database::MySqlTools::new(app).recover(log)?)))
            }
            ConfirmThen::Restore(p) => self.jobs.spawn(true, move |app, log| {
                database::history::restore_confirmed(app, &p, log).map(|_| Outcome::Nothing)
            }),
            ConfirmThen::UseLaragon(p) => {
                self.jobs.spawn(true, move |app, log| crate::laragon::use_all(app, &p, log).map(|_| Outcome::Nothing))
            }
        }
    }

    // ---------------------------------------------------------------- drawing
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
        theme::configure(ctx, self.app());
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
                self.app()
                    .log_line(&format!("Exit: the window was closed (keep in tray: {to_tray}, tray icon: {tray})"));
                self.exit();
            }
        }

        let mut actions = vec![];
        self.commands(ctx, &mut actions);
        self.sidebar(ctx);
        self.strip(ctx);
        if let Some(error) = &self.reload_error {
            egui::TopBottomPanel::top("reload-failed")
                .frame(egui::Frame::new().fill(theme::err_wash()).inner_margin(Margin::symmetric(18, 7)))
                .show(ctx, |ui| {
                    theme::sides(
                        ui,
                        |ui| {
                            ui.add(
                                egui::Label::new(RichText::new(first_line(error)).color(theme::led_err())).truncate(),
                            )
                            .on_hover_text(error);
                        },
                        |ui| {
                            if theme::button_sm(ui, Kind::Secondary, Some(icon::REFRESH), "Retry reload", !self.busy())
                                .clicked()
                            {
                                actions.push(Action::Reload);
                            }
                            if theme::link(ui, "Logs", 14.0).clicked() {
                                actions.push(Action::Page("logs".into()));
                            }
                        },
                    );
                });
        }
        // Save bars sit at the bottom of the window, under the page.
        match self.page {
            Page::Settings => self.settings_bar(ctx, &mut actions),
            Page::Sites => self.site_bar(ctx, &mut actions),
            _ => {}
        }
        let frame =
            egui::Frame::new().fill(theme::canvas()).inner_margin(Margin { left: 24, right: 8, top: 22, bottom: 8 });
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| match self.page {
            // These manage their own scrolling.
            Page::Logs => self.page_logs(ui, &mut actions),
            Page::Sites => self.page_sites(ui, &mut actions),
            _ => {
                egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                    egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 24 }).show(ui, |ui| {
                        match self.page {
                            Page::Projects => self.page_projects(ui, &mut actions),
                            Page::Overview => self.page_overview(ui, &mut actions),
                            Page::NewProject => self.page_new_project(ui, &mut actions),
                            Page::Install => self.page_install(ui, &mut actions),
                            Page::Php => self.page_php(ui, &mut actions),
                            Page::Databases => self.page_databases(ui, &mut actions),
                            Page::Tools => self.page_tools(ui, &mut actions),
                            Page::Settings => self.page_settings(ui, &mut actions),
                            Page::Logs | Page::Sites => {}
                        }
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
    ctx.load_texture(
        "share-qr",
        egui::ColorImage::from_rgba_unmultiplied([size, size], &pixels),
        egui::TextureOptions::NEAREST,
    )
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
    "appearance",
    "hostname_template",
    "www_dir",
    "editor",
    "terminal",
    "start_all_on_launch",
    "run_on_startup",
    "minimize_to_tray",
    "stop_all_on_exit",
    "php.children",
    "php.site_children",
    "php.memory_limit",
    "php.upload_max_filesize",
    "php.post_max_size",
    "php.max_execution_time",
    "php.timezone",
    "php.build",
    "php.auto_update",
    "php.auto_switch",
    "ports",
    "backup.enabled",
    "backup.interval_hours",
    "backup.keep",
    "quick_app.create_database",
    "quick_app.open_browser",
    "updates.cacert",
    "downloads.require_checksum",
    "laragon_dir",
    "laragon.versions",
    "laragon.data",
    "laragon.allow_upgrade",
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
    input.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    input.events.push(egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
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
            let _ = rfd::MessageDialog::new()
                .set_title(APP_NAME)
                .set_description(format!("devstack couldn't start:\n{e:#}"))
                .show();
            return 1;
        }
    };
    if !winutil::single_instance(&app.paths.root) {
        return 0;
    }
    let icon = egui::IconData {
        rgba: assets::ICON_BRAND.to_vec(),
        width: assets::ICON_BRAND_SIZE,
        height: assets::ICON_BRAND_SIZE,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(APP_NAME)
            .with_inner_size([1140.0, 760.0])
            .with_min_inner_size([940.0, 620.0])
            .with_icon(icon),
        ..Default::default()
    };
    let result = eframe::run_native(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(GuiApp::new(cc, app, start_hidden, page)))),
    );
    match result {
        Ok(()) => 0,
        Err(e) => {
            let _ = rfd::MessageDialog::new()
                .set_title(APP_NAME)
                .set_description(format!("devstack window error: {e}"))
                .show();
            1
        }
    }
}

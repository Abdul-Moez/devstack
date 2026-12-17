use super::*;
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
    SettingsSaved(Box<pages::Prefs>),
    Reloaded(Option<String>),
    /// (service id, problem) for each service that didn't start.
    StartFailed(Vec<(String, Problem)>),
    StopPending(Vec<String>, bool),
    /// A new project: its folder name and URL.
    Created(String, String),
    ShareUrl(String),
    Doctor(Vec<(bool, String)>),
    Recovered(Option<PathBuf>),
    History(database::history::History),
    Review(Box<database::history::Backup>),
    SiteSaved(Box<menu::SiteEdit>),
    Probe(Probe),
    /// The last lines of a log file (source name, lines).
    FileLog(String, Vec<String>),
}

pub enum Msg {
    Log(String),
    Done {
        quiet: bool,
        result: std::result::Result<Outcome, (String, Option<String>)>,
    },
    Action(Action),
    Snapshot(Box<Snapshot>),
    /// Bring the window back (see `Jobs::show`).
    Show,
}

/// Shared by the window, the tray handlers and the ticker thread.
#[derive(Clone)]
pub struct Jobs {
    pub app: Arc<App>,
    pub(super) tx: Sender<Msg>,
    pub ctx: egui::Context,
    pub(super) busy: Arc<AtomicUsize>,
    /// Keys of jobs in progress that the window shows as such ("quickadd:<id>", "quickapp").
    pub(super) pending: Arc<Mutex<HashSet<String>>>,
    pub hwnd: Arc<AtomicIsize>,
    /// When the window last ran a frame (it asks for one every second; see `start_ticker`).
    pub(super) last_frame: Arc<Mutex<Instant>>,
    /// A snapshot is being built.
    pub(super) snapping: Arc<AtomicBool>,
    /// Another snapshot was asked for meanwhile.
    pub(super) snap_again: Arc<AtomicBool>,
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
    pub(super) fn show(&self) {
        let _ = self.tx.send(Msg::Show);
        self.ctx.request_repaint();
    }

    pub(super) fn is_pending(&self, key: &str) -> bool {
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
                    let what = p
                        .downcast_ref::<&str>()
                        .map(|s| s.to_string())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_default();
                    Err((format!("Something went wrong inside devstack: {what}"), None))
                }
            };
            if busy {
                me.busy.fetch_sub(1, Ordering::SeqCst);
            }
            let needs_attention = match &result {
                Err(_) | Ok(Outcome::Reloaded(Some(_))) => true,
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
    pub(super) fn spawn_keyed(&self, key: String, f: impl FnOnce(&App, Log) -> Result<Outcome> + Send + 'static) {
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
    pub(super) fn snapshot(&self, urgent: bool) {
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

pub(super) fn problem(name: &str, e: &anyhow::Error) -> Problem {
    let port = port_in_use(e).map(|(_, p, owner)| (p, owner.to_string()));
    Problem { name: name.to_string(), message: format!("{e:#}"), port }
}

/// Actions that don't need the window. Returns false if the window must handle it.
pub(super) fn background(jobs: &Jobs, action: &Action) -> bool {
    let a = action.clone();
    match a {
        Action::Launch(name) => jobs.spawn_keyed(format!("launch:{name}"), move |app, log| {
            let url = app.launch_site(&name, log)?;
            winutil::open_url(&url)?;
            if let Err(e) = app.record_open(&name) {
                log(&format!("Couldn't update recent projects: {e:#}"));
            }
            Ok(Outcome::Nothing)
        }),
        Action::Workspace(change) => {
            jobs.spawn(false, move |app, _| app.change_project(change).map(|_| Outcome::Nothing))
        }
        Action::StartAll => jobs.spawn(true, |app, log| {
            let failed = app.start_all_detailed(log)?;
            Ok(Outcome::StartFailed(failed.iter().map(|(id, name, e)| (id.clone(), problem(name, e))).collect()))
        }),
        Action::StopAll => jobs.spawn(true, |app, log| Ok(Outcome::StopPending(app.stop_all(log, false)?, false))),
        Action::Reload => {
            jobs.spawn(true, |app, log| Ok(Outcome::Reloaded(app.reload(log).err().map(|e| format!("{e:#}")))))
        }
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
            app.set_lan(on, log)?;
            log(if on {
                "Sites can now be opened from other devices on your network."
            } else {
                "Sites are reachable from this computer only."
            });
            Ok(Outcome::Nothing)
        }),
        Action::Version(tool, name) => {
            jobs.spawn(true, move |app, log| app.switch_version(&tool, &name, log).map(|_| Outcome::Nothing))
        }
        Action::Project(name) => {
            jobs.spawn(true, move |app, log| app.set_project(name.as_deref(), log).map(|_| Outcome::Nothing))
        }
        Action::SaveProject(name, docroot, versions) => jobs.spawn(true, move |app, log| {
            app.save_project_settings(&name, docroot.as_deref(), &versions, log).map(|_| Outcome::Nothing)
        }),
        Action::SaveSite(e) => jobs.spawn(true, move |app, log| {
            let set = crate::sites::SiteSettings {
                docroot: e.docroot.clone(),
                versions: e.versions.clone(),
                php: e.php.clone(),
                env: e.env.clone(),
                port: e.port,
            };
            app.save_site_if_current(&e.name, &set, e.original.as_deref(), log)?;
            Ok(Outcome::SiteSaved(Box::new(e)))
        }),
        Action::Discover => jobs.spawn_keyed("discover".into(), |app, log| {
            if packages::discover(app, log)? == 0 {
                log("No new versions since the last check.");
            }
            Ok(Outcome::Nothing)
        }),
        Action::Ext(e, on) => {
            jobs.spawn(true, move |app, log| app.toggle_extension(&e, on, None, log).map(|_| Outcome::Nothing))
        }
        Action::ExtFor(v, e, on) => {
            jobs.spawn(true, move |app, log| app.toggle_extension(&e, on, Some(&v), log).map(|_| Outcome::Nothing))
        }
        Action::TrustCa => jobs.spawn_keyed("trust".into(), |app, log| {
            log(if ssl::trust(&app.paths)? {
                "Local CA trusted. Restart your browser if it still warns."
            } else {
                "The CA was not trusted (cancelled)."
            });
            Ok(Outcome::Probe(run_probe(app)))
        }),
        Action::UntrustCa => jobs.spawn(false, |app, log| {
            log(if ssl::untrust(&app.paths)? {
                "The local CA is no longer trusted."
            } else {
                "The CA was left as it is (cancelled)."
            });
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
        Action::BackupNow => jobs.spawn_keyed("backup".into(), |app, log| {
            database::auto_backup(app, log, true)?;
            Ok(Outcome::History(database::history::history(app)))
        }),
        Action::BackupHistory => {
            jobs.spawn_keyed("history".into(), |app, _| Ok(Outcome::History(database::history::history(app))))
        }
        Action::ReviewBackup(path) => {
            jobs.spawn(true, move |app, _| Ok(Outcome::Review(Box::new(database::history::preview(app, &path)?))))
        }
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
            let site = app
                .sites()
                .into_iter()
                .find(|s| s.name == name)
                .ok_or_else(|| anyhow::anyhow!("No site named {name}"))?;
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
        Action::OpenMail => {
            report(jobs, winutil::open_url(&format!("http://127.0.0.1:{}/", jobs.app.settings.port("mailpit_ui"))))
        }
        Action::OpenDatabase => report(jobs, open_database(&jobs.app)),
        Action::ShowWindow => jobs.show(),
        _ => return false,
    }
    true
}

pub(super) fn report(jobs: &Jobs, r: Result<()>) {
    if let Err(e) = r {
        jobs.log(&format!("ERROR: {e:#}"));
    }
}

pub(super) fn local_url(app: &App, path: &str) -> String {
    let port = app.settings.port("http");
    if port == 80 {
        format!("http://localhost{path}")
    } else {
        format!("http://localhost:{port}{path}")
    }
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

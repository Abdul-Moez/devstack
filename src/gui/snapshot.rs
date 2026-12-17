use super::*;
#[derive(Clone, Default)]
pub struct Row {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) tool: String,
    pub(super) status: String,
    pub(super) ports: String,
    pub(super) enabled: bool,
    pub(super) installed: bool,
    pub(super) versions: Vec<String>,
    pub(super) active: Option<String>,
    /// The chosen project sets this tool's version.
    pub(super) overridden: bool,
    /// Versions that are Laragon's (used in place).
    pub(super) laragon: Vec<String>,
    /// Seconds since it started (when it runs).
    pub(super) uptime: Option<u64>,
}

impl Row {
    pub(super) fn up(&self) -> bool {
        self.status == "running" || self.status == "degraded"
    }
}

/// An extra PHP pool (a version some site pins).
#[derive(Clone)]
pub struct PoolRow {
    pub(super) version: String,
    pub(super) number: String,
    pub(super) sites: Vec<String>,
    pub(super) ports: Vec<u16>,
    pub(super) running: bool,
}

/// One PHP version's extensions (the main one first, then each extra pool's).
#[derive(Clone)]
pub struct PhpInfo {
    pub(super) version: String,
    pub(super) number: String,
    pub(super) thread_safe: bool,
    /// (enabled, name), sorted by name
    pub(super) extensions: Vec<(bool, String)>,
}

/// A site with what the pages show about it, read off the window thread.
#[derive(Clone)]
pub struct SiteInfo {
    pub(super) site: Site,
    pub(super) requirements: Vec<String>,
    pub(super) proxy_up: bool,
    pub(super) stack: Vec<&'static str>,
    /// `.env.<name>` files next to artisan (names only).
    pub(super) env_files: Vec<String>,
    /// The web folder's .htaccess has php_value / php_flag lines.
    pub(super) htaccess_php: bool,
    /// A subfolder that holds the index file when the web folder has none.
    pub(super) hint: Option<String>,
    pub(super) has_public: bool,
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub(super) rows: Vec<Row>,
    pub(super) workspace: crate::core::launch::Workspace,
    pub(super) recent: Vec<String>,
    pub(super) pools: Vec<PoolRow>,
    /// (host, version) of sites pinned to a PHP that isn't installed.
    pub(super) missing_pins: Vec<(String, String)>,
    pub(super) sites: Vec<SiteInfo>,
    pub(super) skipped: Vec<Skipped>,
    pub(super) sharing: Option<ProcRec>,
    /// The main PHP first, then the extra pools' versions.
    pub(super) php: Vec<PhpInfo>,
    pub(super) catalogue: Vec<Package>,
    pub(super) recipes: Vec<Recipe>,
    /// tool -> (installed versions, active version)
    pub(super) installed: HashMap<String, (Vec<String>, Option<String>)>,
    /// tool -> default version (what Default means in a project's settings)
    pub(super) defaults: HashMap<String, String>,
    pub(super) external: HashSet<String>,
    pub(super) project: Option<String>,
    pub(super) ssl_on: bool,
    pub(super) web_port: u16,
    pub(super) lan_on: bool,
    pub(super) web: String,
    pub(super) template: String,
    pub(super) www: PathBuf,
    pub(super) root: PathBuf,
    /// The active MySQL's data folder and whether it is Laragon's.
    pub(super) mysql_data: Option<(PathBuf, bool)>,
    pub(super) backup_enabled: bool,
    pub(super) backup_hours: u64,
    pub(super) backup_keep: u64,
    pub(super) last_backup: Option<u64>,
    pub(super) php_limits: String,
    pub(super) xdebug: bool,
    /// .log files in the logs folder (for the Logs page's source list).
    pub(super) log_files: Vec<String>,
    /// Ports devstack's own services are set to.
    pub(super) reserved_ports: Vec<u16>,
    /// This computer's address on the local network, when it has one.
    pub(super) lan_ip: Option<String>,
}

impl Snapshot {
    pub(super) fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.id == id)
    }
    pub(super) fn web_up(&self) -> bool {
        self.row(&self.web).is_some_and(|r| r.status == "running")
    }
    pub(super) fn without_services(&self) -> (&'static str, &'static str) {
        if self.main_php().is_some() {
            ("PHP is installed", "Install Apache or Nginx to serve PHP projects in your browser.")
        } else if self.installed.values().any(|(versions, _)| !versions.is_empty()) {
            (
                "No services installed",
                "Your installed tools are available. Add a web server or database when you need one.",
            )
        } else {
            (
                "Nothing is installed yet",
                "Choose individual tools or install PHP, Apache, MySQL, Mailpit, Composer and phpMyAdmin together.",
            )
        }
    }
    pub(super) fn main_php(&self) -> Option<&PhpInfo> {
        self.php.first()
    }
}

/// Everything the pages draw from. Runs on a background thread.
pub(super) fn build_snapshot(app: &App) -> Snapshot {
    // Version folders and the state file are read once for the whole snapshot.
    app.with_versions_memo(|| app.state.read_once(|| snapshot_inner(app)))
}

fn snapshot_inner(app: &App) -> Snapshot {
    // Pick up changes made with `ds` (or by hand) while the window is open.
    app.settings.refresh();
    let _ = app.secrets.refresh();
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
            let uptime =
                s.records(app).iter().find(|r| alive(r)).filter(|r| r.ctime > 0).map(|r| now.saturating_sub(r.ctime));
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
    let workspace = app.workspace().unwrap_or_default();
    let listening = sites.iter().any(|s| s.proxy.is_some()).then(crate::procs::listening);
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
                requirements: workspace.requirements(&s),
                proxy_up: s.proxy.is_none_or(|port| listening.as_ref().is_some_and(|ports| ports.contains_key(&port))),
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
            extensions: configs::php_available_extensions(v)
                .into_iter()
                .filter(|e| e != "opcache")
                .map(|e| (on.contains(&e), e))
                .collect(),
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
        workspace,
        recent: serde_json::from_value(app.state.value("recent_projects")).unwrap_or_default(),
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
        web_port: s.port(if s.bool("ssl") { "https" } else { "http" }),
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
        last_backup: database::last_mysql_backup(app),
        php_limits,
        xdebug: s.bool("php.xdebug"),
        reserved_ports: crate::sites::reserved_ports(app),
        lan_ip: lan_ip(),
        log_files: {
            let mut f: Vec<String> = std::fs::read_dir(&app.paths.logs)
                .map(|rd| {
                    rd.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| n.ends_with(".log"))
                        .collect()
                })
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
pub(super) fn tail_lines(path: &std::path::Path, n: usize) -> Vec<String> {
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
            let _ = (
                s.status(&app),
                s.installed(&app),
                s.ports(&app),
                s.enabled(&app),
                app.versions(s.tool()),
                app.active(s.tool()),
            );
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
pub(super) fn human_size(s: &str) -> String {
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
    pub(super) ca_trusted: Option<bool>,
    pub(super) on_path: Option<bool>,
    /// Days since cacert.pem was written.
    pub(super) cacert_days: Option<u64>,
    /// port -> program holding it (not devstack's own running services).
    pub(super) busy_ports: HashMap<u16, String>,
}

pub(super) fn run_probe(app: &App) -> Probe {
    let own: HashSet<u16> = app.services().iter().filter(|s| s.running(app)).flat_map(|s| s.ports(app)).collect();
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

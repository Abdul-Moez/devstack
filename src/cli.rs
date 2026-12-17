//! Command line: `ds <command>`. Run `ds --help` for the list.

use std::io::Write;
use std::path::PathBuf;

use anyhow::{anyhow, Result};
use clap::{Parser, Subcommand};

use crate::core::App;
use crate::error::needs_force;
use crate::{database, hosts, packages, quickapp, share, ssl, updates, versions};

#[derive(Parser)]
#[command(name = "ds", version, about = "devstack command line")]
struct Cli {
    /// Use another devstack folder (for development).
    #[arg(long, hide = true)]
    root: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Start all enabled services, or the ones named.
    Start { ids: Vec<String> },
    /// Stop everything, or the services named.
    Stop {
        ids: Vec<String>,
        #[arg(long)]
        force: bool,
    },
    /// Restart one service.
    Restart { id: String },
    /// Regenerate configs, certificates and hosts; restart what changed.
    Reload,
    /// Show services.
    Status,
    /// List sites from www/.
    Sites,
    /// Start the services in a project’s profile and open its local address.
    Open { name: String },
    /// List installed versions.
    Versions { tool: Option<String> },
    /// Switch version: ds use php php-8.4.14-ts
    Use { tool: String, name: String },
    /// Choose the web server: apache | nginx | none
    Web { which: String },
    /// Enable a service (starts with Start All).
    Enable { id: String },
    /// Disable a service.
    Disable { id: String },
    /// List Quick add packages.
    Packages,
    /// Quick add: download and install packages.
    Add { ids: Vec<String> },
    /// List Quick app recipes.
    Recipes,
    /// Quick app: ds new Laravel myapp
    New { recipe: String, name: String },
    /// PHP extensions: ds ext | ds ext on gd | ds ext off xdebug
    Ext { action: Option<String>, name: Option<String> },
    /// Protect local credentials or move them between Windows accounts.
    #[command(subcommand)]
    Secrets(SecretsCmd),
    /// Database backups, recovery and MySQL tools.
    #[command(subcommand)]
    Db(DbCmd),
    /// Share a site through ngrok.
    Share { site: String },
    /// Stop sharing.
    Unshare,
    /// Add/remove devstack tools on your user PATH: add | remove
    Path { action: String },
    /// Local HTTPS: on | off | trust | untrust | status
    Ssl { action: String },
    /// Let other devices on your network open your sites: on | off (default off)
    Lan { action: String },
    /// Projects with their own versions.
    ///   ds project                          show the chosen project and every project's versions
    ///   ds project use <name> | none        switch to a project's versions (none = defaults)
    ///   ds project set <name> <tool> <version|default>   e.g. ds project set shop php php-7.4.33-ts
    ///   ds project root <name> <folder|default>          the folder inside the project that holds index.php
    #[command(verbatim_doc_comment)]
    Project { action: Option<String>, name: Option<String>, tool: Option<String>, version: Option<String> },
    /// A site's own PHP version and environment values.
    ///   ds site <name>                            show them
    ///   ds site <name> php <version|default>      run the site on its own PHP (default = the main PHP)
    ///   ds site <name> env NAME=value             set a value (repeat to set several)
    ///   ds site <name> env --unset NAME           remove a value
    ///   ds site <name> port <number|none>         also serve it at http://<this PC's IP>:<number>
    #[command(verbatim_doc_comment)]
    Site {
        name: String,
        action: Option<String>,
        values: Vec<String>,
        #[arg(long)]
        unset: Option<String>,
    },
    /// Look for new versions of every tool (and new Laravel majors) now.
    Discover,
    /// Use an existing Laragon's projects, installed versions and databases (in place).
    ///   ds laragon                show what's found and what's in use
    ///   ds laragon on [folder]    use it (folder defaults to the one found)
    ///   ds laragon off            back to devstack's own folders
    #[command(verbatim_doc_comment)]
    Laragon { action: Option<String>, folder: Option<PathBuf> },
    /// Check for updates now: new versions, PHP patches, cacert.pem.
    Update,
    /// Check the setup.
    Doctor,
    /// Open a terminal with devstack tools on PATH.
    Terminal,
    /// Run devstack when Windows starts: on | off
    Autostart { action: String },
    /// First-time setup (used by the installer): download packages and enable their services.
    Setup {
        /// Quick add ids, comma separated (e.g. php-8.4,apache,mysql-8.4,mailpit)
        #[arg(long, value_delimiter = ',')]
        packages: Vec<String>,
        /// Wait for Enter before closing if something failed.
        #[arg(long)]
        pause_on_error: bool,
    },
    #[command(name = "_elevated", hide = true)]
    Elevated { task: String, arg: String },
    /// Show what Quick add entries resolve to (URL, folder, checksum) without downloading.
    /// No ids = every entry.
    #[command(hide = true)]
    Resolve { ids: Vec<String> },
}

#[derive(Subcommand)]
enum SecretsCmd {
    /// Encrypt an existing plaintext secrets.json for the current Windows account.
    Protect,
    /// Write usr/secrets.transfer.json using a new transfer passphrase.
    Export,
    /// Read usr/secrets.transfer.json into an installation without secrets.json.
    Import,
}

fn password_line(prompt: &str) -> Result<String> {
    use std::io::IsTerminal;
    if std::io::stdin().is_terminal() {
        #[cfg(windows)]
        return crate::winutil::hidden_input(|| read_line(prompt));
        #[cfg(not(windows))]
        return Err(anyhow!("Provide the passphrase through standard input."));
    }
    read_line("")
}

fn credentials(root: Option<PathBuf>, action: SecretsCmd) -> Result<()> {
    let usr = root.unwrap_or_else(crate::paths::find_root).join("usr");
    match action {
        SecretsCmd::Protect => {
            crate::secrets::Secrets::open(usr.join("secrets.json"))?.protect_local()?;
            log("Encrypted local credentials for this Windows account.");
        }
        SecretsCmd::Export => {
            let pass = password_line("New transfer passphrase (12 or more characters): ")?;
            anyhow::ensure!(pass == password_line("Repeat passphrase: ")?, "Passphrases differ.");
            crate::secrets::transfer::export(&usr, &pass)?;
            log("Encrypted credentials saved to usr/secrets.transfer.json. Keep your passphrase separately.");
        }
        SecretsCmd::Import => {
            crate::secrets::transfer::import(&usr, &password_line("Transfer passphrase: ")?)?;
            log("Credentials imported. Restart Devstack to use them.");
        }
    }
    Ok(())
}

#[derive(Subcommand)]
enum DbCmd {
    Create {
        name: String,
    },
    List,
    /// Change the root password. Leave the password out to type it (keeps it out of the
    /// command history and the process list).
    Password {
        new: Option<String>,
    },
    /// Tell devstack the root password the databases already have (nothing changes on the server).
    #[command(name = "known-password")]
    KnownPassword {
        password: Option<String>,
    },
    Backup,
    /// Restore the newest backup for this data folder, or specify a folder for a legacy backup
    /// (a folder name inside backup\mysql, or a full path).
    Restore {
        /// Restore a PostgreSQL cluster. Stop the matching version first.
        #[arg(long)]
        postgresql: bool,
        folder: Option<PathBuf>,
    },
    Recover,
}

fn log(msg: &str) {
    println!("{msg}");
    let _ = std::io::stdout().flush();
}

/// One line from stdin, without its line ending (spaces inside are kept).
fn read_line(prompt: &str) -> Result<String> {
    print!("{prompt}");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s.trim_end_matches(['\r', '\n']).to_string())
}

fn confirm(question: &str) -> bool {
    print!("{question} [y/N] ");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    std::io::stdin().read_line(&mut s).is_ok() && matches!(s.trim().to_lowercase().as_str(), "y" | "yes")
}

/// Parse args and run. Returns the process exit code.
pub fn run(args: Vec<String>) -> i32 {
    crate::winutil::keep_std_handles_private();
    let cli = match Cli::try_parse_from(args) {
        Ok(c) => c,
        Err(e) => {
            let _ = e.print();
            return if e.use_stderr() { 2 } else { 0 };
        }
    };
    // The UAC helper runs with admin rights. It does its one job before anything else is
    // loaded: no settings, no folders created, nothing read from devstack's folder.
    if let Cmd::Elevated { task, arg } = &cli.cmd {
        return match task.as_str() {
            "hosts" => hosts::apply_staged(std::path::Path::new(arg)).unwrap_or(1),
            _ => 2,
        };
    }
    // Import must also work before this account has usable local credentials.
    if let Cmd::Secrets(action) = cli.cmd {
        return match credentials(cli.root, action) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("Error: {e:#}");
                1
            }
        };
    }
    let app = match App::new(cli.root.clone()) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("Error: {e:#}");
            return 1;
        }
    };
    match dispatch(&app, cli.cmd) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("Error: {e:#}");
            1
        }
    }
}

fn dispatch(app: &App, cmd: Cmd) -> Result<i32> {
    match cmd {
        Cmd::Elevated { .. } | Cmd::Secrets(_) => return Ok(2), // handled in run(), before App is created
        Cmd::Start { ids } => {
            if ids.is_empty() {
                return Ok(if app.start_all(&log)?.is_empty() { 0 } else { 1 });
            }
            for id in ids {
                app.start(&id, &log)?;
            }
        }
        Cmd::Stop { ids, force } => {
            if ids.is_empty() {
                let pending = app.stop_all(&log, force)?;
                if !pending.is_empty() && confirm("Force stop?") {
                    app.stop_all(&log, true)?;
                }
            } else {
                for id in ids {
                    if let Err(e) = app.stop(&id, &log, force) {
                        if needs_force(&e).is_some() {
                            log(&e.to_string());
                            if confirm("Force stop?") {
                                app.stop(&id, &log, true)?;
                            }
                        } else {
                            return Err(e);
                        }
                    }
                }
            }
        }
        Cmd::Restart { id } => app.restart(&id, &log)?,
        Cmd::Reload => app.reload(&log)?,
        Cmd::Status => {
            for s in app.services() {
                let v = s.version(app);
                let st = s.status(app);
                let ports = if s.installed(app) && st != "in Apache" { s.ports(app) } else { vec![] };
                let port = match ports.len() {
                    0 => String::new(),
                    1 => ports[0].to_string(),
                    2 => format!("{},{}", ports[0], ports[1]),
                    n => format!("{}-{}", ports[0], ports[n - 1]),
                };
                log(&format!(
                    "  [{}] {:<11} {:<14} {:<34} {port}",
                    if s.enabled(app) { "on " } else { "off" },
                    s.name(),
                    st,
                    v.map(|v| v.name).unwrap_or_else(|| "-".into())
                ));
            }
            for p in crate::services::extra_pools(app, &app.sites()) {
                let st = if crate::services::extra_pool_running(app, &p.version.name) { "running" } else { "stopped" };
                log(&format!(
                    "  [own] {:<11} {:<14} {:<34} {}  ({})",
                    format!("PHP {}", p.version.number()),
                    st,
                    p.version.name,
                    crate::services::port_range(&p.ports),
                    p.sites.join(", ")
                ));
            }
            if let Some(r) = share::running(app) {
                log(&format!("  sharing {} at {}", r.site.unwrap_or_default(), r.url.unwrap_or_default()));
            }
            log(&format!("  project: {}", app.project().unwrap_or_else(|| "none (default versions)".into())));
        }
        Cmd::Laragon { action, folder } => match action.as_deref() {
            None => {
                match crate::laragon::detect(app) {
                    Some(r) => log(&format!("Laragon: {}", r.display())),
                    None => log(r"No Laragon found (looked above devstack's folder and in C:\laragon … G:\laragon)."),
                }
                let on = |b: bool| if b { "yes" } else { "no" };
                log(&format!("  projects folder: {}", app.paths().www.display()));
                log(&format!(
                    "  using its versions: {}   using its databases: {}",
                    on(crate::laragon::versions_on(app)),
                    on(crate::laragon::data_on(app))
                ));
                for tool in ["php", "mysql", "nodejs", "python"] {
                    let theirs: Vec<String> =
                        app.versions(tool).into_iter().filter(|v| v.external).map(|v| v.name).collect();
                    if !theirs.is_empty() {
                        log(&format!("  {tool}: {}", theirs.join(", ")));
                    }
                }
                if let Some(v) = app.active("mysql") {
                    log(&format!(
                        "  MySQL data folder for {}: {}",
                        v.name,
                        crate::services::mysql_data_dir(app, &v).display()
                    ));
                }
            }
            Some("on") => {
                let root = folder
                    .or_else(|| crate::laragon::detect(app))
                    .ok_or_else(|| anyhow!("No Laragon found. Use: ds laragon on <folder>"))?;
                crate::laragon::use_all(app, &root, &log)?;
            }
            Some("off") => crate::laragon::stop_using(app, &log)?,
            Some(other) => {
                return Err(anyhow!(
                    "Unknown action '{other}'. Use: ds laragon | ds laragon on [folder] | ds laragon off"
                ))
            }
        },
        Cmd::Discover => {
            let n = packages::discover(app, &log)?;
            log(&if n == 0 {
                "No new versions since the last check.".to_string()
            } else {
                format!("{n} new version(s) added; see ds packages.")
            });
        }
        Cmd::Project { action, name, tool, version } => match action.as_deref() {
            None => {
                log(&format!("Chosen: {}", app.project().unwrap_or_else(|| "none (default versions)".into())));
                for s in app.sites() {
                    let v = if s.versions.is_empty() {
                        "default versions".to_string()
                    } else {
                        s.versions.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ")
                    };
                    log(&format!("  {:<24} {v}", s.name));
                }
            }
            Some("use") => {
                let n = name.ok_or_else(|| anyhow!("Which project? ds project use <name> | none"))?;
                app.set_project(if matches!(n.as_str(), "none" | "default") { None } else { Some(n.as_str()) }, &log)?;
            }
            Some("set") => {
                let (Some(n), Some(t), Some(v)) = (name, tool, version) else {
                    return Err(anyhow!("Use: ds project set <name> <tool> <version|default>"));
                };
                if !crate::core::PROJECT_TOOLS.contains(&t.as_str()) {
                    return Err(anyhow!("Projects can set: {}", crate::core::PROJECT_TOOLS.join(", ")));
                }
                let site = app
                    .sites()
                    .into_iter()
                    .find(|s| s.name == n)
                    .ok_or_else(|| anyhow!("No project called {n} in www."))?;
                let original = crate::sites::SiteSettings::of(&site);
                let mut edit = original.clone();
                let versions = &mut edit.versions;
                if v == "default" {
                    versions.remove(&t);
                } else if app.versions(&t).iter().any(|x| x.name == v) {
                    versions.insert(t, v);
                } else {
                    return Err(anyhow!("{v} isn't installed. Run 'ds versions {t}'."));
                }
                app.save_site_if_current(&n, &edit, Some(&original), &log)?;
            }
            Some("root") => {
                let (Some(n), Some(folder)) = (name, tool) else {
                    return Err(anyhow!("Use: ds project root <name> <folder|default>"));
                };
                let site = app
                    .sites()
                    .into_iter()
                    .find(|s| s.name == n)
                    .ok_or_else(|| anyhow!("No project called {n} in www."))?;
                let original = crate::sites::SiteSettings::of(&site);
                let mut edit = original.clone();
                edit.docroot = (folder != "default").then_some(folder);
                app.save_site_if_current(&n, &edit, Some(&original), &log)?;
                let site = app
                    .sites()
                    .into_iter()
                    .find(|s| s.name == n)
                    .ok_or_else(|| anyhow!("No project called {n} in www."))?;
                log(&format!("{} is served from {}", site.host, site.docroot.display()));
            }
            Some(other) => return Err(anyhow!("Unknown action '{other}'. Use: ds project | use | set | root")),
        },
        Cmd::Open { name } => {
            let url = app.launch_site(&name, &log)?;
            crate::winutil::open_url(&url)?;
            if let Err(e) = app.record_open(&name) {
                log(&format!("Couldn't update recent projects: {e:#}"));
            }
        }
        Cmd::Sites => {
            let (sites, skipped) = crate::sites::discover_all(app);
            for s in sites {
                let php = s.php.as_deref().map(|p| format!("  [{p}]")).unwrap_or_default();
                log(&format!("  {:<40} {}{php}", s.url(), s.docroot.display()));
            }
            for k in skipped {
                log(&format!("  not served: {} ({})", k.folder, k.reason));
            }
        }
        Cmd::Site { name, action, values, unset } => {
            let site = app
                .sites()
                .into_iter()
                .find(|s| s.name == name || s.host == name)
                .ok_or_else(|| anyhow!("No site called {name} in www."))?;
            let original = crate::sites::SiteSettings::of(&site);
            let mut set = original.clone();
            match action.as_deref() {
                None => {
                    log(&format!("{}: PHP {}", site.host, site.php.as_deref().unwrap_or("follows the main PHP")));
                    if let Some(p) = site.port {
                        log(&format!("  also on port {p} for your network"));
                    }
                    for (k, v) in &site.env {
                        log(&format!("  {k} = {v}"));
                    }
                }
                Some("php") => {
                    let v = values.first().ok_or_else(|| anyhow!("Use: ds site <name> php <version|default>"))?;
                    let pin = if v == "default" { None } else { Some(v.as_str()) };
                    set.php = pin.map(str::to_string);
                    app.save_site_if_current(&site.name, &set, Some(&original), &log)?;
                }
                Some("env") => {
                    let mut env = site.env.clone();
                    if let Some(k) = unset {
                        env.retain(|(n, _)| !n.eq_ignore_ascii_case(&k));
                    }
                    for pair in &values {
                        let (k, v) =
                            pair.split_once('=').ok_or_else(|| anyhow!("Use NAME=value, e.g. APP_ENV=maktaba"))?;
                        env.retain(|(n, _)| !n.eq_ignore_ascii_case(k));
                        env.push((k.to_string(), v.to_string()));
                    }
                    set.env = env;
                    app.save_site_if_current(&site.name, &set, Some(&original), &log)?;
                }
                Some("port") => {
                    let v = values.first().ok_or_else(|| anyhow!("Use: ds site <name> port <number|none>"))?;
                    set.port = if matches!(v.as_str(), "none" | "off" | "0") {
                        None
                    } else {
                        Some(v.parse().map_err(|_| anyhow!("{v} isn't a port number."))?)
                    };
                    app.save_site_if_current(&site.name, &set, Some(&original), &log)?;
                }
                Some(other) => return Err(anyhow!("Unknown action '{other}'. Use: ds site <name> | php | env | port")),
            }
        }
        Cmd::Versions { tool } => {
            let tools: Vec<String> = match tool {
                Some(t) => vec![t],
                None => versions::TOOLS.iter().map(|(t, _, _)| t.to_string()).collect(),
            };
            let single = tools.len() == 1;
            for t in tools {
                let vs = app.versions(&t);
                if vs.is_empty() && !single {
                    continue;
                }
                let active = app.active(&t);
                log(&format!("{t}:"));
                for v in &vs {
                    log(&format!("  {} {}", if active.as_ref() == Some(v) { "*" } else { " " }, v.name));
                }
                if vs.is_empty() {
                    log("    (none installed)");
                }
            }
        }
        Cmd::Use { tool, name } => app.switch_version(&tool, &name, &log)?,
        Cmd::Web { which } => {
            let w = match which.as_str() {
                "apache" | "nginx" => which.as_str(),
                "none" => "",
                _ => return Err(anyhow!("Choose apache, nginx or none.")),
            };
            app.set_web_server(w, &log)?;
        }
        Cmd::Enable { id } => {
            app.find_svc(&id)?.set_enabled(app, true)?;
            log(&format!("{id} enabled"));
        }
        Cmd::Disable { id } => {
            app.find_svc(&id)?.set_enabled(app, false)?;
            log(&format!("{id} disabled"));
        }
        Cmd::Packages => {
            for p in packages::catalogue(app) {
                log(&format!("  {:<20} {}", p.id, p.label));
            }
        }
        Cmd::Add { ids } => {
            for id in ids {
                packages::install(app, &packages::find(app, &id)?, &log)?;
            }
            app.generate(&log)?;
        }
        Cmd::Recipes => {
            for r in quickapp::recipes(app) {
                log(&format!("  {}", r.name));
            }
        }
        Cmd::New { recipe, name } => {
            let r = quickapp::recipes(app)
                .into_iter()
                .find(|r| r.name.eq_ignore_ascii_case(&recipe))
                .ok_or_else(|| anyhow!("No recipe named '{recipe}'. Run 'ds recipes'."))?;
            quickapp::create(app, &r, &name, &log)?;
        }
        Cmd::Ext { action, name } => {
            let v = app.active("php").ok_or_else(|| anyhow!("PHP is not installed."))?;
            match action.as_deref() {
                Some(a @ ("on" | "off")) => {
                    let n = name.ok_or_else(|| anyhow!("Which extension?"))?;
                    app.toggle_extension(&n, a == "on", None, &log)?;
                }
                Some(_) => return Err(anyhow!("Use: ds ext on <name> | ds ext off <name>")),
                None => {
                    let mut on = crate::configs::php_enabled_extensions(app, &v);
                    if app.settings.bool("php.xdebug") {
                        on.push("xdebug".into());
                    }
                    for e in crate::configs::php_available_extensions(&v) {
                        log(&format!("  [{}] {e}", if on.contains(&e) { "x" } else { " " }));
                    }
                }
            }
        }
        Cmd::Db(db) => {
            let t = database::MySqlTools::new(app);
            match db {
                DbCmd::Create { name } => {
                    t.create_database(&name)?;
                    log(&format!("Created {name}"));
                }
                DbCmd::List => {
                    for d in t.databases()? {
                        log(&format!("  {d}"));
                    }
                }
                DbCmd::Password { new } => {
                    t.change_root_password(&new.map_or_else(|| password_line("New root password: "), Ok)?, &log)?
                }
                DbCmd::KnownPassword { password } => {
                    t.remember_root_password(&password.map_or_else(|| password_line("Root password: "), Ok)?, &log)?
                }
                DbCmd::Backup => database::auto_backup(app, &log, true)?,
                DbCmd::Restore { folder, postgresql: true } => {
                    let path = match folder {
                        None => database::history::newest_postgres(app)?,
                        Some(dir) => app.paths.backup.join("postgresql").join(dir),
                    };
                    let review = database::history::preview(app, &path)?;
                    anyhow::ensure!(review.engine == "postgresql", "Choose a PostgreSQL backup");
                    log(&review.preview());
                    if confirm("Restore the entire PostgreSQL cluster?") {
                        database::history::restore_confirmed(app, &review, &log)?;
                    }
                }
                DbCmd::Restore { folder, postgresql: false } => {
                    let base = app.paths.backup.join("mysql");
                    let automatic = folder.is_none();
                    let dir = match folder {
                        Some(f) if f.is_absolute() => f,
                        Some(f) => base.join(f),
                        None => t.newest_for_current()?.ok_or_else(|| anyhow!(
                            "No verified backup for the current data folder in {}. For an older backup use 'ds db restore <folder>'.", base.display()
                        ))?,
                    };
                    if automatic {
                        let review = database::history::preview(app, &dir)?;
                        log(&review.preview());
                        if confirm("Restore these databases?") {
                            database::history::restore_confirmed(app, &review, &log)?;
                        }
                    } else if confirm(&format!(
                        "Load the backup in {} into MySQL? Databases with the same names are replaced.",
                        dir.display()
                    )) {
                        t.restore(&dir, &log)?;
                    }
                }
                DbCmd::Recover => {
                    if confirm("Move the current MySQL data folder aside and start with an empty one?") {
                        if let Some(newest) = t.recover(&log)? {
                            let review = database::history::preview(app, &newest)?;
                            log(&review.preview());
                            if confirm("Restore these databases?") {
                                database::history::restore_confirmed(app, &review, &log)?;
                            }
                        }
                    }
                }
            }
        }
        Cmd::Share { site } => {
            let s = app
                .sites()
                .into_iter()
                .find(|s| s.name == site || s.host == site)
                .ok_or_else(|| anyhow!("No site named {site}"))?;
            log(&share::start(app, &s, &log)?);
        }
        Cmd::Unshare => share::stop(app, &log)?,
        Cmd::Path { action } => match action.as_str() {
            "add" => app.add_to_path(&log)?,
            "remove" => app.remove_from_path(&log)?,
            _ => return Err(anyhow!("Use: ds path add | ds path remove")),
        },
        Cmd::Ssl { action } => match action.as_str() {
            "on" | "off" => app.set_ssl(action == "on", &log)?,
            "trust" => log(if ssl::trust(&app.paths)? { "Trusted" } else { "Not trusted (cancelled?)" }),
            "untrust" => {
                ssl::untrust(&app.paths)?;
            }
            "status" => log(&format!(
                "HTTPS {}; CA trusted: {}",
                if app.settings.bool("ssl") { "on" } else { "off" },
                ssl::is_trusted(&app.paths).unwrap_or(false)
            )),
            _ => return Err(anyhow!("Use: ds ssl on|off|trust|untrust|status")),
        },
        Cmd::Lan { action } => match action.as_str() {
            "on" | "off" => {
                app.set_lan(action == "on", &log)?;
                log(if action == "on" {
                    "Sites are reachable from other devices on your network (Windows may ask to allow Apache/Nginx through the firewall)."
                } else {
                    "Sites are reachable from this computer only."
                });
            }
            _ => return Err(anyhow!("Use: ds lan on | ds lan off")),
        },
        Cmd::Update => {
            updates::daily(app, &log, true)?;
        }
        Cmd::Doctor => {
            let mut bad = 0;
            for (ok, msg) in app.doctor() {
                if !ok {
                    bad += 1;
                }
                log(&format!("  {} {msg}", if ok { "ok " } else { "!! " }));
            }
            return Ok(if bad > 0 { 1 } else { 0 });
        }
        Cmd::Terminal => app.open_terminal()?,
        Cmd::Autostart { action } => match action.as_str() {
            "on" | "off" => {
                app.set_autostart(action == "on")?;
                log(&format!("Run at Windows startup: {action}"));
            }
            _ => return Err(anyhow!("Use: ds autostart on | ds autostart off")),
        },
        Cmd::Setup { packages: ids, pause_on_error } => return setup(app, &ids, pause_on_error),
        Cmd::Resolve { ids } => {
            let all = packages::catalogue(app);
            let mut bad = 0;
            for p in all.iter().filter(|p| ids.is_empty() || ids.contains(&p.id)) {
                match packages::resolve(app, p) {
                    Ok(r) => {
                        let sum = match (&r.sha256, &r.sha512) {
                            (Some(_), _) => "sha256",
                            (_, Some(_)) => "sha512",
                            _ => "no checksum",
                        };
                        log(&format!("  ok  {:<18} {:<26} {sum:<11} {}", p.id, r.folder, r.url));
                    }
                    Err(e) => {
                        bad += 1;
                        log(&format!("  !!  {:<18} {e:#}", p.id));
                    }
                }
            }
            return Ok(i32::from(bad > 0));
        }
    }
    Ok(0)
}

/// Download the chosen packages, enable the services they belong to, pick the web server.
fn setup(app: &App, ids: &[String], pause_on_error: bool) -> Result<i32> {
    let failed = packages::install_set(app, ids, &log)?;
    if failed.is_empty() {
        log("\nAll done. Open devstack and click Start All.");
        Ok(0)
    } else {
        log(&format!(
            "\nThese couldn't be downloaded: {}. You can add them later on the Install page.",
            failed.join(", ")
        ));
        if pause_on_error {
            confirm("Press Enter to close");
        }
        Ok(1)
    }
}

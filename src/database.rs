//! MySQL/MariaDB and PostgreSQL helpers: create databases, root password, backups, recovery.

pub mod history;
mod postgres_restore;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::core::App;
use crate::error::service_err;
use crate::services::{mysql_bin, mysql_client_cnf, mysql_data_dir, Service};
use crate::util::{command, exe, now_secs, run, run_file_input, run_input, timestamp, CmdOut};
use crate::versions::Version;
use crate::Log;

const SYSTEM_DBS: &[&str] = &["information_schema", "performance_schema", "mysql", "sys"];

pub struct MySqlTools<'a> {
    app: &'a App,
}

impl<'a> MySqlTools<'a> {
    pub fn new(app: &'a App) -> Self {
        MySqlTools { app }
    }

    fn svc(&self) -> &dyn Service {
        self.app.svc("mysql")
    }

    fn version(&self) -> Result<Version> {
        self.svc().version(self.app).ok_or_else(|| service_err("MySQL is not installed."))
    }

    fn require_running(&self) -> Result<()> {
        if !self.svc().running(self.app) {
            return Err(service_err("Start MySQL first."));
        }
        Ok(())
    }

    fn client(&self, names: &[&str], args: Vec<String>) -> Result<std::process::Command> {
        let v = self.version()?;
        let mut all = vec![format!("--defaults-extra-file={}", mysql_client_cnf(self.app).display())];
        all.extend(args);
        Ok(command(mysql_bin(&v, names), all))
    }

    fn check(out: CmdOut) -> Result<String> {
        if out.ok() {
            Ok(out.stdout)
        } else {
            Err(service_err(out.message()))
        }
    }

    /// Run SQL through the mysql client. The statement goes in on stdin, never as an argument:
    /// it can carry a new root password, and arguments are visible in the process list.
    pub fn sql(&self, statement: &str) -> Result<String> {
        self.require_running()?;
        let c = self.client(&["mysql", "mariadb"], vec!["-N".into(), "-B".into()])?;
        Self::check(run_input(c, &format!("{statement}\n"), Duration::from_secs(60))?)
    }

    /// One database per line (a name may contain spaces).
    pub fn databases(&self) -> Result<Vec<String>> {
        Ok(self
            .sql("SHOW DATABASES")?
            .lines()
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect())
    }

    pub fn create_database(&self, name: &str) -> Result<()> {
        let name = name.trim();
        if name.is_empty() || name.len() > 64 || name.chars().any(|c| c == '`' || c.is_control()) {
            return Err(service_err("A database name can't be empty, longer than 64 characters, or hold a backtick."));
        }
        self.sql(&format!("CREATE DATABASE IF NOT EXISTS `{name}` CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci"))?;
        Ok(())
    }

    pub fn change_root_password(&self, new: &str, log: Log) -> Result<()> {
        if new.chars().any(char::is_control) {
            return Err(service_err("A password can't hold line breaks or other control characters."));
        }
        // A quote is doubled (right in every SQL mode). A backslash is only an escape
        // character when NO_BACKSLASH_ESCAPES is off, so it is doubled only then.
        let no_backslash =
            self.sql("SELECT @@SESSION.sql_mode").is_ok_and(|m| m.to_uppercase().contains("NO_BACKSLASH_ESCAPES"));
        let esc = if no_backslash { new.replace('\'', "''") } else { new.replace('\\', "\\\\").replace('\'', "''") };
        if let Err(e) = self.sql(&format!("ALTER USER 'root'@'localhost' IDENTIFIED BY '{esc}'; FLUSH PRIVILEGES;")) {
            // MySQL 5.6 has no ALTER USER ... IDENTIFIED BY.
            if self.sql(&format!("SET PASSWORD FOR 'root'@'localhost' = PASSWORD('{esc}'); FLUSH PRIVILEGES;")).is_err()
            {
                return Err(e);
            }
        }
        self.app.secrets.set("mysql_root_password", json!(new))?;
        self.app.generate(log)?;
        log("MySQL root password changed");
        Ok(())
    }

    /// Tell devstack the root password the databases already have (for example one set in
    /// Laragon). Nothing changes on the server; if MySQL is running the password is tried first.
    pub fn remember_root_password(&self, password: &str, log: Log) -> Result<()> {
        let old = self.app.secrets.str("mysql_root_password");
        self.app.secrets.set("mysql_root_password", json!(password))?;
        if let Err(e) = self.app.generate(log) {
            self.app.secrets.set("mysql_root_password", json!(old))?;
            return Err(e);
        }
        if self.svc().running(self.app) && self.sql("SELECT 1").is_err() {
            self.app.secrets.set("mysql_root_password", json!(old))?;
            self.app.generate(log)?;
            return Err(service_err("MySQL didn't accept that password, so the old one was kept."));
        }
        log("Root password saved");
        Ok(())
    }

    /// Dump every user database. The run is written to `<timestamp>.partial` and only becomes a
    /// backup (`<timestamp>`) when every dump worked; only then are old backups pruned, so
    /// failed runs can never push good backups out. A run where some dumps failed keeps the
    /// good ones in `<timestamp>-incomplete` and returns an error naming the failed databases.
    pub fn backup_all(&self, log: Log) -> Result<Option<PathBuf>> {
        self.require_running()?;
        let dbs: Vec<String> =
            self.databases()?.into_iter().filter(|d| !SYSTEM_DBS.contains(&d.to_lowercase().as_str())).collect();
        let root = self.app.paths.backup.join("mysql");
        if dbs.is_empty() {
            // Nothing to dump (a fresh data folder, right after Recover): no run is made, so
            // empty runs can never push real backups out, and Recover never offers one.
            log("No databases to back up yet.");
            return Ok(None);
        }
        let version = self.version()?;
        let source = Source::mysql(self.app, &version);
        let (stamp, partial) = begin_run(&root)?;
        let mut files = vec![];
        let mut used: Vec<String> = vec![];
        let mut failed: Vec<String> = vec![];
        for db in &dbs {
            if db.starts_with('-') {
                log(&format!("Skipped database {db:?}: a name starting with '-' can't be passed to mysqldump safely."));
                failed.push(db.clone()); // the run is incomplete without it
                continue;
            }
            let filename = format!("{}.sql", dump_file_stem(db, &mut used));
            let file = partial.join(&filename);
            let c = self.client(
                &["mysqldump", "mariadb-dump"],
                vec![
                    "--single-transaction".into(),
                    "--routines".into(),
                    "--triggers".into(),
                    "--events".into(),
                    format!("--result-file={}", file.display()),
                    "--databases".into(),
                    db.clone(),
                ],
            )?;
            let ok = match run(c, Duration::from_secs(3600)) {
                Ok(r) if r.ok() && valid_dump(&file) => true,
                Ok(r) => {
                    log(&format!("Backup of {db} failed: {}", r.message()));
                    false
                }
                Err(e) => {
                    log(&format!("Backup of {db} failed: {e:#}"));
                    false
                }
            };
            if ok {
                files.push(filename);
            } else {
                let _ = fs::remove_file(&file);
                failed.push(db.clone());
            }
        }
        let databases = if failed.is_empty() { dbs.clone() } else { Vec::new() };
        let done = finish_run(&partial, &stamp, source.clone(), &version, files, databases, failed.is_empty())?;
        if failed.is_empty() {
            log(&format!("Backed up {} database(s) to {}", dbs.len(), done.display()));
            prune_runs(&root, self.app.settings.u64("backup.keep", 5) as usize, true, Some(&source));
            return Ok(Some(done));
        }
        prune_runs(&root, 2, false, Some(&source));
        Err(service_err(format!(
            "The backup is incomplete: {} failed. The databases that worked are in {}. Older backups were kept.",
            failed.join(", "),
            done.display()
        )))
    }

    /// Load every .sql file in a backup folder. Tries them all, then fails if any failed.
    pub fn restore(&self, folder: &Path, log: Log) -> Result<()> {
        self.require_running()?;
        let mut files: Vec<PathBuf> = if folder.join(MANIFEST).try_exists()? {
            let m = inspect_run(folder, true).ok_or_else(|| service_err("The backup is incomplete or has changed."))?;
            ensure!(matches!(m.source.engine.as_str(), "mysql" | "mariadb"), "This isn't a MySQL or MariaDB backup.");
            verify_files(folder, &m)?;
            m.files.into_iter().map(|f| folder.join(f)).collect()
        } else {
            fs::read_dir(folder)?
                .map(|e| e.map(|e| e.path()))
                .collect::<std::io::Result<Vec<_>>>()?
                .into_iter()
                .filter(|p| p.extension().is_some_and(|e| e == "sql"))
                .collect()
        };
        ensure!(files.iter().all(|f| valid_dump(f)), "The folder contains an empty or invalid dump.");
        files.sort();
        if files.is_empty() {
            return Err(service_err(format!("{} has no .sql files, so nothing was restored.", folder.display())));
        }
        let mut failed = vec![];
        for f in files {
            let stem = f.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            // The dump is the client's stdin: no `source` and no file name to quote (the client
            // takes quotes as part of the name, and a bare path stops at odd characters).
            let c = self.client(&["mysql", "mariadb"], vec![])?;
            let r = run_file_input(c, &f, Duration::from_secs(3600))?;
            if r.ok() {
                log(&format!("Restored {stem}"));
            } else {
                log(&format!("Restore of {stem} failed: {}", r.message()));
                failed.push(stem);
            }
        }
        if failed.is_empty() {
            Ok(())
        } else {
            Err(service_err(format!("Couldn't restore: {}. The Logs page has the details.", failed.join(", "))))
        }
    }

    /// Move a broken data folder aside and start fresh. Returns the newest backup, if any.
    pub fn recover(&self, log: Log) -> Result<Option<PathBuf>> {
        if self.svc().running(self.app) {
            return Err(service_err("Stop MySQL first."));
        }
        let v = self.version()?;
        let dd = mysql_data_dir(self.app, &v);
        if crate::laragon::owns(self.app, &dd) {
            return Err(service_err(format!(
                "{} belongs to Laragon; devstack won't move it. Turn off \"Use Laragon's databases\" (Settings > Laragon) to start a fresh devstack data folder instead.",
                dd.display()
            )));
        }
        if dd.exists() {
            let folder = dd.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "mysql".into());
            let dest = self.app.paths.backup.join(format!("broken-{folder}-{}", timestamp()));
            fs::create_dir_all(&self.app.paths.backup)?;
            fs::rename(&dd, &dest)?;
            log(&format!("Moved the old data folder to {}", dest.display()));
        }
        self.app.start("mysql", log)?;
        self.newest_for_current()
    }

    /// Older backups have no source information. They remain available by explicit path.
    pub fn newest_for_current(&self) -> Result<Option<PathBuf>> {
        let source = Source::mysql(self.app, &self.version()?);
        let root = self.app.paths.backup.join("mysql");
        Ok(managed_runs(&root, true).into_iter().filter(|(_, m)| m.source == source).map(|(p, _)| p).max())
    }
}

/// A file name for a database's dump: the server's names may hold any character, so
/// everything outside [A-Za-z0-9._-] becomes '_', with a number added on a clash.
pub fn dump_file_stem(db: &str, used: &mut Vec<String>) -> String {
    let mut base: String =
        db.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
    base = base.trim_start_matches('.').to_string();
    if base.is_empty() {
        base = "database".into();
    }
    let mut name = base.clone();
    let mut n = 2;
    while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
        name = format!("{base}-{n}");
        n += 1;
    }
    used.push(name.clone());
    name
}

const MANIFEST: &str = "devstack-backup.json";

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
struct Source {
    engine: String,
    series: String,
    data_dir: PathBuf,
}

impl Source {
    fn new(app: &App, engine: &str, series: String, dir: PathBuf) -> Self {
        // Keep local histories portable, but distinguish external Laragon data.
        let data_dir = dir.strip_prefix(&app.paths.root).unwrap_or(&dir).to_owned();
        Self { engine: engine.into(), series, data_dir }
    }

    fn key(&self) -> String {
        format!("{} {} {}", self.engine, self.series, self.data_dir.display())
    }

    fn postgres(app: &App, v: &Version) -> Self {
        Self::new(app, "postgresql", v.major().to_string(), crate::services::pg_data_dir(app, v))
    }

    fn mysql(app: &App, version: &Version) -> Self {
        let engine = if crate::services::mysql_is_mariadb(version) { "mariadb" } else { "mysql" };
        Self::new(app, engine, version.series(), mysql_data_dir(app, version))
    }
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    stamp: String,
    source: Source,
    version: String,
    complete: bool,
    files: Vec<String>,
    #[serde(default)]
    databases: Vec<String>,
    #[serde(default)]
    sha256: Vec<String>,
}

fn begin_run(root: &Path) -> Result<(String, PathBuf)> {
    fs::create_dir_all(root)?;
    let stamp = timestamp();
    let partial = root.join(format!("{stamp}.partial"));
    // Never merge a retry into an old directory or overwrite an existing run.
    ensure!(
        !root.join(&stamp).try_exists()? && !root.join(format!("{stamp}-incomplete")).try_exists()?,
        "A backup already exists for {stamp}. Try again in a moment."
    );
    fs::create_dir(&partial)?;
    Ok((stamp, partial))
}

fn finish_run(
    partial: &Path,
    stamp: &str,
    source: Source,
    version: &Version,
    mut files: Vec<String>,
    mut databases: Vec<String>,
    complete: bool,
) -> Result<PathBuf> {
    files.sort();
    databases.sort();
    let sha256 = hashes(partial, &files)?;
    let manifest =
        Manifest { stamp: stamp.into(), source, version: version.name.clone(), complete, files, databases, sha256 };
    let dest = partial.with_file_name(if complete { stamp.to_owned() } else { format!("{stamp}-incomplete") });
    fs::write(partial.join(MANIFEST), serde_json::to_vec_pretty(&manifest)?)?;
    fs::rename(partial, &dest)?;
    Ok(dest)
}

fn hashes(root: &Path, files: &[String]) -> Result<Vec<String>> {
    files.iter().map(|file| crate::packages::sha256_of(&root.join(file))).collect()
}

fn verify_files(path: &Path, manifest: &Manifest) -> Result<Vec<String>> {
    let actual = hashes(path, &manifest.files)?;
    ensure!(
        manifest.sha256.is_empty() || manifest.sha256 == actual,
        "Backup contents differ from the saved checksums. Restore cancelled."
    );
    Ok(actual)
}

fn valid_dump(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn valid_stamp(name: &str) -> bool {
    name.len() == 15 && chrono::NaiveDateTime::parse_from_str(name, "%Y%m%d-%H%M%S").is_ok()
}

/// Reject links, subfolders, unexpected files, missing dumps and invalid manifests.
/// Do not follow a path supplied by a manifest to decide what may be removed.
fn inspect_run(path: &Path, complete: bool) -> Option<Manifest> {
    let name = path.file_name()?.to_str()?;
    let stamp = if complete { name } else { name.strip_suffix("-incomplete")? };
    if !valid_stamp(stamp) || !fs::symlink_metadata(path).ok()?.is_dir() {
        return None;
    }
    let mut files = vec![];
    for entry in fs::read_dir(path).ok()? {
        let entry = entry.ok()?;
        if !entry.file_type().ok()?.is_file() {
            return None;
        }
        let name = entry.file_name().into_string().ok()?;
        if name != MANIFEST {
            if !name.ends_with(".sql") || !valid_dump(&entry.path()) {
                return None;
            }
            files.push(name);
        }
    }
    files.sort();
    let m: Manifest = serde_json::from_slice(&fs::read(path.join(MANIFEST)).ok()?).ok()?;
    m.matches(stamp, complete, &files).then_some(m)
}

impl Manifest {
    fn matches(&self, stamp: &str, complete: bool, files: &[String]) -> bool {
        self.stamp == stamp
            && self.complete == complete
            && self.files == files
            && (self.sha256.is_empty() || self.sha256.len() == files.len())
            && (!complete || !files.is_empty())
    }
}

fn managed_runs(folder: &Path, complete: bool) -> Vec<(PathBuf, Manifest)> {
    let Ok(rd) = fs::read_dir(folder) else { return vec![] };
    rd.flatten().filter_map(|e| inspect_run(&e.path(), complete).map(|m| (e.path(), m))).collect()
}

/// Also recognize old timestamped SQL-only folders for manual browsing. Never prune them.
pub fn newest_backup(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            if p.join(MANIFEST).try_exists().unwrap_or(true) {
                return inspect_run(p, true).is_some();
            }
            if !p.file_name().and_then(|n| n.to_str()).is_some_and(valid_stamp)
                || !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
            {
                return false;
            }
            let Ok(mut entries) = fs::read_dir(p) else { return false };
            let mut any = false;
            let valid = entries.all(|e| {
                e.is_ok_and(|e| {
                    any = true;
                    e.path().extension().is_some_and(|x| x == "sql") && valid_dump(&e.path())
                })
            });
            valid && any
        })
        .max()
}

pub fn postgres_backup(app: &App, log: Log) -> Result<PathBuf> {
    let svc = app.svc("postgresql");
    if !svc.running(app) {
        return Err(service_err("Start PostgreSQL first."));
    }
    let v = svc.version(app).ok_or_else(|| service_err("PostgreSQL is not installed."))?;
    let root = app.paths.backup.join("postgresql");
    let source = Source::postgres(app, &v);
    let (stamp, partial) = begin_run(&root)?;
    let c = command(
        v.path.join("bin").join(exe("pg_dumpall")),
        [
            "--no-tablespaces".to_string(),
            "--no-password".into(),
            "-h".into(),
            "127.0.0.1".into(),
            "-p".into(),
            svc.ports(app)[0].to_string(),
            "-U".into(),
            "postgres".into(),
            "-f".into(),
            partial.join("all.sql").display().to_string(),
        ],
    );
    let result = run(c, Duration::from_secs(3600))?;
    ensure!(result.ok(), "PostgreSQL backup failed: {}", result.message());
    ensure!(valid_dump(&partial.join("all.sql")), "PostgreSQL produced no dump.");
    let out = finish_run(&partial, &stamp, source.clone(), &v, vec!["all.sql".into()], vec![], true)?;
    log(&format!("PostgreSQL backed up to {}", out.display()));
    prune_runs(&root, app.settings.u64("backup.keep", 5) as usize, true, Some(&source));
    Ok(out)
}

/// Retain each data source independently. Only delete the files we recorded.
fn prune_runs(folder: &Path, keep: usize, complete: bool, source: Option<&Source>) {
    let keep = if complete { keep.max(1) } else { keep };
    let mut runs = managed_runs(folder, complete);
    runs.sort_by(|a, b| b.0.cmp(&a.0));
    let mut counts = std::collections::HashMap::new();
    for (path, manifest) in runs {
        if source.is_some_and(|s| s != &manifest.source) {
            continue;
        }
        let count = counts.entry(manifest.source).or_insert(0);
        *count += 1;
        if *count <= keep {
            continue;
        }
        if manifest.files.iter().all(|f| fs::remove_file(path.join(f)).is_ok()) {
            let _ = fs::remove_file(path.join(MANIFEST));
            let _ = fs::remove_dir(path);
        }
    }
}

pub fn prune(folder: &Path, keep: usize) {
    prune_runs(folder, keep.max(1), true, None);
}

pub fn prune_incomplete(folder: &Path, keep: usize) {
    prune_runs(folder, keep, false, None);
}

/// The database page shows the successful dump for this specific data folder.
pub fn last_mysql_backup(app: &App) -> Option<u64> {
    let source = Source::mysql(app, &app.active("mysql")?);
    app.state.value("backups")[source.key()]["success"].as_u64()
}

fn due(clock: &Value, now: u64, interval: u64) -> bool {
    let elapsed = |name: &str, wait| clock[name].as_u64().is_none_or(|last| now.saturating_sub(last) >= wait);
    elapsed("success", interval) && elapsed("failure", 3600)
}

fn record_attempt(state: &mut Value, key: &str, now: u64, result: &Result<Option<PathBuf>>) -> Result<()> {
    ensure!(state["backups"].is_null() || state["backups"].is_object(), "Invalid backup history");
    let clock = &mut state["backups"][key];
    ensure!(clock.is_null() || clock.is_object(), "Invalid backup history for {key}");
    clock["attempt"] = json!(now);
    clock["outcome"] = json!(match result {
        Ok(Some(_)) => "saved",
        Ok(None) => "empty",
        Err(_) => "failed",
    });
    match result {
        Ok(Some(_)) => {
            clock["success"] = json!(now);
            clock["failure"] = Value::Null;
            state["last_backup"] = json!(now);
        }
        Ok(None) => clock["failure"] = Value::Null,
        Err(_) => {
            clock["failure"] = json!(now);
            state["last_backup_failed"] = json!(now);
        }
    }
    Ok(())
}

/// Independent schedules prevent a successful or empty run on one server
/// from delaying a backup of a different data folder.
pub fn auto_backup(app: &App, log: Log, force: bool) -> Result<()> {
    if !force && !app.settings.bool("backup.enabled") {
        return Ok(());
    }
    // Keep the engine and data-folder selection stable while recording the run.
    let _switch = crate::util::write_lock(&app.paths.tmp.join("version-switch"))?;
    let _backup = crate::util::write_lock(&app.paths.tmp.join("backup"))?;
    app.settings.load()?;
    let interval = app.settings.u64("backup.interval_hours", 8).saturating_mul(3600);
    let mut running = false;
    let mut errors = Vec::new();
    for id in ["mysql", "postgresql"] {
        if !app.svc(id).running(app) {
            continue;
        }
        running = true;
        let Some(v) = app.active(id) else {
            errors.push(format!("{id} has no active version"));
            continue;
        };
        let source = if id == "mysql" { Source::mysql(app, &v) } else { Source::postgres(app, &v) };
        let key = source.key();
        if !force && !due(&app.state.value("backups")[&key], now_secs(), interval) {
            continue;
        }
        let result =
            if id == "mysql" { MySqlTools::new(app).backup_all(log) } else { postgres_backup(app, log).map(Some) };
        if let Err(error) = app.state.update(|state| record_attempt(state, &key, now_secs(), &result)) {
            errors.push(format!("{id}: couldn't record the backup attempt: {error:#}"));
        }
        if let Err(error) = result {
            errors.push(format!("{id}: {error:#}"));
        }
    }
    if !running && force {
        log("No database is running, nothing to back up.");
    }
    if !errors.is_empty() {
        return Err(service_err(errors.join("\n")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ownership_requires_a_real_timestamp_and_matching_inventory() {
        let stamp = "20261202-090000";
        assert!(valid_stamp(stamp));
        for name in [
            "001-personal-archive",
            "manual-notes",
            "20261302-090000",
            "20261202-090000.partial",
            "20261202-090000-incomplete",
        ] {
            assert!(!valid_stamp(name), "{name}");
        }
        let mut m = Manifest {
            stamp: stamp.into(),
            complete: true,
            version: "mysql-8.4.4".into(),
            source: Source { engine: "mysql".into(), series: "8.4".into(), data_dir: "data/mysql-8.4".into() },
            files: vec!["shop.sql".into()],
            databases: vec![],
            sha256: vec![],
        };
        assert!(m.matches(stamp, true, &["shop.sql".into()]));
        assert!(!m.matches(stamp, false, &m.files));
        assert!(!m.matches("20261203-090000", true, &m.files));
        assert!(!m.matches(stamp, true, &["shop.sql".into(), "other.sql".into()]));
        m.files.clear();
        assert!(!m.matches(stamp, true, &[]));
    }

    #[test]
    fn empty_backup_does_not_advance_success_or_delay_another_engine() {
        let mut state = json!({});
        record_attempt(&mut state, "mysql", 10, &Ok(None)).unwrap();
        assert!(state["last_backup"].is_null());
        assert_eq!(state["backups"]["mysql"]["outcome"], "empty");
        assert!(due(&state["backups"]["mysql"], 20, 3600));
        record_attempt(&mut state, "mysql", 30, &Ok(Some("dump".into()))).unwrap();
        record_attempt(&mut state, "mysql", 40, &Ok(None)).unwrap();
        assert_eq!(state["last_backup"], 30);
        assert_eq!(state["backups"]["mysql"]["success"], 30);
        assert_eq!(state["backups"]["mysql"]["attempt"], 40);
        assert!(!due(&state["backups"]["mysql"], 50, 3600));
        assert!(due(&state["backups"]["postgresql"], 50, 3600));
        record_attempt(&mut state, "postgresql", 50, &Err(service_err("simulated failure"))).unwrap();
        assert!(!due(&state["backups"]["postgresql"], 51, 3600));
        assert!(due(&state["backups"]["postgresql"], 3650, 3600));
    }
}

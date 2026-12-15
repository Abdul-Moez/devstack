//! MySQL/MariaDB and PostgreSQL helpers: create databases, root password, backups, recovery.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;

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
        Ok(self.sql("SHOW DATABASES")?.lines().map(|l| l.trim_end_matches('\r')).filter(|l| !l.is_empty()).map(str::to_string).collect())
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
        let no_backslash = self.sql("SELECT @@SESSION.sql_mode").is_ok_and(|m| m.to_uppercase().contains("NO_BACKSLASH_ESCAPES"));
        let esc = if no_backslash { new.replace('\'', "''") } else { new.replace('\\', "\\\\").replace('\'', "''") };
        if let Err(e) = self.sql(&format!("ALTER USER 'root'@'localhost' IDENTIFIED BY '{esc}'; FLUSH PRIVILEGES;")) {
            // MySQL 5.6 has no ALTER USER ... IDENTIFIED BY.
            if self.sql(&format!("SET PASSWORD FOR 'root'@'localhost' = PASSWORD('{esc}'); FLUSH PRIVILEGES;")).is_err() {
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
    pub fn backup_all(&self, log: Log) -> Result<PathBuf> {
        self.require_running()?;
        let dbs: Vec<String> = self.databases()?.into_iter().filter(|d| !SYSTEM_DBS.contains(&d.to_lowercase().as_str())).collect();
        let root = self.app.paths.backup.join("mysql");
        if dbs.is_empty() {
            // Nothing to dump (a fresh data folder, right after Recover): no run is made, so
            // empty runs can never push real backups out, and Recover never offers one.
            log("No databases to back up yet.");
            return Ok(root);
        }
        let stamp = timestamp();
        // Unfinished runs from a crash or a kill, older than a day, are of no use.
        if let Ok(rd) = fs::read_dir(&root) {
            for old in rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.to_string_lossy().ends_with(".partial")) {
                let stale = fs::metadata(&old).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 86_400);
                if stale {
                    let _ = fs::remove_dir_all(old);
                }
            }
        }
        let partial = root.join(format!("{stamp}.partial"));
        fs::create_dir_all(&partial)?;
        let mut used: Vec<String> = vec![];
        let mut failed: Vec<String> = vec![];
        for db in &dbs {
            if db.starts_with('-') {
                log(&format!("Skipped database {db:?}: a name starting with '-' can't be passed to mysqldump safely."));
                failed.push(db.clone()); // the run is incomplete without it
                continue;
            }
            let file = partial.join(format!("{}.sql", dump_file_stem(db, &mut used)));
            let c = self.client(&["mysqldump", "mariadb-dump"], vec![
                "--single-transaction".into(), "--routines".into(), "--triggers".into(), "--events".into(),
                format!("--result-file={}", file.display()), "--databases".into(), db.clone(),
            ])?;
            let ok = match run(c, Duration::from_secs(3600)) {
                Ok(r) if r.ok() => true,
                Ok(r) => {
                    log(&format!("Backup of {db} failed: {}", r.message()));
                    false
                }
                Err(e) => {
                    log(&format!("Backup of {db} failed: {e:#}"));
                    false
                }
            };
            if !ok {
                let _ = fs::remove_file(&file);
                failed.push(db.clone());
            }
        }
        if failed.is_empty() {
            let done = root.join(&stamp);
            fs::rename(&partial, &done)?;
            log(&format!("Backed up {} database(s) to {}", dbs.len(), done.display()));
            prune(&root, self.app.settings.u64("backup.keep", 5) as usize);
            return Ok(done);
        }
        let incomplete = root.join(format!("{stamp}-incomplete"));
        let _ = fs::rename(&partial, &incomplete);
        prune_incomplete(&root, 2);
        Err(service_err(format!(
            "The backup is incomplete: {} failed. The databases that worked are in {}. Older backups were kept.",
            failed.join(", "),
            incomplete.display()
        )))
    }

    /// Load every .sql file in a backup folder. Tries them all, then fails if any failed.
    pub fn restore(&self, folder: &Path, log: Log) -> Result<()> {
        self.require_running()?;
        let mut files: Vec<PathBuf> = fs::read_dir(folder)?.flatten().map(|e| e.path()).filter(|p| p.extension().map(|e| e == "sql").unwrap_or(false)).collect();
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
        Ok(newest_backup(&self.app.paths.backup.join("mysql")))
    }
}

/// A file name for a database's dump: the server's names may hold any character, so
/// everything outside [A-Za-z0-9._-] becomes '_', with a number added on a clash.
pub fn dump_file_stem(db: &str, used: &mut Vec<String>) -> String {
    let mut base: String = db.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' }).collect();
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

/// A finished backup run: a folder named by its timestamp only (not `.partial`, not
/// `-incomplete`).
fn complete_run(p: &Path) -> bool {
    p.is_dir() && p.file_name().is_some_and(|n| {
        let n = n.to_string_lossy();
        !n.ends_with(".partial") && !n.ends_with("-incomplete")
    })
}

pub fn newest_backup(folder: &Path) -> Option<PathBuf> {
    let mut runs: Vec<PathBuf> = fs::read_dir(folder).ok()?.flatten().map(|e| e.path()).filter(|p| complete_run(p)).collect();
    runs.sort();
    runs.pop()
}

pub fn postgres_backup(app: &App, log: Log) -> Result<PathBuf> {
    let svc = app.svc("postgresql");
    if !svc.running(app) {
        return Err(service_err("Start PostgreSQL first."));
    }
    let v = svc.version(app).ok_or_else(|| service_err("PostgreSQL is not installed."))?;
    let out = app.paths.backup.join("postgresql").join(timestamp());
    fs::create_dir_all(&out)?;
    let c = command(v.path.join("bin").join(exe("pg_dumpall")), [
        "-h".to_string(), "127.0.0.1".into(), "-p".into(), svc.ports(app)[0].to_string(), "-U".into(), "postgres".into(),
        "-f".into(), out.join("all.sql").display().to_string(),
    ]);
    let r = run(c, Duration::from_secs(3600));
    match r {
        Ok(r) if r.ok() => {}
        Ok(r) => {
            let _ = fs::remove_dir_all(&out);
            return Err(service_err(r.message()));
        }
        Err(e) => {
            let _ = fs::remove_dir_all(&out);
            return Err(e);
        }
    }
    log(&format!("PostgreSQL backed up to {}", out.display()));
    prune(&app.paths.backup.join("postgresql"), app.settings.u64("backup.keep", 5) as usize);
    Ok(out)
}

/// Keep the newest `keep` finished runs. Unfinished (`.partial`) and incomplete runs don't
/// count and are never removed here.
pub fn prune(folder: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(folder) else { return };
    let mut runs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| complete_run(p)).collect();
    runs.sort();
    runs.reverse();
    for old in runs.into_iter().skip(keep.max(1)) {
        let _ = fs::remove_dir_all(old);
    }
}

/// Keep only the newest `keep` incomplete runs.
pub fn prune_incomplete(folder: &Path, keep: usize) {
    let Ok(rd) = fs::read_dir(folder) else { return };
    let mut runs: Vec<PathBuf> =
        rd.flatten().map(|e| e.path()).filter(|p| p.is_dir() && p.to_string_lossy().ends_with("-incomplete")).collect();
    runs.sort();
    runs.reverse();
    for old in runs.into_iter().skip(keep) {
        let _ = fs::remove_dir_all(old);
    }
}

/// Back up running databases if the interval has passed (or `force`). After a failed
/// scheduled run, the next try comes an hour later, not on the next 10-minute tick.
pub fn auto_backup(app: &App, log: Log, force: bool) -> Result<()> {
    if !force && !app.settings.bool("backup.enabled") {
        return Ok(());
    }
    let hours = app.settings.u64("backup.interval_hours", 8);
    let last = app.state.value("last_backup").as_u64().unwrap_or(0);
    let failed_at = app.state.value("last_backup_failed").as_u64().unwrap_or(0);
    let now = now_secs();
    if !force && (now.saturating_sub(last) < hours * 3600 || now.saturating_sub(failed_at) < 3600) {
        return Ok(());
    }
    let (mut did, mut worked) = (false, false);
    let mut result = Ok(());
    if app.svc("mysql").running(app) {
        did = true;
        match MySqlTools::new(app).backup_all(log) {
            Ok(_) => worked = true,
            Err(e) => result = Err(e),
        }
    }
    if app.svc("postgresql").running(app) {
        did = true;
        match postgres_backup(app, log) {
            Ok(_) => worked = true,
            Err(e) => result = result.and(Err(e)),
        }
    }
    // One database's backup working counts as this interval's backup (the other is tried
    // again next time): otherwise a failing PostgreSQL would have MySQL dumped, and its
    // history pruned, every hour.
    if worked {
        app.state.put("last_backup", json!(now))?;
    } else if result.is_err() {
        app.state.put("last_backup_failed", json!(now))?;
    } else if !did && force {
        log("No database is running, nothing to back up.");
    }
    result
}

use super::*;

// =========================================================================== MySQL / MariaDB
pub struct MySql;

pub fn mysql_is_mariadb(v: &Version) -> bool {
    v.path.join("bin").join(exe("mariadb-install-db")).exists() || v.path.join("bin").join(exe("mariadbd")).exists()
}

pub const VC2010_URL: &str =
    "https://download.microsoft.com/download/1/6/5/165255E7-1014-4D0A-B094-B6A430A6BFFC/vcredist_x64.exe";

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
    crate::laragon::data_dir(app, prefix, &v.series())
        .unwrap_or_else(|| app.paths.data.join(format!("{prefix}-{}", v.series())))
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
    fn id(&self) -> &'static str {
        "mysql"
    }
    fn name(&self) -> &'static str {
        "MySQL"
    }
    fn tool(&self) -> &'static str {
        "mysql"
    }
    fn order(&self) -> u32 {
        10
    }
    fn database(&self) -> bool {
        true
    }
    fn start_timeout(&self) -> u64 {
        90
    }
    fn stop_timeout(&self) -> u64 {
        60
    }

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
            command(
                &v.exe,
                [
                    format!("--defaults-file={}", Self::ini(app).display()),
                    "--initialize-insecure".into(),
                    "--console".into(),
                ],
            )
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

use super::*;

// =========================================================================== PostgreSQL
pub struct Postgres;

pub fn pg_data_dir(app: &App, v: &Version) -> PathBuf {
    crate::laragon::data_dir(app, "postgresql", &v.major())
        .unwrap_or_else(|| app.paths.data.join(format!("postgresql-{}", v.major())))
}

impl Postgres {
    fn bin(v: &Version, name: &str) -> PathBuf {
        v.path.join("bin").join(exe(name))
    }
    fn ctl_log(app: &App) -> PathBuf {
        app.paths.logs.join("postgresql-ctl.log")
    }
}

impl Service for Postgres {
    fn id(&self) -> &'static str {
        "postgresql"
    }
    fn name(&self) -> &'static str {
        "PostgreSQL"
    }
    fn tool(&self) -> &'static str {
        "postgresql"
    }
    fn order(&self) -> u32 {
        10
    }
    fn database(&self) -> bool {
        true
    }
    fn start_timeout(&self) -> u64 {
        60
    }
    fn stop_timeout(&self) -> u64 {
        60
    }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("postgresql")]
    }
    fn commands(&self, _app: &App, _v: &Version) -> Vec<Vec<String>> {
        vec![] // started through pg_ctl, see start()
    }
    fn prepare(&self, app: &App, v: &Version, log: Log) -> Result<()> {
        let dd = pg_data_dir(app, v);
        if dd.exists() {
            return Ok(());
        }
        log(&format!("Initializing PostgreSQL {} data folder (first run)…", v.major()));
        let mut c = command(
            Self::bin(v, "initdb"),
            [
                "-D".to_string(),
                dd.display().to_string(),
                "-U".into(),
                "postgres".into(),
                "-A".into(),
                "trust".into(),
                "-E".into(),
                "UTF8".into(),
                "--no-locale".into(),
            ],
        );
        c.current_dir(&v.path);
        let out = run(c, secs(600))?;
        if !out.ok() {
            let _ = fs::remove_dir_all(&dd);
            return Err(service_err(format!("initdb failed:\n{}", out.message())));
        }
        let mut conf = fs::OpenOptions::new().append(true).open(dd.join("postgresql.conf"))?;
        use std::io::Write;
        writeln!(
            conf,
            "\n# devstack: your settings go in usr/postgresql.conf\ninclude_if_exists = '../../usr/postgresql.conf'"
        )?;
        Ok(())
    }
    fn start(&self, app: &App, log: Log) -> Result<()> {
        let _guard = crate::util::write_lock(&app.paths.tmp.join("postgres-data"))?;
        // pg_ctl handles running from an admin account; postgres.exe alone refuses to.
        if self.running(app) {
            log("PostgreSQL is already running");
            return Ok(());
        }
        let v =
            self.version(app).ok_or_else(|| service_err("PostgreSQL is not installed. Add it on the Install page."))?;
        let port = self.ports(app)[0];
        if let Some(owner) = port_owner(port, &listening()) {
            return Err(DsError::PortInUse { sid: self.id().into(), name: self.name().into(), port, owner }.into());
        }
        self.prepare(app, &v, log)?;
        let dd = pg_data_dir(app, &v);
        let mut c = command(
            Self::bin(&v, "pg_ctl"),
            [
                "start".to_string(),
                "-w".into(),
                "-t".into(),
                "60".into(),
                "-D".into(),
                dd.display().to_string(),
                "-l".into(),
                self.log_path(app, 0, 1).display().to_string(),
                "-o".into(),
                format!("-p {port} -c listen_addresses=127.0.0.1"),
            ],
        );
        c.current_dir(&v.path);
        if run_logged(c, &Self::ctl_log(app), secs(90))? != 0 {
            return Err(service_err(format!(
                "PostgreSQL failed to start:\n{}\n{}",
                tail(&Self::ctl_log(app), 10),
                tail(&self.log_path(app, 0, 1), 10)
            )));
        }
        let pid: u32 = fs::read_to_string(dd.join("postmaster.pid"))?
            .lines()
            .next()
            .and_then(|l| l.trim().parse().ok())
            .filter(|p| *p != 0)
            .ok_or_else(|| {
                service_err("PostgreSQL started, but its postmaster.pid couldn't be read; stop it with pg_ctl.")
            })?;
        let mut rec = record(pid);
        rec.port = Some(port);
        if let Err(e) = app.state.set_procs(self.id(), &[rec]) {
            if !matches!(self.clean_stop(app, &v), Ok(true)) {
                return Err(service_err(format!("Recording PostgreSQL failed: {e:#}. Stop it with pg_ctl.")));
            }
            return Err(e);
        }
        log(&format!("PostgreSQL {} started on port {port}", v.number()));
        Ok(())
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        let mut c = command(
            Self::bin(v, "pg_ctl"),
            [
                "stop".to_string(),
                "-D".into(),
                pg_data_dir(app, v).display().to_string(),
                "-m".into(),
                "fast".into(),
                "-w".into(),
            ],
        );
        c.current_dir(&v.path);
        Ok(run_logged(c, &Self::ctl_log(app), secs(90))? == 0)
    }
}

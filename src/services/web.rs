use super::*;

// =========================================================================== Apache
pub struct Apache;

impl Apache {
    fn conf(app: &App) -> PathBuf {
        app.paths.etc.join("apache").join("httpd.conf")
    }
    fn args(app: &App, v: &Version) -> Vec<String> {
        vec!["-d".into(), fwd(&v.path), "-f".into(), fwd(Self::conf(app))]
    }
}

impl Service for Apache {
    fn id(&self) -> &'static str {
        "apache"
    }
    fn name(&self) -> &'static str {
        "Apache"
    }
    fn tool(&self) -> &'static str {
        "apache"
    }
    fn order(&self) -> u32 {
        90
    }

    fn enabled(&self, app: &App) -> bool {
        app.settings.str("web_server") == "apache"
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set("web_server", json!(if on { "apache" } else { "" }))
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        web_ports(app)
    }
    fn env(&self, app: &App, _v: &Version) -> Option<HashMap<String, String>> {
        // PHP's folder on PATH so the embedded PHP module's extension DLLs load.
        let php = app.active("php")?;
        let path = format!("{}{}{}", php.path.display(), path_sep(), std::env::var("PATH").unwrap_or_default());
        Some(HashMap::from([("PATH".to_string(), path)]))
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.tmp.join("apache"))?;
        Ok(())
    }
    fn check_config(&self, app: &App, v: &Version) -> Result<()> {
        let mut c = command(&v.exe, Self::args(app, v));
        c.arg("-t").current_dir(&v.path);
        if let Some(env) = full_env(self, app, v) {
            c.env_clear().envs(env);
        }
        check(run(c, secs(30)), "Apache")
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let mut a = vec![fwd(&v.exe)];
        a.extend(Self::args(app, v));
        a.push("-DFOREGROUND".into());
        vec![a]
    }
}

fn web_ports(app: &App) -> Vec<u16> {
    let mut p = vec![app.settings.port("http")];
    if app.settings.bool("ssl") {
        p.push(app.settings.port("https"));
    }
    // Plus each site's own network port ("port" in usr/sites.json).
    p.extend(app.sites().into_iter().filter_map(|s| s.port));
    p
}

// =========================================================================== Nginx
pub struct Nginx;

impl Nginx {
    fn args(app: &App) -> Vec<String> {
        vec![
            "-p".into(),
            format!("{}/", fwd(&app.paths.root)),
            "-c".into(),
            fwd(app.paths.etc.join("nginx").join("nginx.conf")),
        ]
    }
    fn ctl(app: &App, v: &Version, extra: &[&str]) -> Result<crate::util::CmdOut> {
        let mut c = command(&v.exe, Self::args(app));
        c.args(extra).current_dir(&v.path);
        run(c, secs(30))
    }
}

impl Service for Nginx {
    fn id(&self) -> &'static str {
        "nginx"
    }
    fn name(&self) -> &'static str {
        "Nginx"
    }
    fn tool(&self) -> &'static str {
        "nginx"
    }
    fn order(&self) -> u32 {
        90
    }

    fn enabled(&self, app: &App) -> bool {
        app.settings.str("web_server") == "nginx"
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set("web_server", json!(if on { "nginx" } else { "" }))
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        web_ports(app)
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        for d in ["client_body", "proxy", "fastcgi", "uwsgi", "scgi"] {
            fs::create_dir_all(app.paths.tmp.join("nginx").join(d))?;
        }
        Ok(())
    }
    fn check_config(&self, app: &App, v: &Version) -> Result<()> {
        check(Self::ctl(app, v, &["-t"]), "Nginx")
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let mut a = vec![fwd(&v.exe)];
        a.extend(Self::args(app));
        if !IS_WIN {
            a.extend(["-g".to_string(), "daemon off;".to_string()]); // Windows nginx never daemonizes
        }
        vec![a]
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        Ok(Self::ctl(app, v, &["-s", "quit"])?.ok())
    }
    fn reload(&self, app: &App, log: Log) -> Result<()> {
        let Some(v) = self.version(app) else { return self.restart(app, log) };
        if !self.running(app) {
            return self.restart(app, log);
        }
        self.check_config(app, &v)?;
        if !Self::ctl(app, &v, &["-s", "reload"])?.ok() {
            return self.restart(app, log);
        }
        thread::sleep(Duration::from_millis(600)); // workers swap asynchronously after the signal
        log("Nginx reloaded");
        Ok(())
    }
}

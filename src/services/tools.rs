use super::*;

// =========================================================================== MongoDB
/// Not marked as a database: mongod has no CLI shutdown on Windows. A hard stop is safe
/// because WiredTiger journals every write and recovers on the next start.
pub struct Mongo;

impl Service for Mongo {
    fn id(&self) -> &'static str {
        "mongodb"
    }
    fn name(&self) -> &'static str {
        "MongoDB"
    }
    fn tool(&self) -> &'static str {
        "mongodb"
    }
    fn order(&self) -> u32 {
        15
    }
    fn start_timeout(&self) -> u64 {
        60
    }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("mongodb")]
    }
    fn prepare(&self, app: &App, v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.data.join(format!("mongodb-{}", v.major())))?;
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        vec![vec![
            fwd(&v.exe),
            "--dbpath".into(),
            fwd(app.paths.data.join(format!("mongodb-{}", v.major()))),
            "--port".into(),
            self.ports(app)[0].to_string(),
            "--bind_ip".into(),
            "127.0.0.1".into(),
        ]]
    }
}

// =========================================================================== Redis
pub struct Redis;

impl Service for Redis {
    fn id(&self) -> &'static str {
        "redis"
    }
    fn name(&self) -> &'static str {
        "Redis"
    }
    fn tool(&self) -> &'static str {
        "redis"
    }
    fn order(&self) -> u32 {
        20
    }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("redis")]
    }
    fn cwd(&self, app: &App, _v: &Version) -> PathBuf {
        app.paths.data.join("redis")
    }
    fn commands(&self, _app: &App, v: &Version) -> Vec<Vec<String>> {
        // redis.conf is generated into data/redis/ and loaded by relative path, because some
        // Windows builds of Redis don't understand C:/ paths.
        vec![vec![fwd(&v.exe), "redis.conf".into()]]
    }
    fn annotate(&self, app: &App, recs: &mut [ProcRec]) {
        record_port(recs, self.ports(app)[0]);
    }
    fn clean_stop(&self, app: &App, v: &Version) -> Result<bool> {
        let cli = v.path.join(exe("redis-cli"));
        if !cli.exists() {
            return Ok(false);
        }
        let port = started_port(self, app).unwrap_or_else(|| self.ports(app)[0]);
        let _ = run(
            command(cli, ["-h".to_string(), "127.0.0.1".into(), "-p".into(), port.to_string(), "shutdown".into()]),
            secs(15),
        );
        Ok(true)
    }
}

// =========================================================================== Memcached
pub struct Memcached;

impl Service for Memcached {
    fn id(&self) -> &'static str {
        "memcached"
    }
    fn name(&self) -> &'static str {
        "Memcached"
    }
    fn tool(&self) -> &'static str {
        "memcached"
    }
    fn order(&self) -> u32 {
        20
    }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("memcached")]
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        vec![vec![
            fwd(&v.exe),
            "-l".into(),
            "127.0.0.1".into(),
            "-p".into(),
            self.ports(app)[0].to_string(),
            "-m".into(),
            app.settings.u64("memcached.memory_mb", 64).to_string(),
        ]]
    }
}

// =========================================================================== Mailpit
pub struct Mailpit;

impl Service for Mailpit {
    fn id(&self) -> &'static str {
        "mailpit"
    }
    fn name(&self) -> &'static str {
        "Mailpit"
    }
    fn tool(&self) -> &'static str {
        "mailpit"
    }
    fn order(&self) -> u32 {
        30
    }

    fn ports(&self, app: &App) -> Vec<u16> {
        vec![app.settings.port("mailpit_smtp"), app.settings.port("mailpit_ui")]
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        fs::create_dir_all(app.paths.data.join("mailpit"))?;
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        let p = self.ports(app);
        vec![vec![
            fwd(&v.exe),
            "--smtp".into(),
            format!("127.0.0.1:{}", p[0]),
            "--listen".into(),
            format!("127.0.0.1:{}", p[1]),
            "--database".into(),
            fwd(app.paths.data.join("mailpit").join("mailpit.db")),
        ]]
    }
}

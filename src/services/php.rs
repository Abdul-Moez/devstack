use super::*;

// =========================================================================== PHP pool
/// A pool of php-cgi processes on consecutive ports. Nginx always uses it; Apache only when
/// the PHP build has no Apache module (non-thread-safe builds). Enabled automatically.
pub struct Php;

pub fn php_children(app: &App) -> u16 {
    u16::try_from(app.settings.u64("php.children", 10).clamp(4, 64)).unwrap_or(10)
}

/// The main pool's ports. While it runs they come from its process records (so a changed
/// `php.children` can't make the configs point at ports with no process behind them);
/// otherwise from the planned base and the current size.
pub fn php_pool_ports(app: &App) -> Vec<u16> {
    let recorded: Vec<u16> = Php.records(app).iter().filter(|r| alive(r)).filter_map(|r| r.port).collect();
    if !recorded.is_empty() {
        let mut p = recorded;
        p.sort_unstable();
        return p;
    }
    let base = app
        .state
        .value("php_port_base")
        .as_u64()
        .and_then(|b| u16::try_from(b).ok())
        .filter(|b| *b != 0)
        .unwrap_or_else(|| app.settings.port("php"));
    (0..php_children(app)).filter_map(|i| base.checked_add(i)).collect()
}

// ------------------------------------------------------------------ extra PHP pools
// A site can pin its own PHP ("php" in usr/sites.json). Every pinned version that differs from
// the main PHP runs as its own pool of php-cgi processes on a block of ports after the main
// pool. Records live under procs key "php:<version>", port blocks under state "php_pools".

/// Processes per extra pool (`php.site_children`, 1-32, default 4).
pub fn php_site_children(app: &App) -> u16 {
    u16::try_from(app.settings.u64("php.site_children", 4).clamp(1, 32)).unwrap_or(4)
}

/// "php-7.4.33-ts" -> "php_7_4_33_ts": the pool's name in Apache and Nginx configs.
pub fn pool_slug(version: &str) -> String {
    let s: String =
        version.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' }).collect();
    format!("php_{}", s.trim_start_matches("php_"))
}

fn pool_key(version: &str) -> String {
    format!("php:{version}")
}

/// One extra PHP version in use: its version, the sites on it, and its ports.
#[derive(Clone, Debug)]
pub struct ExtraPool {
    pub version: Version,
    pub slug: String,
    pub sites: Vec<String>,
    pub ports: Vec<u16>,
}

/// Sites pinned to a PHP version that isn't installed (they run on the main PHP).
pub fn missing_pins(app: &App, sites: &[crate::sites::Site]) -> Vec<(String, String)> {
    let installed: Vec<String> = app.versions("php").into_iter().map(|v| v.name).collect();
    sites.iter().filter_map(|s| s.php.clone().filter(|p| !installed.contains(p)).map(|p| (s.host.clone(), p))).collect()
}

/// The extra pools the sites need right now: one per distinct pinned, installed version that
/// isn't the main PHP. Empty when no web server is chosen.
pub fn extra_pools(app: &App, sites: &[crate::sites::Site]) -> Vec<ExtraPool> {
    if app.web().is_none() {
        return vec![];
    }
    let main = app.active("php").map(|v| v.name);
    let all = app.versions("php");
    let mut out: Vec<ExtraPool> = vec![];
    for s in sites {
        let Some(pin) = s.php.as_deref() else { continue };
        if Some(pin) == main.as_deref() {
            continue;
        }
        let Some(v) = all.iter().find(|v| v.name == pin) else { continue };
        match out.iter_mut().find(|p| p.version.name == pin) {
            Some(p) => p.sites.push(s.host.clone()),
            None => out.push(ExtraPool {
                version: v.clone(),
                slug: pool_slug(pin),
                sites: vec![s.host.clone()],
                ports: vec![],
            }),
        }
    }
    out.sort_by_key(|p| std::cmp::Reverse(p.version.key()));
    // Two folder names can give the same config name ("php-8.3.1-nts", "php-8.3.1.nts").
    let mut seen: Vec<String> = vec![];
    for p in &mut out {
        let mut n = 2;
        while seen.contains(&p.slug) {
            p.slug = format!("{}_{n}", pool_slug(&p.version.name));
            n += 1;
        }
        seen.push(p.slug.clone());
        p.ports = extra_pool_ports(app, &p.version.name);
    }
    out
}

fn pool_blocks(app: &App) -> serde_json::Map<String, serde_json::Value> {
    match app.state.value("php_pools") {
        serde_json::Value::Object(o) => o,
        _ => serde_json::Map::new(),
    }
}

/// A pool's ports: from its records while it runs, else its planned block.
pub fn extra_pool_ports(app: &App, version: &str) -> Vec<u16> {
    let recorded: Vec<u16> =
        app.state.procs(&pool_key(version)).iter().filter(|r| alive(r)).filter_map(|r| r.port).collect();
    if !recorded.is_empty() {
        let mut p = recorded;
        p.sort_unstable();
        return p;
    }
    let Some(base) =
        pool_blocks(app).get(version).and_then(serde_json::Value::as_u64).and_then(|b| u16::try_from(b).ok())
    else {
        return vec![];
    };
    (0..php_site_children(app)).filter_map(|i| base.checked_add(i)).collect()
}

pub fn extra_pool_running(app: &App, version: &str) -> bool {
    app.state.procs(&pool_key(version)).iter().any(alive)
}

/// Versions that have pool records (running or not).
pub fn recorded_pools(app: &App) -> Vec<String> {
    match app.state.value("procs") {
        serde_json::Value::Object(o) => o.keys().filter_map(|k| k.strip_prefix("php:").map(str::to_string)).collect(),
        _ => vec![],
    }
}

/// Give every needed pool a stable block of ports before configs are generated: running pools
/// keep theirs, new ones get the lowest free block after the main pool. Blocks of pools that
/// are no longer needed and not running are freed.
pub fn php_plan_pools(app: &App, needed: &[String]) -> Result<()> {
    let mut blocks = pool_blocks(app);
    let size = php_site_children(app);
    let main = php_pool_ports(app);
    let start = main
        .iter()
        .max()
        .map_or_else(|| app.settings.port("php").saturating_add(php_children(app)), |m| m.saturating_add(1));
    blocks.retain(|v, _| needed.contains(v) || extra_pool_running(app, v));
    let table = listening();
    for v in needed {
        if extra_pool_running(app, v) {
            let ports = extra_pool_ports(app, v);
            if let Some(b) = ports.first() {
                blocks.insert(v.clone(), json!(b));
            }
            continue;
        }
        let taken: Vec<(u16, u16)> = blocks
            .iter()
            .filter(|(k, _)| *k != v)
            .filter_map(|(k, b)| {
                let b = u16::try_from(b.as_u64()?).ok()?;
                let n = if extra_pool_running(app, k) {
                    u16::try_from(extra_pool_ports(app, k).len()).unwrap_or(size)
                } else {
                    size
                };
                Some((b, b.saturating_add(n)))
            })
            .collect();
        let clashes = |base: u16| {
            let end = base.saturating_add(size);
            taken.iter().any(|(b, e)| base < *e && *b < end)
                || (base..end).any(|p| table.contains_key(&p) || main.contains(&p))
        };
        // A pool that was stopped (a restart) goes back to its own block when that is still
        // free, so the running web server's config stays right.
        let kept = blocks
            .get(v)
            .and_then(serde_json::Value::as_u64)
            .and_then(|b| u16::try_from(b).ok())
            .filter(|b| *b >= start && !clashes(*b));
        let mut base = kept.unwrap_or(start);
        while clashes(base) {
            if base.saturating_add(size) == u16::MAX {
                return Err(service_err("No free ports left for another PHP pool."));
            }
            base = base.saturating_add(1);
        }
        blocks.insert(v.clone(), json!(base));
    }
    app.state.put("php_pools", serde_json::Value::Object(blocks))
}

/// Start one extra pool on its planned block.
pub fn start_extra_pool(app: &App, pool: &ExtraPool, log: Log) -> Result<()> {
    if extra_pool_running(app, &pool.version.name) {
        return Ok(());
    }
    if pool.ports.is_empty() {
        return Err(service_err(format!("PHP {}: no ports planned for its pool.", pool.version.number())));
    }
    let table = listening();
    for p in &pool.ports {
        if let Some(owner) = port_owner(*p, &table) {
            return Err(service_err(format!("PHP {}: port {p} is already in use by {owner}.", pool.version.number())));
        }
    }
    let v = &pool.version;
    let env = full_env(&Php, app, v);
    let n = pool.ports.len();
    let launch = |i: usize, port: u16| -> Result<ProcRec> {
        let mut r = spawn(&php_command(app, v, port), &v.path, env.as_ref(), &pool_log(app, &v.name, i, n))?;
        r.port = Some(port);
        Ok(r)
    };
    let kill_all = |recs: &[ProcRec]| {
        for r in recs {
            kill_tree(r.pid, Duration::from_secs(5));
        }
    };
    // The first process alone, until it answers: a PHP build that never ran here sets up
    // shared state (OPcache) on its first start, and processes started at the same instant
    // were seen to die silently while racing for it.
    let mut recs = vec![launch(0, pool.ports[0])?];
    let first = Instant::now();
    while first.elapsed() < Duration::from_secs(10) && alive(&recs[0]) && !port_open(pool.ports[0]) {
        thread::sleep(Duration::from_millis(100));
    }
    for (i, port) in pool.ports.iter().enumerate().skip(1) {
        match launch(i, *port) {
            Ok(r) => recs.push(r),
            Err(e) => {
                kill_all(&recs);
                return Err(e);
            }
        }
    }
    app.state.set_procs(&pool_key(&v.name), &recs).inspect_err(|_| kill_all(&recs))?;
    let start = Instant::now();
    let mut retried = vec![false; n];
    while start.elapsed() < Duration::from_secs(15) {
        if let Some(i) = recs.iter().position(|r| !alive(r)) {
            // One more try for a member that died while starting; a second death is real.
            if !retried[i] {
                retried[i] = true;
                match launch(i, pool.ports[i]) {
                    Ok(r) => {
                        recs[i] = r;
                        app.state.set_procs(&pool_key(&v.name), &recs).inspect_err(|_| kill_all(&recs))?;
                        continue;
                    }
                    Err(e) => {
                        kill_all(&recs);
                        app.state.set_procs(&pool_key(&v.name), &[])?;
                        return Err(e);
                    }
                }
            }
            kill_all(&recs);
            app.state.set_procs(&pool_key(&v.name), &[])?;
            return Err(service_err(format!(
                "PHP {} exited during startup. Last log lines:\n{}",
                v.number(),
                tail(&pool_log(app, &v.name, i, n), 20)
            )));
        }
        if pool.ports.iter().all(|p| port_open(*p)) {
            log(&format!(
                "PHP {}: started {n} php-cgi processes for {} on ports {}",
                v.number(),
                pool.sites.join(", "),
                port_range(&pool.ports)
            ));
            return Ok(());
        }
        thread::sleep(Duration::from_millis(200));
    }
    kill_all(&recs);
    app.state.set_procs(&pool_key(&v.name), &[])?;
    Err(service_err(format!("PHP {} did not become ready within 15s.", v.number())))
}

/// Stop one extra pool (php-cgi has no clean shutdown; it holds no data).
pub fn stop_extra_pool(app: &App, version: &str, log: Log) -> Result<()> {
    let key = pool_key(version);
    let recs: Vec<ProcRec> = app.state.procs(&key).into_iter().filter(alive).collect();
    for r in &recs {
        kill_tree(r.pid, Duration::from_secs(5));
    }
    app.state.set_procs(&key, &[])?;
    if !recs.is_empty() {
        log(&format!(
            "PHP {}: pool stopped",
            crate::util::parse_version(version).unwrap_or_else(|| version.to_string())
        ));
    }
    Ok(())
}

fn pool_log(app: &App, version: &str, i: usize, n: usize) -> PathBuf {
    let base = format!("php-{}", version.trim_start_matches("php-"));
    if n <= 1 {
        app.paths.logs.join(format!("{base}.log"))
    } else {
        app.paths.logs.join(format!("{base}-{i}.log"))
    }
}

/// "10997–11000", or a single port.
pub fn port_range(ports: &[u16]) -> String {
    match (ports.first(), ports.last()) {
        (Some(a), Some(b)) if a != b => format!("{a}–{b}"),
        (Some(a), _) => a.to_string(),
        _ => String::new(),
    }
}

/// Restart dead members of the extra pools (the main pool is healed by `php_heal`).
fn heal_extra_pools(app: &App, log: Log) -> Result<usize> {
    let mut fixed = 0;
    for version in recorded_pools(app) {
        let key = pool_key(&version);
        let mut recs = app.state.procs(&key);
        if !recs.iter().any(alive) {
            continue;
        }
        let Some(v) = app.versions("php").into_iter().find(|v| v.name == version) else { continue };
        let env = full_env(&Php, app, &v);
        let n = recs.len();
        let mut spawned = Vec::new();
        let mut failed = None;
        for (i, rec) in recs.iter_mut().enumerate() {
            if !alive(rec) {
                if let Some(port) = rec.port {
                    match spawn(&php_command(app, &v, port), &v.path, env.as_ref(), &pool_log(app, &version, i, n)) {
                        Ok(mut new) => {
                            new.port = Some(port);
                            spawned.push(new.pid);
                            *rec = new;
                        }
                        Err(e) => {
                            failed = Some(e);
                            break;
                        }
                    }
                }
            }
        }
        let here = spawned.len();
        if here > 0 {
            // Saved even when a later spawn failed: an unrecorded process would hold its port.
            save_healed_pool(app, &key, &recs, spawned)?;
            log(&format!("PHP {}: restarted {here} pool process(es)", v.number()));
            fixed += here;
        }
        if let Some(e) = failed {
            return Err(e);
        }
    }
    Ok(fixed)
}

/// Pick the pool's base port before configs are generated.
pub fn php_plan_ports(app: &App) -> Result<()> {
    if Php.running(app) {
        return Ok(());
    }
    let mut base = app.settings.port("php");
    let n = php_children(app);
    let table = listening();
    if (base..base.saturating_add(n)).any(|p| table.contains_key(&p)) {
        base = app.settings.port("php_fallback");
    }
    app.state.put("php_port_base", json!(base))
}

pub fn php_in_apache(app: &App) -> bool {
    app.settings.str("web_server") == "apache" && crate::configs::php_apache_module(app, None).is_some()
}

fn php_command(app: &App, v: &Version, port: u16) -> Vec<String> {
    let ini = crate::configs::php_ini_dir(app, v).join("php.ini");
    vec![fwd(&v.exe), "-b".into(), format!("127.0.0.1:{port}"), "-c".into(), fwd(ini)]
}

/// Restart pool members that died, in the main pool and every extra pool. Called
/// periodically by the GUI. A pool with no live member at all is left alone: its records may
/// be from before a reboot, and starting PHP on its own would surprise the user.
pub fn php_heal(app: &App, log: Log) -> Result<usize> {
    let extra = heal_extra_pools(app, log).unwrap_or_else(|e| {
        log(&format!("PHP: couldn't restart a pool process: {e:#}"));
        0
    });
    Ok(extra + heal_main_pool(app, log)?)
}

/// A failed tracking write must only stop newly launched replacements.
fn save_healed_pool(app: &App, key: &str, recs: &[ProcRec], spawned: Vec<u32>) -> Result<()> {
    app.state.set_procs(key, recs).inspect_err(|_| {
        for pid in spawned {
            kill_tree(pid, Duration::from_secs(5));
        }
    })
}

fn heal_main_pool(app: &App, log: Log) -> Result<usize> {
    let mut recs = Php.records(app);
    if !recs.iter().any(alive) {
        return Ok(0);
    }
    let Some(v) = Php.version(app) else { return Ok(0) };
    let env = full_env(&Php, app, &v);
    let n = recs.len();
    let mut spawned = Vec::new();
    let mut failed = None;
    for (i, rec) in recs.iter_mut().enumerate() {
        if !alive(rec) {
            if let Some(port) = rec.port {
                match spawn(&php_command(app, &v, port), &v.path, env.as_ref(), &Php.log_path(app, i, n)) {
                    Ok(mut new) => {
                        new.port = Some(port);
                        spawned.push(new.pid);
                        *rec = new;
                    }
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
        }
    }
    let fixed = spawned.len();
    if fixed > 0 {
        save_healed_pool(app, "php", &recs, spawned)?;
        log(&format!("PHP: restarted {fixed} pool process(es)"));
    }
    match failed {
        Some(e) => Err(e),
        None => Ok(fixed),
    }
}

impl Service for Php {
    fn id(&self) -> &'static str {
        "php"
    }
    fn name(&self) -> &'static str {
        "PHP"
    }
    fn tool(&self) -> &'static str {
        "php"
    }
    fn order(&self) -> u32 {
        80
    }
    fn start_timeout(&self) -> u64 {
        15
    }

    fn enabled(&self, app: &App) -> bool {
        match app.settings.str("web_server").as_str() {
            "nginx" => true,
            "apache" => !php_in_apache(app),
            _ => false,
        }
    }
    fn set_enabled(&self, _app: &App, _on: bool) -> Result<()> {
        Ok(()) // follows the web server choice
    }
    fn status(&self, app: &App) -> String {
        if !self.running(app) && self.installed(app) && php_in_apache(app) {
            return "in Apache".into();
        }
        generic_status(self, app)
    }
    fn ports(&self, app: &App) -> Vec<u16> {
        php_pool_ports(app)
    }
    fn env(&self, app: &App, v: &Version) -> Option<HashMap<String, String>> {
        Some(HashMap::from([
            ("PHP_FCGI_MAX_REQUESTS".into(), app.settings.u64("php.max_requests", 0).to_string()),
            ("PHP_FCGI_CHILDREN".into(), "0".into()),
            ("PHPRC".into(), crate::configs::php_ini_dir(app, v).display().to_string()),
            ("PHP_INI_SCAN_DIR".into(), String::new()),
        ]))
    }
    fn prepare(&self, app: &App, _v: &Version, _log: Log) -> Result<()> {
        for d in ["sessions", "uploads"] {
            fs::create_dir_all(app.paths.tmp.join("php").join(d))?;
        }
        Ok(())
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>> {
        php_pool_ports(app).into_iter().map(|p| php_command(app, v, p)).collect()
    }
    fn annotate(&self, app: &App, recs: &mut [ProcRec]) {
        for (r, p) in recs.iter_mut().zip(php_pool_ports(app)) {
            r.port = Some(p);
        }
    }
}

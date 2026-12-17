//! One type per managed program. The [`Service`] trait's default methods do the generic work
//! (port checks, spawning, health checks, stopping); each service only says what's specific.
//!
//! To add a service: implement `Service`, add it to [`all`], add its executable to
//! `versions::TOOLS`, and a default to `settings::defaults()` (services + ports).

mod web;
pub use web::*;
mod php;
pub use php::*;
mod mysql;
pub use mysql::*;
mod postgres;
pub use postgres::*;
mod tools;
pub use tools::*;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::json;

use crate::core::App;
use crate::error::{service_err, DsError};
use crate::procs::{alive, kill_tree, listening, port_open, port_owner, record, spawn, wait_exit};
use crate::settings::ProcRec;
use crate::util::{command, exe, fwd, path_sep, run, run_logged, tail, IS_WIN};
use crate::versions::Version;
use crate::Log;

pub fn describe_ports(ports: &[u16]) -> String {
    match ports.len() {
        0 => String::new(),
        1 => format!(" on port {}", ports[0]),
        n if n > 2 && ports.windows(2).all(|w| w[1] == w[0] + 1) => format!(" on ports {}-{}", ports[0], ports[n - 1]),
        _ => format!(" on ports {}", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")),
    }
}

pub trait Service: Send + Sync {
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    fn tool(&self) -> &'static str;
    /// Start order (stop runs in reverse).
    fn order(&self) -> u32 {
        50
    }
    /// Databases are never killed without asking.
    fn database(&self) -> bool {
        false
    }
    fn start_timeout(&self) -> u64 {
        20
    }
    fn stop_timeout(&self) -> u64 {
        15
    }

    fn version(&self, app: &App) -> Option<Version> {
        app.active(self.tool())
    }
    fn installed(&self, app: &App) -> bool {
        self.version(app).is_some()
    }
    fn enabled(&self, app: &App) -> bool {
        app.settings.bool(&format!("services.{}", self.id()))
    }
    fn set_enabled(&self, app: &App, on: bool) -> Result<()> {
        app.settings.set(&format!("services.{}", self.id()), json!(on))
    }

    fn ports(&self, _app: &App) -> Vec<u16> {
        vec![]
    }
    fn commands(&self, app: &App, v: &Version) -> Vec<Vec<String>>;
    fn env(&self, _app: &App, _v: &Version) -> Option<HashMap<String, String>> {
        None
    }
    fn cwd(&self, _app: &App, v: &Version) -> PathBuf {
        v.path.clone()
    }
    /// Create folders, initialize data. Runs before every start.
    fn prepare(&self, _app: &App, _v: &Version, _log: Log) -> Result<()> {
        Ok(())
    }
    /// Fail if the generated config is invalid.
    fn check_config(&self, _app: &App, _v: &Version) -> Result<()> {
        Ok(())
    }
    /// Ask the program to shut down. Ok(true) if the request was sent.
    fn clean_stop(&self, _app: &App, _v: &Version) -> Result<bool> {
        Ok(false)
    }
    /// Add info (e.g. the port) to process records after spawning.
    fn annotate(&self, _app: &App, _recs: &mut [ProcRec]) {}

    fn log_path(&self, app: &App, i: usize, n: usize) -> PathBuf {
        if n <= 1 {
            app.paths.logs.join(format!("{}.log", self.id()))
        } else {
            app.paths.logs.join(format!("{}-{i}.log", self.id()))
        }
    }

    fn records(&self, app: &App) -> Vec<ProcRec> {
        app.state.procs(self.id())
    }
    fn running(&self, app: &App) -> bool {
        self.records(app).iter().any(alive)
    }
    fn status(&self, app: &App) -> String {
        generic_status(self, app)
    }
    fn start(&self, app: &App, log: Log) -> Result<()> {
        generic_start(self, app, log)
    }
    fn stop(&self, app: &App, log: Log, force: bool) -> Result<()> {
        generic_stop(self, app, log, force)
    }
    fn restart(&self, app: &App, log: Log) -> Result<()> {
        self.stop(app, log, false)?;
        self.start(app, log)
    }
    fn reload(&self, app: &App, log: Log) -> Result<()> {
        self.restart(app, log)
    }
}

pub fn generic_status<S: Service + ?Sized>(s: &S, app: &App) -> String {
    if !s.installed(app) {
        return "not installed".into();
    }
    let recs = s.records(app);
    let up = recs.iter().filter(|r| alive(r)).count();
    if up == 0 {
        "stopped".into()
    } else if up == recs.len() {
        "running".into()
    } else {
        "degraded".into()
    }
}

pub fn full_env<S: Service + ?Sized>(s: &S, app: &App, v: &Version) -> Option<HashMap<String, String>> {
    s.env(app, v).map(|extra| crate::util::env_with(&extra))
}

pub fn generic_start<S: Service + ?Sized>(s: &S, app: &App, log: Log) -> Result<()> {
    if s.running(app) {
        log(&format!("{} is already running", s.name()));
        return Ok(());
    }
    let v = s
        .version(app)
        .ok_or_else(|| service_err(format!("{} is not installed. Add it on the Install page.", s.name())))?;
    let table = listening();
    for p in s.ports(app) {
        if let Some(owner) = port_owner(p, &table) {
            return Err(DsError::PortInUse { sid: s.id().into(), name: s.name().into(), port: p, owner }.into());
        }
    }
    s.prepare(app, &v, log)?;
    s.check_config(app, &v)?;
    let env = full_env(s, app, &v);
    let cmds = s.commands(app, &v);
    let n = cmds.len();
    let mut recs = Vec::new();
    for (i, cmd) in cmds.iter().enumerate() {
        match spawn(cmd, &s.cwd(app, &v), env.as_ref(), &s.log_path(app, i, n)) {
            Ok(r) => recs.push(r),
            Err(e) => {
                abort(s, app, &recs);
                return Err(e);
            }
        }
    }
    s.annotate(app, &mut recs);
    if let Err(e) = app.state.set_procs(s.id(), &recs) {
        abort(s, app, &recs);
        return Err(e.context(format!("Could not record {} startup", s.name())));
    }
    wait_ready(s, app, &recs, n)?;
    log(&format!("{} {} started{}", s.name(), v.number(), describe_ports(&s.ports(app))));
    Ok(())
}

fn abort<S: Service + ?Sized>(s: &S, app: &App, recs: &[ProcRec]) {
    for r in recs {
        kill_tree(r.pid, Duration::from_secs(5));
    }
    let _ = app.state.set_procs(s.id(), &[]);
}

fn wait_ready<S: Service + ?Sized>(s: &S, app: &App, recs: &[ProcRec], n: usize) -> Result<()> {
    let start = Instant::now();
    let ports = s.ports(app);
    let dead = |recs: &[ProcRec]| recs.iter().position(|r| !alive(r));
    while start.elapsed() < Duration::from_secs(s.start_timeout()) {
        if let Some(i) = dead(recs) {
            abort(s, app, recs);
            return Err(service_err(format!(
                "{} exited during startup. Last log lines:\n{}",
                s.name(),
                tail(&s.log_path(app, i, n), 20)
            )));
        }
        if ports.iter().all(|p| port_open(*p)) {
            thread::sleep(Duration::from_millis(750)); // catch programs that bind and then abort
            if let Some(i) = dead(recs) {
                abort(s, app, recs);
                return Err(service_err(format!(
                    "{} stopped right after starting. Last log lines:\n{}",
                    s.name(),
                    tail(&s.log_path(app, i, n), 20)
                )));
            }
            return Ok(());
        }
        thread::sleep(Duration::from_millis(250));
    }
    abort(s, app, recs);
    Err(service_err(format!(
        "{} did not become ready within {}s. Last log lines:\n{}",
        s.name(),
        s.start_timeout(),
        tail(&s.log_path(app, 0, n), 20)
    )))
}

pub fn generic_stop<S: Service + ?Sized>(s: &S, app: &App, log: Log, force: bool) -> Result<()> {
    let recs: Vec<ProcRec> = s.records(app).into_iter().filter(alive).collect();
    if recs.is_empty() {
        app.state.set_procs(s.id(), &[])?;
        return Ok(());
    }
    let mut sent = false;
    if let Some(v) = s.version(app) {
        match s.clean_stop(app, &v) {
            Ok(b) => sent = b,
            Err(e) => log(&format!("{}: clean shutdown failed: {e}", s.name())),
        }
    }
    if !(sent && wait_exit(&recs, Duration::from_secs(s.stop_timeout()))) {
        if s.database() && !force {
            return Err(DsError::NeedsForce {
                sid: s.id().to_string(),
                msg: format!(
                    "{} did not shut down cleanly. Force it to stop? Unsaved data may be lost (it will recover on next start).",
                    s.name()
                ),
            }
            .into());
        }
        for r in &recs {
            kill_tree(r.pid, Duration::from_secs(5));
        }
    }
    app.state.set_procs(s.id(), &[])?;
    log(&format!("{} stopped", s.name()));
    Ok(())
}

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn record_port(recs: &mut [ProcRec], port: u16) {
    if let Some(r) = recs.first_mut() {
        r.port = Some(port);
    }
}

/// The port a running single-process service was started on (recorded at start).
fn started_port<S: Service + ?Sized>(s: &S, app: &App) -> Option<u16> {
    s.records(app).iter().find(|r| alive(r)).and_then(|r| r.port)
}

/// The last `max` bytes of a message, cut on a character boundary.
fn last_bytes(msg: &str, max: usize) -> &str {
    let mut start = msg.len().saturating_sub(max);
    while !msg.is_char_boundary(start) {
        start += 1;
    }
    &msg[start..]
}

fn check(out: Result<crate::util::CmdOut>, what: &str) -> Result<()> {
    let out = out?;
    if out.ok() {
        Ok(())
    } else {
        Err(service_err(format!("{what} config test failed:\n{}", out.message())))
    }
}

/// Every service, in start order.
pub fn all() -> Vec<Box<dyn Service>> {
    let mut v: Vec<Box<dyn Service>> = vec![
        Box::new(MySql),
        Box::new(Postgres),
        Box::new(Mongo),
        Box::new(Redis),
        Box::new(Memcached),
        Box::new(Mailpit),
        Box::new(Php),
        Box::new(Apache),
        Box::new(Nginx),
    ];
    v.sort_by_key(|s| s.order());
    v
}

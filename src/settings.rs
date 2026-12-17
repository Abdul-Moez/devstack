//! settings.json (preferences), usr/secrets.json (passwords/tokens) and tmp/state.json (what's
//! running). Plain JSON so they can be edited by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

use crate::util::{write_if_changed, write_lock};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub fn defaults() -> Value {
    json!({
        "hostname_template": "{name}.test",
        "www_dir": "",
        "workspace": {},
        "appearance": {"home":"projects","theme":"system","density":"comfortable","accent":"orange"},
        "web_server": "apache",
        "ssl": true,
        "lan_access": false,
        "laragon_dir": "",
        "laragon": {"versions": false, "data": false, "asked": false, "allow_upgrade": false},
        "start_all_on_launch": false,
        "run_on_startup": false,
        "minimize_to_tray": true,
        "stop_all_on_exit": true,
        "editor": "",
        "terminal": "cmd",
        "services": {"mysql": true, "mailpit": true, "postgresql": false, "redis": false,
                     "memcached": false, "mongodb": false},
        "versions": {},
        "ports": {"http": 80, "https": 443, "php": 10987, "php_fallback": 20987, "mysql": 3306,
                  "postgresql": 5432, "mongodb": 27017, "redis": 6379, "memcached": 11211,
                  "mailpit_smtp": 1025, "mailpit_ui": 8025},
        "php": {"children": 10, "site_children": 4, "max_requests": 0, "build": "ts", "timezone": "UTC",
                "memory_limit": "512M", "upload_max_filesize": "256M", "post_max_size": "256M",
                "max_execution_time": 300, "extensions": {}, "xdebug": false,
                "auto_update": true, "auto_switch": false},
        "memcached": {"memory_mb": 64},
        "backup": {"enabled": true, "interval_hours": 8, "keep": 5},
        "quick_app": {"create_database": true, "open_browser": true},
        "downloads": {"require_checksum": false},
        "updates": {"cacert": true}
    })
}

pub fn secret_defaults() -> Value {
    json!({"mysql_root_password": "", "ngrok_authtoken": "", "phpmyadmin_secret": ""})
}

pub fn deep_merge(base: &mut Value, over: &Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(existing) if existing.is_object() && v.is_object() => deep_merge(existing, v),
                    _ => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

/// The value at a dotted key ("php.memory_limit"), Null if any part is missing.
pub fn get_dotted(v: &Value, key: &str) -> Value {
    key.split('.').fold(v, |cur, k| cur.get(k).unwrap_or(&Value::Null)).clone()
}

/// The keys (from `keys`) whose value differs between two settings snapshots, with the edited
/// value. An object-valued key such as "ports" is compared one member at a time, so changing
/// one port yields only "ports.mysql". Used by the Settings page so that saving writes only
/// what the user changed there, never stale copies of settings changed elsewhere meanwhile.
pub fn changed_keys(original: &Value, edited: &Value, keys: &[&str]) -> Vec<(String, Value)> {
    let mut out = vec![];
    for k in keys {
        let (a, b) = (get_dotted(original, k), get_dotted(edited, k));
        match (&a, &b) {
            (Value::Object(ao), Value::Object(bo)) => {
                let mut members: Vec<&String> = ao.keys().chain(bo.keys()).collect();
                members.sort();
                members.dedup();
                for m in members {
                    let (x, y) = (ao.get(m.as_str()), bo.get(m.as_str()));
                    if x != y {
                        out.push((format!("{k}.{m}"), y.cloned().unwrap_or(Value::Null)));
                    }
                }
            }
            _ if a != b => out.push((k.to_string(), b)),
            _ => {}
        }
    }
    out
}

/// Set a dotted key inside a JSON value, turning missing or non-object parents into objects.
pub fn set_dotted(root: &mut Value, dotted: &str, value: Value) {
    let parts: Vec<&str> = dotted.split('.').collect();
    let Some((last, parents)) = parts.split_last() else { return };
    let mut cur = root;
    for part in parents {
        if !cur.is_object() {
            *cur = json!({});
        }
        let obj = cur.as_object_mut().expect("made an object above");
        let entry = obj.entry(part.to_string()).or_insert_with(|| json!({}));
        if !entry.is_object() {
            *entry = json!({});
        }
        cur = entry;
    }
    if !cur.is_object() {
        *cur = json!({});
    }
    cur.as_object_mut().expect("made an object above").insert(last.to_string(), value);
}

/// A missing file is the only case in which starting from scratch is safe.
pub(crate) fn read_object(path: &Path) -> Result<Value> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(e).with_context(|| format!("couldn't read {}", path.display())),
    };
    parse_object(path, &text)
}

fn parse_object(path: &Path, text: &str) -> Result<Value> {
    let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .with_context(|| format!("{} is not valid JSON", path.display()))?;
    ensure!(value.is_object(), "{} should contain a JSON object", path.display());
    Ok(value)
}

/// A JSON file merged over defaults. Interior mutability so it can live in a shared App.
pub struct JsonStore {
    path: PathBuf,
    defaults: Value,
    data: Mutex<Value>,
    /// (modified time, length) of the file when it was last loaded or saved.
    seen: Mutex<Option<(SystemTime, u64)>>,
}

impl JsonStore {
    #[cfg(test)]
    pub(crate) fn memory(data: Value) -> Self {
        Self { path: PathBuf::new(), defaults: data.clone(), data: Mutex::new(data), seen: Mutex::new(None) }
    }
    pub fn open(path: PathBuf, defaults: Value) -> Result<Self> {
        let s = JsonStore { path, defaults, data: Mutex::new(Value::Null), seen: Mutex::new(None) };
        s.load()?;
        Ok(s)
    }

    fn stamp(&self) -> Option<(SystemTime, u64)> {
        let m = fs::metadata(&self.path).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// Reload if another process (the CLI, a text editor) changed the file since we last
    /// read or wrote it. Keeps the GUI from showing stale values or overwriting them.
    pub fn refresh(&self) {
        let now = self.stamp();
        let changed = *self.seen.lock().unwrap_or_else(|e| e.into_inner()) != now;
        if changed && now.is_some() {
            let _ = self.load();
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Value> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn read(&self) -> Result<Value> {
        let mut merged = self.defaults.clone();
        deep_merge(&mut merged, &read_object(&self.path)?);
        Ok(merged)
    }

    pub fn load(&self) -> Result<()> {
        let mut data = self.lock();
        let stamp = self.stamp();
        *data = self.read()?;
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = stamp;
        Ok(())
    }

    /// Merge only the requested changes into the current file. Publish to readers
    /// after replacement succeeds, so failed edits cannot leak into a later save.
    pub(crate) fn update(&self, change: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
        let _file = write_lock(&self.path)?;
        let mut data = self.lock();
        let mut next = self.read()?;
        change(&mut next)?;
        write_if_changed(&self.path, &serde_json::to_string_pretty(&next)?)?;
        *data = next;
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = self.stamp();
        Ok(())
    }

    pub fn set_many(&self, changes: &[(String, Value)]) -> Result<()> {
        self.update(|data| {
            for (key, value) in changes {
                set_dotted(data, key, value.clone());
            }
            Ok(())
        })
    }

    pub fn snapshot(&self) -> Value {
        self.lock().clone()
    }

    pub fn get(&self, dotted: &str) -> Value {
        let data = self.lock();
        let mut cur = &*data;
        for part in dotted.split('.') {
            match cur.get(part) {
                Some(v) => cur = v,
                None => return Value::Null,
            }
        }
        cur.clone()
    }

    pub fn str(&self, dotted: &str) -> String {
        match self.get(dotted) {
            Value::String(s) => s,
            Value::Null => String::new(),
            other => other.to_string(),
        }
    }

    pub fn bool(&self, dotted: &str) -> bool {
        self.get(dotted).as_bool().unwrap_or(false)
    }

    pub fn u64(&self, dotted: &str, default: u64) -> u64 {
        let v = self.get(dotted);
        v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(default)
    }

    /// A port from settings; an invalid value (0, > 65535, not a number) falls back to the default.
    pub fn port(&self, key: &str) -> u16 {
        let default = self.defaults.pointer(&format!("/ports/{key}")).and_then(Value::as_u64).unwrap_or(0);
        let valid = |n: u64| u16::try_from(n).ok().filter(|p| *p != 0);
        valid(self.u64(&format!("ports.{key}"), default)).or_else(|| valid(default)).unwrap_or(0)
    }

    pub fn set(&self, dotted: &str, value: Value) -> Result<()> {
        self.update(|data| {
            set_dotted(data, dotted, value);
            Ok(())
        })
    }
}

/// A tracked process.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ProcRec {
    pub pid: u32,
    #[serde(default)]
    pub ctime: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

thread_local! {
    /// See `State::read_once`.
    static STATE_FROZEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Runtime state shared by the GUI and the CLI (both can run at once), so it is re-read
/// before every change.
pub struct State {
    store: JsonStore,
    write: Mutex<()>,
}

impl State {
    #[cfg(test)]
    pub(crate) fn memory() -> Self {
        Self { store: JsonStore::memory(json!({})), write: Mutex::new(()) }
    }
    /// Opens tmp/state.json. A file that isn't valid JSON (a crash mid-write, a bad hand edit)
    /// is moved aside to state.json.bad instead of keeping devstack from starting.
    pub fn open(path: PathBuf) -> Result<Self> {
        let open = || JsonStore::open(path.clone(), json!({"procs": {}}));
        let store = match open() {
            Ok(s) => s,
            Err(e) if e.is::<serde_json::Error>() => {
                let _file = write_lock(&path)?;
                let bad = path.with_extension("json.bad");
                match open() {
                    Err(err) if err.is::<serde_json::Error>() && !bad.try_exists()? => {
                        fs::rename(&path, bad)?;
                        open()?
                    }
                    current => current?,
                }
            }
            Err(e) => return Err(e),
        };
        Ok(State { store, write: Mutex::new(()) })
    }

    fn guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.write.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Readers take the same lock as writers: re-reading the file between another thread's
    /// put and save would throw that thread's change away.
    /// Run `f` with the state file read once, on this thread only: every `procs` / `value`
    /// call inside uses that copy instead of re-reading the file (the window's snapshot asks
    /// dozens of times). Writes, and other threads, are not affected.
    pub fn read_once<R>(&self, f: impl FnOnce() -> R) -> R {
        {
            let _g = self.guard();
            let _ = self.store.load();
        }
        STATE_FROZEN.with(|c| c.set(true));
        let r = f();
        STATE_FROZEN.with(|c| c.set(false));
        r
    }

    fn fresh(&self) {
        if !STATE_FROZEN.with(std::cell::Cell::get) {
            let _ = self.store.load();
        }
    }

    pub fn procs(&self, sid: &str) -> Vec<ProcRec> {
        let _g = self.guard();
        self.fresh();
        // Looked up as one key, not a dotted path: pool ids hold a version ("php:php-8.4.10").
        self.store.get("procs").get(sid).cloned().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }

    pub fn set_procs(&self, sid: &str, recs: &[ProcRec]) -> Result<()> {
        let _g = self.guard();
        self.store.update(|state| {
            let procs = state["procs"].as_object_mut().context("expected an object in state.procs")?;
            if recs.is_empty() {
                procs.remove(sid);
            } else {
                procs.insert(sid.to_string(), serde_json::to_value(recs)?);
            }
            Ok(())
        })
    }

    pub fn value(&self, key: &str) -> Value {
        let _g = self.guard();
        self.fresh();
        self.store.get(key)
    }

    pub fn put(&self, key: &str, value: Value) -> Result<()> {
        let _g = self.guard();
        self.store.set(key, value)
    }

    pub(crate) fn update(&self, change: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
        let _g = self.guard();
        self.store.update(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuse_corrupt_or_non_object_preferences() {
        for text in ["", " ", "{", r#"{"editor":"unfinished","#, "[]", "null"] {
            assert!(parse_object(Path::new("settings.json"), text).is_err(), "{text:?}");
        }
        assert_eq!(parse_object(Path::new("sites.json"), "\u{feff}{}").unwrap(), json!({}));
    }
}

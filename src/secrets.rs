//! Windows encrypts local files by default. Credential Manager remains an explicit choice.
pub mod transfer;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};

use crate::settings::{deep_merge, read_object, secret_defaults};
use crate::util::{write_lock, write_private};
use crate::winutil::vault;

const LOCAL: &str = "windows_dpapi_v1";

#[cfg(windows)]
fn encode(values: &Value) -> Result<Value> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let encrypted = crate::winutil::dpapi(&mut serde_json::to_vec(values)?, true)?;
    Ok(json!({(LOCAL):STANDARD.encode(encrypted)}))
}

fn decode(file: Value) -> Result<Value> {
    let Some(data) = file.get(LOCAL) else { return Ok(file) };
    ensure!(file.as_object().is_some_and(|o| o.len() == 1) && data.is_string(), "Malformed encrypted secrets.json");
    #[cfg(windows)]
    {
        use base64::{engine::general_purpose::STANDARD, Engine};
        let mut encrypted = STANDARD.decode(data.as_str().unwrap_or_default())?;
        let bytes = crate::winutil::dpapi(&mut encrypted, false).context(
            "Could not decrypt secrets.json. Use the original Windows account or import an encrypted transfer file.",
        )?;
        Ok(serde_json::from_slice(&bytes)?)
    }
    #[cfg(not(windows))]
    anyhow::bail!("This file requires the original Windows account.")
}

fn write_local(path: &Path, values: &Value) -> Result<()> {
    #[cfg(windows)]
    {
        let file = encode(values)?;
        ensure!(decode(file.clone())? == *values, "Local credential verification failed");
        write_private(path, &file.to_string())?;
    }
    #[cfg(not(windows))]
    write_private(path, &serde_json::to_string_pretty(values)?)?;
    Ok(())
}

const MARKER: &str = "windows_credential";
struct Record {
    key: Option<String>,
    values: Value,
}
pub struct Secrets {
    path: PathBuf,
    data: Mutex<Record>,
}

fn marker(data: &Value) -> Result<Option<String>> {
    let Some(value) = data.get(MARKER) else { return Ok(None) };
    let id = value.as_str().unwrap_or_default();
    ensure!(
        data.as_object().is_some_and(|o| o.len() == 1) && id.len() == 32 && id.chars().all(|c| c.is_ascii_hexdigit()),
        "Invalid Credential Manager reference in secrets.json"
    );
    Ok(Some(id.into()))
}

fn read(path: &Path) -> Result<Record> {
    let file = read_object(path)?;
    let key = marker(&file)?;
    let values = match &key {
        Some(id) => vault::read(id).context(
            "Couldn't open this installation's Windows credential. Use the original Windows account and computer.",
        )?,
        None => decode(file)?,
    };
    ensure!(values.is_object(), "Invalid secret data");
    let mut merged = secret_defaults();
    deep_merge(&mut merged, &values);
    Ok(Record { key, values: merged })
}

/// Keep the original file authoritative until the target has been read back.
fn publish_credential(
    id: &str,
    values: &Value,
    write: impl FnOnce(&str, &Value) -> Result<()>,
    read_back: impl FnOnce(&str) -> Result<Value>,
    remove: impl FnOnce(&str) -> Result<()>,
    commit: impl FnOnce(&Value) -> Result<()>,
) -> Result<()> {
    write(id, values)?;
    let result = (|| -> Result<()> {
        ensure!(read_back(id)? == *values, "Credential verification failed");
        commit(&json!({(MARKER):id}))
    })();
    if let Err(e) = result {
        if let Err(cleanup) = remove(id) {
            return Err(e.context(format!("Also couldn't remove unused Windows credential: {cleanup:#}")));
        }
        return Err(e);
    }
    Ok(())
}

impl Secrets {
    #[cfg(test)]
    pub(crate) fn memory() -> Self {
        Self { path: PathBuf::new(), data: Mutex::new(Record { key: None, values: secret_defaults() }) }
    }
    pub fn open(path: PathBuf) -> Result<Self> {
        Ok(Self { data: Mutex::new(read(&path)?), path })
    }
    pub fn protected(&self) -> bool {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).key.is_some()
    }
    pub fn str(&self, key: &str) -> String {
        self.data.lock().unwrap_or_else(|e| e.into_inner()).values[key].as_str().unwrap_or_default().to_string()
    }
    pub fn refresh(&self) -> Result<()> {
        let mut current = self.data.lock().unwrap_or_else(|e| e.into_inner());
        *current = read(&self.path)?;
        Ok(())
    }
    pub fn set(&self, key: &str, value: Value) -> Result<()> {
        self.edit(key, None, value)
    }
    pub fn replace(&self, key: &str, expected: &str, value: &str) -> Result<()> {
        self.edit(key, Some(expected), json!(value))
    }
    fn edit(&self, key: &str, expected: Option<&str>, value: Value) -> Result<()> {
        ensure!(key != MARKER && key != LOCAL, "Reserved credential field");
        let _guard = write_lock(&self.path)?;
        let mut current = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = read(&self.path)?;
        if let Some(old) = expected {
            ensure!(record.values[key].as_str() == Some(old), "This credential changed elsewhere. Reload and retry.");
        }
        record.values[key] = value;
        match &record.key {
            Some(id) => vault::write(id, &record.values)?,
            None => {
                write_local(&self.path, &record.values)?;
            }
        }
        *current = record;
        Ok(())
    }

    pub fn protect_local(&self) -> Result<()> {
        let _guard = write_lock(&self.path)?;
        let mut current = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let record = read(&self.path)?;
        ensure!(record.key.is_none(), "Credential Manager is already enabled");
        ensure!(cfg!(windows), "Local encryption requires Windows");
        write_local(&self.path, &record.values)?;
        *current = record;
        Ok(())
    }

    /// Write and verify the new location before switching the reference.
    pub fn use_windows(&self, on: bool) -> Result<()> {
        let _guard = write_lock(&self.path)?;
        let mut current = self.data.lock().unwrap_or_else(|e| e.into_inner());
        let mut record = read(&self.path)?;
        if on && record.key.is_none() {
            let id = crate::util::random_hex(32);
            publish_credential(&id, &record.values, vault::write, vault::read, vault::remove, |reference| {
                write_private(&self.path, &reference.to_string()).map(|_| ())
            })?;
            record.key = Some(id);
        } else if !on {
            if let Some(id) = record.key.take() {
                write_local(&self.path, &record.values)?;
                *current = record;
                return vault::remove(&id)
                    .context("Local copy saved. Windows still holds the previous devstack credential.");
            }
        }
        *current = record;
        Ok(())
    }
}

#[cfg(windows)]
#[test]
fn windows_encryption_round_trip_and_mixed_file_rejection() {
    let values = json!({"password":"dummy sample"});
    let mut file = encode(&values).unwrap();
    assert!(!file.to_string().contains("dummy sample"));
    assert_eq!(decode(file.clone()).unwrap(), values);
    file["other"] = json!("edit");
    assert!(decode(file).is_err());
    assert!(decode(json!({(LOCAL): "invalid!"})).is_err());
}

#[test]
fn references_never_silently_replace_portable_secrets() {
    assert!(marker(&json!({"mysql_root_password":"sample"})).unwrap().is_none());
    assert!(marker(&json!({"windows_credential":"bad"})).is_err());
    let id = "a".repeat(32);
    assert!(marker(&json!({"windows_credential":id,"token":"edited"})).is_err());
    assert_eq!(marker(&json!({"windows_credential":id})).unwrap(), Some(id));
}

#[test]
fn vault_migration_commits_only_after_verification_and_cleans_up_failures() {
    use std::cell::RefCell;
    let id = "1".repeat(32);
    let values = json!({"mysql_root_password":"test only"});
    for fail in ["read", "save", "none"] {
        let storage = RefCell::new(None);
        let mut reference = None;
        let status = publish_credential(
            &id,
            &values,
            |_, v| {
                storage.replace(Some(v.clone()));
                Ok(())
            },
            |_| if fail == "read" { Ok(json!({})) } else { Ok(storage.borrow().clone().unwrap()) },
            |_| {
                storage.take();
                Ok(())
            },
            |v| {
                ensure!(fail != "save", "Save failed");
                reference = marker(v)?;
                Ok(())
            },
        );
        assert_eq!(status.is_ok(), fail == "none");
        if fail == "none" {
            assert_eq!(reference, Some(id.clone()));
            assert_eq!(*storage.borrow(), Some(values.clone()));
        } else {
            assert!(reference.is_none());
            assert!(storage.borrow().is_none());
        }
    }
}

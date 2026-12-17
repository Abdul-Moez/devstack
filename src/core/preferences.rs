//! Preferences are applied together. Compare only edited keys and compensate on failure.
use super::*;
use crate::settings::{get_dotted, set_dotted};
use anyhow::ensure;

fn merge(data: &mut Value, expected: &Value, changes: &[(String, Value)]) -> Result<()> {
    for (key, _) in changes {
        ensure!(
            get_dotted(data, key) == get_dotted(expected, key),
            "{key} was changed elsewhere. Reload the settings and retry."
        );
    }
    let mut candidate = data.clone();
    for (key, value) in changes {
        set_dotted(&mut candidate, key, value.clone());
    }
    if changes.iter().any(|(k, _)| k.starts_with("ports.")) {
        let mut used = HashSet::new();
        for (key, n) in candidate["ports"].as_object().ok_or_else(|| anyhow!("Invalid port settings"))? {
            let port = n.as_u64().or_else(|| n.as_str()?.parse().ok()).unwrap_or(0);
            ensure!(
                (1..=65535).contains(&port) && used.insert(port),
                "Port {port} for {key} is invalid or already assigned."
            );
        }
    }
    *data = candidate;
    Ok(())
}

impl App {
    pub fn set_lan(&self, on: bool, log: Log) -> Result<()> {
        self.apply_preferences(&self.settings.snapshot(), &[("lan_access".into(), json!(on))], None, log)
    }

    pub fn apply_preferences(
        &self,
        original: &Value,
        edits: &[(String, Value)],
        token: Option<(&str, &str)>,
        log: Log,
    ) -> Result<()> {
        let _op = self.lock();
        let _commit = crate::util::write_lock(&self.paths.tmp.join("version-switch"))?;
        let before_running: Vec<_> = self.services.iter().filter(|s| s.running(self)).collect();
        let reload = edits.iter().any(|(k, _)| {
            k.starts_with("php.")
                || k.starts_with("ports.")
                || k.starts_with("laragon")
                || matches!(k.as_str(), "www_dir" | "hostname_template" | "lan_access")
        });
        let startup = edits.iter().find(|(k, _)| k == "run_on_startup");
        let mut edited = original.clone();
        for (k, v) in edits {
            set_dotted(&mut edited, k, v.clone());
        }
        let prior: Vec<_> = edits.iter().map(|(k, _)| (k.clone(), get_dotted(original, k))).collect();
        if !edits.is_empty() {
            self.settings.update(|s| merge(s, original, edits))?;
        }
        let mut token_written = false;
        let apply = (|| -> Result<()> {
            if let Some((old, new)) = token {
                self.secrets.replace("ngrok_authtoken", old, new)?;
                token_written = true;
            }
            if reload {
                self.paths().ensure()?;
                self.reload_inner(log)?;
            }
            if let Some((_, v)) = startup {
                self.sync_autostart(v.as_bool().unwrap_or(false))?;
            }
            Ok(())
        })();
        if let Err(error) = apply {
            let mut report = Report::default();
            report.failed("Save settings", &error);
            if let Some((old, new)) = token.filter(|_| token_written) {
                report.recovery("Token", self.secrets.replace("ngrok_authtoken", new, old));
            }
            if !edits.is_empty() {
                let recovered = self.settings.update(|s| merge(s, &edited, &prior));
                let can_reload = recovered.is_ok() && reload;
                report.recovery("Preferences", recovered);
                if can_reload {
                    report.recovery("Configuration", self.reload_inner(log));
                    for s in before_running {
                        if !s.running(self) && (s.id() != "php" || s.enabled(self)) {
                            report.recovery(s.name(), self.start_inner(s.id(), log));
                        }
                    }
                }
            }
            return report.finish("Saving settings");
        }
        log("Settings saved");
        Ok(())
    }

    fn sync_autostart(&self, on: bool) -> Result<()> {
        winutil::set_autostart(if on { Some(winutil::gui_command(&self.paths.root)) } else { None }.as_deref())
    }

    pub fn set_web_server(&self, which: &str, log: Log) -> Result<()> {
        ensure!(matches!(which, "apache" | "nginx" | ""), "Unknown web server {which}");
        self.change_web("web_server", json!(which), log)
    }
    pub fn set_ssl(&self, on: bool, log: Log) -> Result<()> {
        self.change_web("ssl", json!(on), log)
    }

    fn change_web(&self, key: &str, value: Value, log: Log) -> Result<()> {
        let _op = self.lock();
        let _commit = crate::util::write_lock(&self.paths.tmp.join("version-switch"))?;
        self.settings.load()?;
        let before = self.settings.snapshot();
        if before[key] == value {
            return Ok(());
        }
        let old = self.web().filter(|w| w.running(self));
        if let Some(w) = old {
            if key == "web_server" {
                if let Some(id) = value.as_str().filter(|s| !s.is_empty()) {
                    ensure!(self.find_svc(id)?.installed(self), "Install {id} before switching web servers.");
                }
            }
            w.stop(self, log, false)?;
        }
        let mut committed = false;
        let apply = (|| -> Result<()> {
            self.settings.update(|s| merge(s, &before, &[(key.to_string(), value.clone())]))?;
            committed = true;
            self.reload_inner(log)?;
            if let Some(next) = self.web().filter(|_| old.is_some()) {
                self.start_inner(next.id(), log)?;
            } else if self.svc("php").running(self) && !self.svc("php").enabled(self) {
                self.svc("php").stop(self, log, false)?;
            }
            Ok(())
        })();
        if let Err(e) = apply {
            let mut report = Report::default();
            report.failed("Web change", &e);
            let restore = (|| -> Result<()> {
                if committed {
                    if let Some(w) = self.web().filter(|w| w.running(self)) {
                        w.stop(self, log, false)?;
                    }
                    self.settings.update(|s| {
                        ensure!(s[key] == value, "{key} has changed elsewhere");
                        s[key] = before[key].clone();
                        Ok(())
                    })?;
                }
                if let Some(w) = old {
                    self.start_inner(w.id(), log)?;
                } else {
                    self.reload_inner(log)?;
                }
                Ok(())
            })();
            report.recovery("Previous web settings", restore);
            return report.finish("Web change");
        }
        log(&format!(
            "Web server: {}. HTTPS {}.",
            self.web().map_or("none", |s| s.name()),
            if self.settings.bool("ssl") { "on" } else { "off" }
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_external_change_to_a_different_key_survives_save_and_rollback() {
        let old = json!({"lan_access":false,"editor":"old"});
        let mut now = json!({"lan_access":true,"editor":"old"});
        merge(&mut now, &old, &[("editor".into(), json!("new"))]).unwrap();
        assert_eq!(now["lan_access"], true);
        let expected = now.clone();
        now["editor"] = json!("independent");
        assert!(merge(&mut now, &expected, &[("editor".into(), json!("old"))]).is_err());
        assert_eq!(now["editor"], "independent");
    }

    #[test]
    fn merged_port_collision_rejects_the_entire_edit() {
        let mut now = json!({"ports":{"http":80,"https":8443},"editor":"unchanged"});
        let old = json!({"ports":{"http":80,"https":443},"editor":"unchanged"});
        assert!(merge(&mut now, &old, &[("editor".into(), json!("bad")), ("ports.http".into(), json!(8443))]).is_err());
        assert_eq!(now["editor"], "unchanged");
    }
}

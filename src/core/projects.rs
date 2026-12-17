use super::*;

impl App {
    // ------------------------------------------------------------------ projects
    /// Choose a project (a site with its own versions in usr/sites.json), or `None` for the
    /// default versions. Running services whose version changes are stopped and started again
    /// with the new one; the rest just get their configs refreshed. Start all afterwards uses
    /// the project's versions.
    pub fn set_project(&self, name: Option<&str>, log: Log) -> Result<()> {
        let _g = self.lock();
        let _switch = crate::util::write_lock(&self.paths.tmp.join("version-switch"))?;
        self.settings.load()?;
        let wanted: BTreeMap<String, String> = match name {
            None => BTreeMap::new(),
            Some(n) => {
                let site = self
                    .sites()
                    .into_iter()
                    .find(|s| s.name == n)
                    .ok_or_else(|| service_err(format!("There's no project called {n} in www.")))?;
                for (tool, v) in &site.versions {
                    if !self.versions(tool).iter().any(|x| &x.name == v) {
                        return Err(service_err(format!("{n} uses {v}, which isn't installed. Install it, or change the project's versions on the Sites page.")));
                    }
                }
                site.versions
            }
        };
        let after = |tool: &str| wanted.get(tool).cloned().or_else(|| self.default_version(tool).map(|v| v.name));
        let mut restart: Vec<&str> = vec![];
        for s in self.services.iter().rev() {
            if s.running(self) && s.version(self).map(|v| v.name) != after(s.tool()) {
                // A database that won't stop asks the user (NeedsForce). Nothing has changed
                // yet: start again what this loop already stopped, then hand the question on.
                if let Err(e) = s.stop(self, log, false) {
                    for id in restart.iter().rev() {
                        if let Err(e2) = self.find_svc(id).and_then(|s| s.start(self, log)) {
                            log(&format!("ERROR: {e2:#}"));
                        }
                    }
                    return Err(e);
                }
                restart.push(s.id());
            }
        }
        let previous = self.state.value("project");
        let next = name.map(|n| json!({"name": n, "versions": wanted})).unwrap_or(Value::Null);
        let activate = |project: Value| -> Result<()> {
            self.state.put("project", project)?;
            self.reload_inner(log)?;
            for id in restart.iter().rev() {
                let s = self.find_svc(id)?;
                if s.enabled(self) || *id != "php" {
                    self.start_or_apply(s, log)?;
                    if matches!(*id, "apache" | "nginx") {
                        self.start_pools(log)?;
                    }
                }
            }
            if self.web_running() {
                self.sync_php_pool(log)?;
                self.stop_unneeded_pools(log)?;
            }
            Ok(())
        };
        if let Err(error) = activate(next) {
            let recovery = (|| -> Result<()> {
                // Some replacements may already be running. Stop them using their own versions.
                for id in &restart {
                    let s = self.find_svc(id)?;
                    if s.running(self) {
                        s.stop(self, log, false)?;
                    }
                }
                activate(previous)
            })();
            if let Err(e) = recovery {
                return Err(service_err(format!("Project switch failed: {error:#}. Recovery also failed: {e:#}")));
            }
            return Err(error);
        }
        match name {
            Some(n) if wanted.is_empty() => log(&format!("Project {n} (it uses the default versions)")),
            Some(n) => log(&format!(
                "Project {n}: {}",
                wanted.iter().map(|(t, v)| format!("{t} {v}")).collect::<Vec<_>>().join(", ")
            )),
            None => log("Using the default versions"),
        }
        Ok(())
    }

    /// Save a project's web folder and versions, then apply them: the web server picks up the
    /// folder, and if it's the chosen project its versions are switched to.
    pub fn save_project_settings(
        &self,
        name: &str,
        docroot: Option<&str>,
        versions: &BTreeMap<String, String>,
        log: Log,
    ) -> Result<()> {
        let original = self.sites().iter().find(|s| s.name == name).map(sites::SiteSettings::of).unwrap_or_default();
        let mut set = original.clone();
        set.docroot = docroot.map(str::to_string);
        set.versions = versions.clone();
        self.save_site_if_current(name, &set, Some(&original), log)
    }

    /// Save everything the Sites page edits for one site: web folder, project versions, its
    /// own PHP and its environment values; then apply them (reload, or switch to the project's
    /// versions if it is the chosen project). A site with its own PHP drops a project PHP
    /// version: its own always wins.
    pub fn save_site(&self, name: &str, set: &sites::SiteSettings, log: Log) -> Result<()> {
        self.save_site_if_current(name, set, None, log)
    }

    pub(crate) fn save_site_if_current(
        &self,
        name: &str,
        set: &sites::SiteSettings,
        expected: Option<&sites::SiteSettings>,
        log: Log,
    ) -> Result<()> {
        let chosen = self.project().as_deref() == Some(name);
        let before = sites::save_settings(self, name, set, expected, || {
            if chosen {
                self.set_project(Some(name), log)
            } else {
                self.reload(log)
            }
        })?;
        let host = &before.host;
        let (php, env) = (set.php.as_deref(), set.env.as_slice());
        if before.port != set.port {
            match set.port {
                Some(p) => log(&format!("{host} is also served on port {p} to your network")),
                None => log(&format!("{host} is no longer served on a network port")),
            }
        }
        let old_php = before.php;
        if old_php.as_deref() != php {
            match php {
                Some(v) => log(&format!(
                    "{host} now runs on PHP {}",
                    crate::util::parse_version(v).unwrap_or_else(|| v.to_string())
                )),
                None => log(&format!("{host} follows the main PHP again")),
            }
        }
        if before.env != env {
            let names: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
            log(&if names.is_empty() {
                format!("{host}: environment values removed")
            } else {
                format!("{host}: environment set ({})", names.join(", "))
            });
        }
        log(&format!("Saved the settings for {name}"));
        Ok(())
    }

    /// Save a project's versions; if it's the chosen project, switch to them right away.
    pub fn save_project_versions(&self, name: &str, versions: &BTreeMap<String, String>, log: Log) -> Result<()> {
        if self.project().as_deref() == Some(name) {
            let docroot = self.sites().into_iter().find(|s| s.name == name).and_then(|s| s.docroot_rel);
            return self.save_project_settings(name, docroot.as_deref(), versions, log);
        }
        sites::set_versions(self, name, versions)?;
        log(&format!("Saved the versions for {name}"));
        Ok(())
    }

    /// Turn a PHP extension on or off for the main PHP (`version` None) or for one installed
    /// version (an extra pool's). Extensions are stored per series (8.4, 7.4), so every
    /// version of that series follows; only what uses that series restarts.
    pub fn toggle_extension(&self, ext: &str, on: bool, version: Option<&str>, log: Log) -> Result<()> {
        let original = self.settings.snapshot();
        let v = match version {
            None => self.active("php").ok_or_else(|| service_err("PHP is not installed."))?,
            Some(name) => self
                .versions("php")
                .into_iter()
                .find(|v| v.name == name)
                .ok_or_else(|| service_err(format!("{name} is not installed.")))?,
        };
        let edit = if ext == "xdebug" {
            ("php.xdebug".into(), json!(on))
        } else {
            let mut enabled = configs::php_enabled_extensions(self, &v);
            if on && !enabled.iter().any(|e| e == ext) {
                enabled.push(ext.to_string());
            }
            if !on {
                enabled.retain(|e| e != ext);
            }
            enabled.sort();
            (format!("php.extensions.{}", v.series()), json!(enabled))
        };
        self.apply_preferences(&original, &[edit], None, log)?;
        log(&format!("PHP extension {ext} {}", if on { "enabled" } else { "disabled" }));
        Ok(())
    }
}

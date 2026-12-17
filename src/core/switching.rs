use super::*;

impl App {
    // ------------------------------------------------------------------ changes
    /// Change the default version of a tool (and restart its service if it's running).
    pub fn switch_version(&self, tool: &str, name: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        let _switch = crate::util::write_lock(&self.paths.tmp.join("version-switch"))?;
        self.settings.load()?;
        let target = self
            .versions(tool)
            .into_iter()
            .find(|v| v.name == name)
            .ok_or_else(|| service_err(format!("{name} is not installed. Run 'ds versions {tool}'.")))?;
        if let (Some(project), Some(theirs)) = (self.project(), self.project_versions().get(tool).cloned()) {
            // The chosen project decides this tool; only the default changes, for later.
            self.settings.set(&format!("versions.{tool}"), json!(name))?;
            log(&format!("Default {tool} is now {name}. Project {project} keeps using {theirs} until you choose another project."));
            return Ok(());
        }
        let svc = self.service_for_tool(tool);
        let was = svc.is_some_and(|s| s.running(self));
        if let (Some(s), true) = (svc, was) {
            // A target that rejects the live web configuration must not take the working server down.
            if matches!(s.id(), "nginx" | "apache") && s.version(self).is_some_and(|v| v.name != name) {
                s.check_config(self, &target)?;
            }
            s.stop(self, log, false)?;
        }
        let key = format!("versions.{tool}");
        let mut previous = None;
        let mut committed = false;
        let change = (|| -> Result<()> {
            self.settings.update(|settings| {
                previous = settings["versions"].get(tool).cloned();
                crate::settings::set_dotted(settings, &key, json!(name));
                Ok(())
            })?;
            committed = true;
            self.reload_inner(log)?;
            if let Some(s) = svc.filter(|s| was && (s.enabled(self) || s.id() != "php")) {
                self.start_or_apply(s, log)?;
                if matches!(s.id(), "apache" | "nginx") {
                    self.start_pools(log)?;
                }
            }
            if tool == "php" && self.web_running() {
                self.sync_php_pool(log)?;
            }
            Ok(())
        })();
        if let Err(error) = change {
            let rollback = (|| -> Result<()> {
                if committed {
                    if let Some(s) = svc.filter(|s| s.running(self)) {
                        s.stop(self, log, false)?;
                    }
                    self.settings.update(|settings| restore_version(settings, tool, name, previous))?;
                }
                self.prepare(log)?;
                if let Some(s) = svc.filter(|_| was) {
                    self.start_or_apply(s, log)?;
                    if matches!(s.id(), "apache" | "nginx") {
                        self.start_pools(log)?;
                    }
                }
                if tool == "php" && self.web_running() {
                    self.sync_php_pool(log)?;
                }
                self.apply_dirty(log)?;
                Ok(())
            })();
            if let Err(recovery) = rollback {
                let selected = self.active(tool).map_or_else(|| "none".into(), |v| v.name);
                let running = svc.is_some_and(|s| s.running(self));
                return Err(service_err(format!("Switching {tool} failed: {error:#}. Recovery also failed: {recovery:#}. Selected {selected}. Service running: {running}.")));
            }
            log(&format!("Restored the previous {tool} version."));
            return Err(error);
        }
        if tool == "mysql" {
            if let Some(folder) = self
                .active("mysql")
                .and_then(|v| services::mysql_data_dir(self, &v).file_name().map(|n| n.to_string_lossy().into_owned()))
            {
                log(&format!("Note: each MySQL series keeps its own data folder ({folder})."));
            }
        }
        log(&format!("{tool}: now using {name}"));
        Ok(())
    }
}

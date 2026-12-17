use super::*;

impl App {
    // ------------------------------------------------------------------ lifecycle
    /// Start every enabled service. Returns the names of the ones that failed.
    pub fn start_all(&self, log: Log) -> Result<Vec<String>> {
        Ok(self.start_all_detailed(log)?.into_iter().map(|(_, name, _)| name).collect())
    }

    /// Like `start_all`, with (service id, name, error) for each service that failed.
    pub fn start_all_detailed(&self, log: Log) -> Result<Vec<(String, String, anyhow::Error)>> {
        let _g = self.lock();
        self.prepare(log)?;
        let mut failed = vec![];
        for s in &self.services {
            if !s.enabled(self) {
                continue;
            }
            if !s.installed(self) {
                log(&format!("{} is enabled but not installed; skipped (Install page).", s.name()));
                continue;
            }
            if matches!(s.id(), "apache" | "nginx") {
                // The extra pools first, so the web server's first requests find them.
                if let Err(e) = self.start_pools_for_web(log) {
                    failed.push((s.id().to_string(), "Site PHP pools".to_string(), e));
                }
            }
            match self.start_or_apply(s.as_ref(), log) {
                Ok(()) => {}
                Err(e) => {
                    log(&format!("ERROR: {e:#}"));
                    failed.push((s.id().to_string(), s.name().to_string(), e));
                }
            }
        }
        if !self.web_running() {
            self.stop_all_pools(log)?;
        }
        Ok(failed)
    }

    /// Try every pool so one broken PHP build doesn't prevent other pools from starting.
    /// Return failures to the caller so an unsuccessful site change can be rolled back.
    pub(super) fn start_pools_for_web(&self, log: Log) -> Result<()> {
        let mut errors = Vec::new();
        for p in services::extra_pools(self, &self.sites()) {
            let was = services::extra_pool_running(self, &p.version.name);
            match services::start_extra_pool(self, &p, log) {
                Ok(()) if !was => self.clear_dirty([format!("php:{}", p.version.name).as_str()]),
                Ok(()) => {}
                Err(e) => {
                    log(&format!("ERROR: {e:#}"));
                    errors.push(format!("{}: {e:#}", p.version.name));
                }
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(service_err(format!("PHP pool startup failed:\n{}", errors.join("\n"))))
        }
    }

    /// Returns ids of databases that refused to stop cleanly (call again with force).
    pub fn stop_all(&self, log: Log, force: bool) -> Result<Vec<String>> {
        let _g = self.lock();
        let mut pending = vec![];
        let mut report = Report::default();
        for s in self.services.iter().rev() {
            if let Err(e) = s.stop(self, log, force) {
                match e.downcast_ref::<DsError>() {
                    Some(DsError::NeedsForce { sid, msg }) => {
                        pending.push(sid.clone());
                        log(msg);
                    }
                    _ => {
                        log(&format!("ERROR: {e:#}"));
                        report.failed(s.name(), &e);
                    }
                }
            }
            if matches!(s.id(), "apache" | "nginx") && !self.web_running() {
                self.stop_all_pools(log)?;
            }
        }
        self.stop_all_pools(log)?;
        share::stop(self, log)?;
        report.finish("Stopping services")?;
        Ok(pending)
    }

    pub fn start(&self, id: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        self.start_inner(id, log)
    }

    pub(super) fn start_inner(&self, id: &str, log: Log) -> Result<()> {
        let s = self.find_svc(id)?;
        self.prepare(log)?;
        let web = id == "apache" || id == "nginx";
        let pools = if web {
            self.sync_php_pool(log)?;
            self.start_pools_for_web(log)
        } else {
            Ok(())
        };
        let r = self.start_or_apply(s, log);
        if web && !s.running(self) {
            self.stop_all_pools(log)?;
        }
        if r.is_ok() && id == "php" && self.web_running() {
            self.apply_dirty(log)?; // the pool may sit on other ports than the web config says
        }
        r.and(pools)
    }

    /// Run the php-cgi pool only when the chosen web server needs it.
    pub(super) fn sync_php_pool(&self, log: Log) -> Result<()> {
        let php = self.svc("php");
        if php.running(self) && !php.enabled(self) {
            php.stop(self, log, false)?;
        } else if php.enabled(self) && php.installed(self) && !php.running(self) {
            php.start(self, log)?;
        }
        Ok(())
    }

    pub fn stop(&self, id: &str, log: Log, force: bool) -> Result<()> {
        let _g = self.lock();
        self.find_svc(id)?.stop(self, log, force)?;
        if matches!(id, "apache" | "nginx") && !self.web_running() {
            self.stop_all_pools(log)?;
        }
        Ok(())
    }

    pub fn restart(&self, id: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        let s = self.find_svc(id)?;
        s.stop(self, log, false)?;
        self.prepare(log)?;
        s.start(self, log)?;
        self.clear_dirty([id]);
        if matches!(id, "apache" | "nginx") {
            self.start_pools(log)?;
        } else if id == "php" && self.web_running() {
            self.apply_dirty(log)?; // new ports reach the running web server
        }
        Ok(())
    }

    /// Restart one extra PHP pool (the PHP page's Restart button). The pool keeps its ports
    /// when they are still free; if it had to move, the web server is reloaded too.
    pub fn restart_pool(&self, version: &str, log: Log) -> Result<()> {
        let _g = self.lock();
        if !self.web_running() {
            return Err(service_err("This PHP starts with the web server. Start the web server first."));
        }
        if !services::extra_pools(self, &self.sites()).iter().any(|p| p.version.name == version) {
            return Err(service_err(format!("No site uses {version} right now.")));
        }
        services::stop_extra_pool(self, version, &|_| {})?;
        self.reload_inner(log)?;
        if services::extra_pool_running(self, version) {
            log(&format!(
                "PHP {}: pool restarted",
                crate::util::parse_version(version).unwrap_or_else(|| version.to_string())
            ));
            Ok(())
        } else {
            Err(service_err(format!("The {version} pool didn't start again. The Logs page has the details.")))
        }
    }

    /// Regenerate configs/hosts/certs and restart only what changed.
    pub fn reload(&self, log: Log) -> Result<()> {
        let _g = self.lock();
        self.reload_inner(log)
    }

    pub(super) fn reload_inner(&self, log: Log) -> Result<()> {
        let changed = self.prepare(log)?;
        // Pools first: a running pool with a new php.ini or size restarts, new pools start, so
        // the web server's new config finds them when it reloads.
        self.restart_main_pool_if_changed(&changed, log)?;
        self.restart_changed_pools(&changed, log)?;
        self.start_pools(log)?;
        let touched = self.apply_dirty(log)?;
        self.stop_unneeded_pools(log)?;
        if !touched {
            log("Reloaded");
        }
        Ok(())
    }
}

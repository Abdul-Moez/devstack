use super::*;

impl App {
    // ------------------------------------------------------------------ extra PHP pools
    pub(super) fn web_running(&self) -> bool {
        self.web().is_some_and(|w| w.running(self))
    }

    /// Only start extra pools while a web server runs.
    pub(super) fn start_pools(&self, log: Log) -> Result<()> {
        if self.web_running() {
            self.start_pools_for_web(log)?;
        }
        Ok(())
    }

    /// Stop pools no site needs any more (or every pool when no web server runs).
    pub(super) fn stop_unneeded_pools(&self, log: Log) -> Result<()> {
        let needed: Vec<String> = if self.web_running() {
            services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect()
        } else {
            vec![]
        };
        for v in services::recorded_pools(self) {
            if !needed.contains(&v) && services::extra_pool_running(self, &v) {
                services::stop_extra_pool(self, &v, log)?;
                log(&format!(
                    "PHP {}: no site needs this pool now",
                    crate::util::parse_version(&v).unwrap_or(v.clone())
                ));
            } else if !needed.contains(&v) {
                services::stop_extra_pool(self, &v, &|_| {})?; // forget stale records
            }
        }
        Ok(())
    }

    pub(super) fn stop_all_pools(&self, log: Log) -> Result<()> {
        for v in services::recorded_pools(self) {
            services::stop_extra_pool(self, &v, log)?;
        }
        Ok(())
    }

    /// Restart the pools whose php.ini changed or whose size no longer matches the setting.
    pub(super) fn restart_changed_pools(&self, changed: &HashSet<String>, log: Log) -> Result<()> {
        let size = usize::from(services::php_site_children(self));
        let mut again = false;
        for v in services::recorded_pools(self) {
            if !services::extra_pool_running(self, &v) {
                continue;
            }
            let resized = services::extra_pool_ports(self, &v).len() != size;
            if changed.contains(&format!("php:{v}")) || resized {
                services::stop_extra_pool(self, &v, log)?;
                again = true;
            }
        }
        if again {
            let needed: Vec<String> =
                services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect();
            services::php_plan_pools(self, &needed)?;
            // Through generate_with_sites, never configs::generate on bare sites: only it
            // fills in the certificate paths (a config without them stops Apache).
            self.generate_with_sites(log)?;
        }
        Ok(())
    }

    /// Start a service, or, when it is already running with a config that changed since,
    /// apply that config. Clears the service's "not applied yet" mark only when it really
    /// picked the config up.
    pub(super) fn start_or_apply(&self, s: &dyn Service, log: Log) -> Result<()> {
        if s.running(self) {
            if self.dirty().contains(s.id()) {
                log(&format!("Applying new config to {}…", s.name()));
                s.reload(self, log)?;
                self.clear_dirty([s.id()]);
            } else {
                log(&format!("{} is already running", s.name()));
            }
            return Ok(());
        }
        s.start(self, log)?;
        self.clear_dirty([s.id()]);
        Ok(())
    }

    /// Reload the running services whose config changed and forget the marks that need no
    /// restart. Returns true if a service was reloaded.
    pub(super) fn apply_dirty(&self, log: Log) -> Result<bool> {
        let mut report = Report::default();
        let changed = self.dirty();
        let mut touched = false;
        let mut applied: Vec<String> = vec![];
        for s in &self.services {
            if !changed.contains(s.id()) {
                continue;
            }
            if s.running(self) {
                touched = true;
                log(&format!("Applying new config to {}…", s.name()));
                match s.reload(self, log) {
                    Ok(()) => {
                        report.record(s.name(), Step::Applied);
                        applied.push(s.id().into());
                    }
                    Err(e) => {
                        log(&format!("ERROR: {e:#}"));
                        report.failed(s.name(), &e);
                    }
                }
            } else {
                report.record(s.name(), Step::Skipped);
                applied.push(s.id().into()); // it reads the new config when it starts
            }
        }
        // Configs that belong to no service (dashboard, phpMyAdmin, client.cnf) need no
        // restart; a pool's php.ini mark is cleared when that pool (re)starts, or here when
        // the pool isn't running.
        let services: Vec<&str> = self.services.iter().map(|s| s.id()).collect();
        for id in changed.iter().filter(|id| !services.contains(&id.as_str())) {
            match id.strip_prefix("php:") {
                Some(v) if services::extra_pool_running(self, v) => {}
                _ => applied.push(id.clone()),
            }
        }
        self.clear_dirty(applied.iter().map(String::as_str));
        report.finish("Reload")?;
        Ok(touched)
    }

    /// The main php-cgi pool restarts here, not through the generic reload: its ports are
    /// planned again first (a bigger pool must not run into a site's own pool) and the web
    /// config is rendered again with the new ports.
    pub(super) fn restart_main_pool_if_changed(&self, changed: &HashSet<String>, log: Log) -> Result<()> {
        let php = self.svc("php");
        if !php.running(self) {
            return Ok(());
        }
        let resized = services::php_pool_ports(self).len() != usize::from(services::php_children(self));
        if !(resized || changed.contains("php")) {
            return Ok(());
        }
        log("Applying new config to PHP…");
        php.stop(self, log, false)?;
        php_plan_ports(self)?;
        self.generate_with_sites(log)?;
        if php.enabled(self) {
            php.start(self, log)?;
        }
        self.clear_dirty(["php"]);
        Ok(())
    }
}

use super::*;

impl App {
    // ------------------------------------------------------------------ config
    fn prepare_ssl(&self, sites: &mut [Site], log: Log) -> Result<bool> {
        // The CA is limited to the zones the sites live in; widen it first if a site needs that.
        let mut hosts: Vec<String> = vec![];
        for s in sites.iter().filter(|s| s.ssl) {
            hosts.push(s.host.clone());
            hosts.extend(s.aliases.iter().cloned());
        }
        let template = self.hostname_template();
        let suffix = template.split_once("{name}.").map(|(_, rest)| rest.to_string()).unwrap_or_default();
        if ssl::ensure_ca_covers(&self.paths, &hosts, &suffix)? {
            log("The local certificate authority was made again (it only vouches for your local host names). Trust it once more: Tools > Trust the local CA.");
        }
        let mut changed = ssl::ensure_cert(&self.paths, "localhost", &["localhost".into(), "127.0.0.1".into()])?.2;
        for s in sites.iter_mut().filter(|s| s.ssl) {
            let mut names = vec![s.host.clone(), format!("*.{}", s.host)];
            names.extend(s.aliases.iter().cloned());
            let (crt, key, ch) = ssl::ensure_cert(&self.paths, &s.host, &names)?;
            s.cert = fwd(crt);
            s.key = fwd(key);
            changed |= ch;
        }
        Ok(changed)
    }

    pub(super) fn generate_with_sites(&self, log: Log) -> Result<(HashSet<String>, Vec<Site>)> {
        let (mut sites, skipped) = sites::discover_all(self);
        for item in skipped {
            if item.folder == "usr/sites.json" {
                return Err(service_err(item.reason));
            }
            log(&format!("Skipping {}: {}", item.folder, item.reason));
        }
        let ssl_changed = if self.settings.bool("ssl") { self.prepare_ssl(&mut sites, log)? } else { false };
        let mut changed = configs::generate(self, &sites)?;
        if ssl_changed {
            changed.insert("apache".into());
            changed.insert("nginx".into());
        }
        self.mark_dirty(&changed)?;
        Ok((changed, sites))
    }

    /// Render all configs. Returns ids of configs that changed. Takes the operation lock; a
    /// running service picks the change up at the next Reload (it is remembered as not
    /// applied yet, see `mark_dirty`).
    pub fn generate(&self, log: Log) -> Result<HashSet<String>> {
        let _g = self.lock();
        self.generate_locked(log)
    }

    /// `generate` for code that already holds the operation lock (a service's prepare step).
    pub(crate) fn generate_locked(&self, log: Log) -> Result<HashSet<String>> {
        Ok(self.generate_with_sites(log)?.0)
    }

    // ------------------------------------------------------------------ configs not applied yet
    /// Remember configs that changed while their service may be running with the old one.
    /// Reload applies them even when its own generate finds nothing new.
    fn mark_dirty(&self, ids: &HashSet<String>) -> Result<()> {
        if !ids.is_empty() {
            self.update_dirty(|all| all.extend(ids.iter().cloned()))?;
        }
        Ok(())
    }

    fn update_dirty(&self, edit: impl FnOnce(&mut HashSet<String>)) -> Result<()> {
        self.state.update(|data| {
            let mut ids: HashSet<String> = serde_json::from_value(data["config_dirty"].clone()).unwrap_or_default();
            edit(&mut ids);
            let mut list: Vec<_> = ids.into_iter().collect();
            list.sort();
            data["config_dirty"] = json!(list);
            Ok(())
        })
    }

    pub(super) fn dirty(&self) -> HashSet<String> {
        self.state
            .value("config_dirty")
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
            .unwrap_or_default()
    }

    pub(super) fn clear_dirty<'a>(&self, ids: impl IntoIterator<Item = &'a str>) {
        let removing: HashSet<_> = ids.into_iter().collect();
        if !removing.is_empty() {
            if let Err(e) = self.update_dirty(|all| all.retain(|id| !removing.contains(id.as_str()))) {
                self.log_line(&format!("Could not clear applied config flags: {e:#}"));
            }
        }
    }

    /// Everything that must happen before services start or reload. Returns the configs that
    /// changed now or earlier without being applied.
    pub(super) fn prepare(&self, log: Log) -> Result<HashSet<String>> {
        if self.settings.bool("updates.cacert") && !self.paths.ssl.join("cacert.pem").exists() {
            if let Err(e) = updates::update_cacert(self, log) {
                log(&format!("Couldn't download cacert.pem ({e:#}); continuing without it."));
            }
        }
        // devstack's own folder ends up inside quoted paths in every config.
        let root = fwd(&self.paths.root);
        if root.chars().any(|c| c.is_control() || matches!(c, '"' | '$' | ';' | '{' | '}')) {
            return Err(service_err(format!(
                "devstack's folder ({root}) has a character web servers can't take in a path (\" $ ; {{ or }}). Move devstack to a folder without it."
            )));
        }
        php_plan_ports(self)?;
        let needed: Vec<String> =
            services::extra_pools(self, &self.sites()).into_iter().map(|p| p.version.name).collect();
        services::php_plan_pools(self, &needed)?;
        let (_, sites) = self.generate_with_sites(log)?;
        for (host, pin) in services::missing_pins(self, &sites) {
            log(&format!("WARNING: {host} is set to {pin}, which isn't installed; it runs on the main PHP."));
        }
        let names: Vec<String> =
            sites.iter().flat_map(|s| std::iter::once(s.host.clone()).chain(s.aliases.iter().cloned())).collect();
        if let Err(e) = hosts::sync(self, &names, log) {
            log(&format!("WARNING: {e:#}"));
        }
        self.rebuild_links();
        Ok(self.dirty())
    }
}

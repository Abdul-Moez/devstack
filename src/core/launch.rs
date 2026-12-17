//! Per-project startup. Selecting a site never activates its shared tool versions.
use super::*;
use anyhow::{bail, ensure};
use serde::{Deserialize, Serialize};

pub const OPTIONAL: &[&str] = &["mysql", "postgresql", "redis", "memcached", "mongodb", "mailpit"];

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Workspace {
    pub pinned: Vec<String>,
    pub profiles: BTreeMap<String, Vec<String>>,
    pub selected: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ProjectChange {
    Pin(String, bool),
    Profile(String, String),
    Create(String, String, Vec<String>),
    Remove(String),
}

impl Workspace {
    fn change(&mut self, change: ProjectChange) -> Result<()> {
        match change {
            ProjectChange::Pin(name, on) => {
                self.pinned.retain(|n| n != &name);
                if on {
                    self.pinned.insert(0, name);
                }
            }
            ProjectChange::Create(site, name, services) => {
                let name = name.trim();
                ensure!(
                    !name.is_empty() && name.len() <= 50 && !name.chars().any(char::is_control),
                    "Choose a short name for this profile."
                );
                ensure!(
                    !self.profiles.contains_key(name) && !matches!(name, "Automatic" | "Web only" | "Web + MySQL"),
                    "This profile already exists."
                );
                ensure!(services.iter().all(|s| OPTIONAL.contains(&s.as_str())), "Unknown service in profile.");
                self.profiles.insert(name.to_string(), services);
                self.selected.insert(site, name.to_string());
            }
            ProjectChange::Profile(site, profile) => {
                ensure!(
                    matches!(profile.as_str(), "Automatic" | "Web only" | "Web + MySQL")
                        || self.profiles.contains_key(&profile),
                    "This profile no longer exists."
                );
                if profile == "Automatic" {
                    self.selected.remove(&site);
                } else {
                    self.selected.insert(site, profile);
                }
            }
            ProjectChange::Remove(profile) => {
                ensure!(
                    !self.selected.values().any(|p| p == &profile),
                    "Change the projects using this profile before deleting it."
                );
                self.profiles.remove(&profile);
            }
        }
        Ok(())
    }

    pub fn selection(&self, site: &str) -> &str {
        self.selected.get(site).map_or("Automatic", String::as_str)
    }

    pub fn requirements(&self, site: &Site) -> Vec<String> {
        match self.selection(&site.name) {
            "Web only" => vec![],
            "Web + MySQL" => vec!["mysql".into()],
            "Automatic" => {
                // Only inspect local connection hints. Never run or source project files.
                use std::io::Read;
                let mut env = String::new();
                if let Ok(f) = fs::File::open(site.path.join(".env")) {
                    let _ = f.take(65536).read_to_string(&mut env);
                }
                detect(&env, &site.env, site.path.join("wp-config.php").is_file())
            }
            key => self.profiles.get(key).cloned().unwrap_or_default(),
        }
    }
}

fn detect(env: &str, overrides: &[(String, String)], wordpress: bool) -> Vec<String> {
    let mut pairs: HashMap<&str, &str> = env
        .lines()
        .filter_map(|line| line.trim().split_once('='))
        .map(|(k, v)| (k.trim(), v.trim().trim_matches(['"', '\''])))
        .collect();
    for (k, v) in overrides {
        pairs.insert(k, v);
    }
    let get = |key: &str| pairs.get(key).copied().unwrap_or_default();
    let local = |key: &str| matches!(get(key), "" | "localhost" | "127.0.0.1" | "::1");
    let mut ids = vec![];
    if local("DB_HOST") {
        match get("DB_CONNECTION") {
            "mysql" | "mariadb" => ids.push("mysql".into()),
            "" if wordpress => ids.push("mysql".into()),
            "pgsql" | "postgres" | "postgresql" => ids.push("postgresql".into()),
            "mongodb" => ids.push("mongodb".into()),
            _ => {}
        }
    }
    if local("REDIS_HOST")
        && ["CACHE_STORE", "CACHE_DRIVER", "SESSION_DRIVER", "QUEUE_CONNECTION"].iter().any(|k| get(k) == "redis")
    {
        ids.push("redis".into());
    }
    ids
}

impl App {
    pub fn workspace(&self) -> Result<Workspace> {
        Ok(serde_json::from_value(self.settings.get("workspace"))?)
    }

    pub fn change_project(&self, change: ProjectChange) -> Result<()> {
        self.settings.update(|settings| {
            let mut w: Workspace = serde_json::from_value(settings["workspace"].clone())?;
            w.change(change)?;
            for (k, v) in serde_json::to_value(w)?.as_object().unwrap() {
                settings["workspace"][k] = v.clone();
            }
            Ok(())
        })
    }

    pub fn launch_site(&self, name: &str, log: Log) -> Result<String> {
        let _g = self.lock();
        let _selected = crate::util::write_lock(&self.paths.tmp.join("version-switch"))?;
        self.settings.load()?;
        let site = self.sites().into_iter().find(|s| s.name == name).ok_or_else(|| anyhow!("No site named {name}"))?;
        let web = self.web().ok_or_else(|| anyhow!("Choose Apache or Nginx on the Tools page first."))?;
        let workspace = self.workspace()?;
        let deps = workspace.requirements(&site);
        ensure!(web.installed(self), "Install {} or select a different web server.", web.name());
        if let Some(port) = site.proxy {
            ensure!(
                crate::procs::port_open(port),
                "Start the app server for {} on port {port} first. For a Quick app, run run.bat in its folder.",
                site.host
            );
        } else {
            if site.php.is_some() || site.stack().contains(&"PHP") {
                ensure!(self.active("php").is_some(), "Install PHP before opening {}.", site.host);
            }
            if let Some(pin) = &site.php {
                ensure!(
                    self.versions("php").iter().any(|v| v.name == *pin),
                    "Install {pin} or change the web PHP for {}.",
                    site.host
                );
            }
        }
        for sid in &deps {
            ensure!(OPTIONAL.contains(&sid.as_str()), "Unknown profile service {sid}.");
            let s = self.find_svc(sid)?;
            ensure!(s.installed(self), "Install {} or change the startup profile for {}.", s.name(), site.host);
        }
        // Preflight before starting anything. Do not change the user's Start all choices.
        for sid in &deps {
            let s = self.find_svc(sid)?;
            self.start_inner(s.id(), log)?;
            if s.status(self) != "running" || !s.ports(self).iter().all(|p| crate::procs::port_open(*p)) {
                bail!("{} is not ready. See Logs before retrying.", s.name());
            }
        }
        self.start_inner(web.id(), log)?;
        ensure!(
            web.running(self) && crate::procs::port_open(site.web_port),
            "{} is not accepting requests on port {}.",
            web.name(),
            site.web_port
        );
        if site.proxy.is_none() && (site.php.is_some() || site.stack().contains(&"PHP")) {
            let ports = match site.php.as_ref().filter(|pin| self.active("php").is_some_and(|v| v.name != **pin)) {
                Some(pin) => services::extra_pool_ports(self, pin),
                None if self.svc("php").enabled(self) => services::php_pool_ports(self),
                None => return Ok(site.url()),
            };
            ensure!(ports.iter().any(|p| crate::procs::port_open(*p)), "PHP for {} is not ready.", site.host);
        }
        Ok(site.url())
    }

    pub fn record_open(&self, name: &str) -> Result<()> {
        self.state.update(|state| {
            let mut recent = state["recent_projects"].as_array().cloned().unwrap_or_default();
            recent.retain(|v| v.as_str() != Some(name));
            recent.insert(0, json!(name));
            recent.truncate(12);
            state["recent_projects"] = Value::Array(recent);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detection_respects_local_hosts_and_site_overrides() {
        assert_eq!(detect("DB_CONNECTION=pgsql\nCACHE_STORE=redis", &[], false), ["postgresql", "redis"]);
        assert!(detect("DB_CONNECTION=mysql\nDB_HOST=remote.example", &[], false).is_empty());
        assert!(detect("DB_CONNECTION=mysql", &[("DB_CONNECTION".into(), "sqlite".into())], false).is_empty());
        assert_eq!(detect("", &[], true), ["mysql"]);
    }

    #[test]
    fn dotted_site_names_and_shared_profiles_survive_edits() {
        let mut w = Workspace::default();
        w.change(ProjectChange::Create("a.b".into(), "Tools".into(), vec!["redis".into()])).unwrap();
        assert_eq!(w.selection("a.b"), "Tools");
        assert!(w.change(ProjectChange::Remove("Tools".into())).is_err());
        assert!(w.change(ProjectChange::Create("other".into(), "Tools".into(), vec![])).is_err());
        w.change(ProjectChange::Profile("a.b".into(), "Automatic".into())).unwrap();
        w.change(ProjectChange::Remove("Tools".into())).unwrap();
        assert!(w.profiles.is_empty());
    }
}

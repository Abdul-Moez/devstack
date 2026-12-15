//! The window's pages. Each draws from the `Snapshot` (and `Probe`) the background threads
//! build and pushes `Action`s; nothing here reads the disk, lists processes or waits.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Result;
use eframe::egui::{self, Align, Layout, Margin, RichText, Sense, Ui};
use serde_json::{json, Value};

use super::menu::{tool_label, Action, SiteEdit};
use super::theme::{self, icon, Kind, Light, Msg, Tone, LED_ERR, LED_ON, LED_WARN, SMALL, TEXT, TEXT_2, TEXT_3};
use super::{GuiApp, Outcome, Page, Probe, Row, SiteInfo, PREF_KEYS};
use crate::core::App;
use crate::settings::{changed_keys, get_dotted, set_dotted};
use crate::util::{fwd, parse_version, valid_name};

/// "PHP 7.4.33", "MariaDB 11.4.13", "Node.js 20.20.2" for a tool + version folder.
fn version_label(tool: &str, folder: &str) -> String {
    let number = parse_version(folder).unwrap_or_else(|| {
        let digits: String = folder.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
        if digits.is_empty() { folder.to_string() } else { digits }
    });
    let name = match tool {
        "php" => "PHP",
        "mysql" if folder.contains("mariadb") => "MariaDB",
        "mysql" => "MySQL",
        "postgresql" => "PostgreSQL",
        "nodejs" => "Node.js",
        "python" => "Python",
        other => other,
    };
    format!("{name} {number}")
}

fn line_color(line: &str) -> egui::Color32 {
    if line.contains("ERROR") || line.contains("FAILED") {
        LED_ERR
    } else if line.contains("WARNING") {
        LED_WARN
    } else {
        TEXT_2
    }
}

fn uptime(secs: u64) -> String {
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
        _ => format!("{} d {} h", secs / 86_400, secs % 86_400 / 3600),
    }
}

fn when(secs: u64) -> String {
    let t = chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0).map(|t| t.with_timezone(&chrono::Local));
    match t {
        Some(t) if t.date_naive() == chrono::Local::now().date_naive() => format!("today {}", t.format("%H:%M")),
        Some(t) => t.format("%d %b %H:%M").to_string(),
        None => String::new(),
    }
}

/// The folder a site is served from, as short as it can be said ("www/shop/public").
fn served_from(site: &crate::sites::Site) -> String {
    let full = fwd(&site.docroot);
    let project = fwd(&site.path);
    match (full.strip_prefix(&project), project.rsplit('/').next()) {
        (Some(rest), Some(name)) => format!("www/{name}{rest}"),
        _ => full,
    }
}

fn web_name(web: &str) -> &'static str {
    match web {
        "apache" => "Apache",
        "nginx" => "Nginx",
        _ => "the web server",
    }
}

fn group(ui: &mut Ui, title: &str, desc: &str) {
    ui.add_space(14.0);
    theme::hairline(ui);
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(theme::strong(14.0)).color(TEXT));
    if !desc.is_empty() {
        ui.label(theme::small(desc, TEXT_2));
    }
    ui.add_space(4.0);
}

// ------------------------------------------------------------------------- the Sites editor
/// What a save compares: web folder, project versions, own PHP, environment values, and the
/// network port as typed ("" = none).
type SiteFields = (Option<String>, BTreeMap<String, String>, Option<String>, Vec<(String, String)>, String);

/// The open site's settings, not saved yet.
pub(super) struct SiteDraft {
    pub name: String,
    host: String,
    path: PathBuf,
    proxy: bool,
    docroot: Option<String>,
    versions: BTreeMap<String, String>,
    php: Option<String>,
    env: Vec<(String, String)>,
    /// The network port as typed ("" = none).
    port: String,
    original: SiteFields,
    candidates: Vec<String>,
    has_public: bool,
    error: Option<String>,
}

impl SiteDraft {
    /// Reads the project's folders once (for the web folder list): called when a site is
    /// opened or saved, not per frame.
    pub fn new(s: &SiteInfo) -> Self {
        let site = &s.site;
        let mut candidates = crate::sites::docroot_candidates(&site.path, 12);
        if let Some(d) = site.docroot_rel.as_ref().filter(|d| d.as_str() != "." && !candidates.contains(*d)) {
            candidates.insert(0, d.clone());
        }
        SiteDraft {
            name: site.name.clone(),
            host: site.host.clone(),
            path: site.path.clone(),
            proxy: site.proxy.is_some(),
            docroot: site.docroot_rel.clone(),
            versions: site.versions.clone(),
            php: site.php.clone(),
            env: site.env.clone(),
            port: site.port.map(|p| p.to_string()).unwrap_or_default(),
            original: Self::fields_of(site),
            candidates,
            has_public: s.has_public,
            error: None,
        }
    }

    /// Take the saved values from a fresh snapshot, keeping the folder list (no disk reads).
    pub fn refresh_from(&mut self, s: &SiteInfo) {
        let site = &s.site;
        self.host = site.host.clone();
        self.path = site.path.clone();
        self.proxy = site.proxy.is_some();
        self.docroot = site.docroot_rel.clone();
        self.versions = site.versions.clone();
        self.php = site.php.clone();
        self.env = site.env.clone();
        self.port = site.port.map(|p| p.to_string()).unwrap_or_default();
        self.original = Self::fields_of(site);
        self.has_public = s.has_public;
        if let Some(d) = site.docroot_rel.as_ref().filter(|d| d.as_str() != "." && !self.candidates.contains(*d)) {
            self.candidates.insert(0, d.clone());
        }
    }

    fn fields_of(site: &crate::sites::Site) -> SiteFields {
        (site.docroot_rel.clone(), site.versions.clone(), site.php.clone(), site.env.clone(), site.port.map(|p| p.to_string()).unwrap_or_default())
    }

    pub fn dirty(&self) -> bool {
        (&self.docroot, &self.versions, &self.php, &self.env, self.port.trim())
            != (&self.original.0, &self.original.1, &self.original.2, &self.original.3, self.original.4.as_str())
    }

    /// The network port typed, if it is a number.
    fn port_value(&self) -> Option<u16> {
        self.port.trim().parse().ok()
    }

    /// Why the typed network port can't be used (`reserved` = devstack's own ports, `taken` =
    /// other sites' network ports with their host), or None.
    fn port_problem(&self, reserved: &[u16], taken: &[(u16, String)]) -> Option<String> {
        let t = self.port.trim();
        if t.is_empty() {
            return None;
        }
        let Some(p) = t.parse::<u16>().ok().filter(|p| *p >= 1024) else {
            return Some("Use a port from 1024 to 65535, or leave it empty.".into());
        };
        if reserved.contains(&p) {
            return Some(format!("{p} is one of devstack's own ports (Settings > Ports)."));
        }
        taken.iter().find(|(port, _)| *port == p).map(|(_, host)| format!("{p} is already the network port of {host}."))
    }

    fn env_problem(&self) -> Option<String> {
        crate::sites::env_problem(&self.env.iter().filter(|(k, v)| !(k.is_empty() && v.is_empty())).cloned().collect::<Vec<_>>())
    }

    fn edit(&self) -> SiteEdit {
        SiteEdit {
            name: self.name.clone(),
            docroot: self.docroot.clone(),
            versions: self.versions.clone(),
            php: self.php.clone(),
            env: self.env.iter().filter(|(k, v)| !(k.is_empty() && v.is_empty())).cloned().collect(),
            port: self.port_value(),
        }
    }

    /// A folder picked in the folder dialog: it has to be inside the project.
    fn pick(&mut self, picked: &Path) {
        let base = self.path.to_string_lossy().into_owned();
        let full = picked.to_string_lossy().into_owned();
        // Windows paths don't care about case, and the dialog may spell the drive differently.
        let inside = full.len() >= base.len()
            && full.is_char_boundary(base.len())
            && full[..base.len()].eq_ignore_ascii_case(&base)
            && full[base.len()..].chars().next().is_none_or(|c| c == '\\' || c == '/');
        if !inside {
            self.error = Some("Choose a folder inside the project.".into());
            return;
        }
        let rel = full[base.len()..].trim_matches(['\\', '/']).replace('\\', "/");
        if rel.is_empty() {
            self.docroot = if self.has_public { Some(".".into()) } else { None };
            self.error = None;
            return;
        }
        match crate::sites::clean_docroot(&rel) {
            Some(clean) => {
                if !self.candidates.contains(&clean) {
                    self.candidates.push(clean.clone());
                }
                self.docroot = Some(clean);
                self.error = None;
            }
            None => self.error = Some("That folder's name can't be used for a web folder.".into()),
        }
    }
}

fn recipe_hint(r: &crate::quickapp::Recipe) -> String {
    match r.kind.as_str() {
        "blank" => "An empty folder with an index.php".into(),
        "zip" if r.wordpress => "Latest WordPress, wp-config.php filled in".into(),
        "zip" => "Downloads and unpacks a starter".into(),
        "composer" => format!("composer create-project {}", r.package.as_deref().unwrap_or("")),
        "command" => r.command.clone().unwrap_or_default().replace("{name}", "<name>"),
        "python" => format!("A virtualenv with {}, and a dev server behind https://name.test", r.pip.join(", ")),
        other => other.to_string(),
    }
}

/// Tools a recipe needs, as (tool, label).
fn recipe_needs(r: &crate::quickapp::Recipe) -> &'static [(&'static str, &'static str)] {
    match r.kind.as_str() {
        "composer" | "command" => &[("php", "PHP"), ("composer", "Composer")],
        "python" => &[("python", "Python")],
        _ => &[],
    }
}

impl GuiApp {
    // ------------------------------------------------------------------ Overview
    pub(super) fn page_overview(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let snap = &self.snap;
        let installed: Vec<&Row> = snap.rows.iter().filter(|r| r.installed && r.id != "php").collect();
        theme::page_header(ui, "Overview", "", |ui| {
            if installed.is_empty() {
                return;
            }
            let current = snap.project.clone().unwrap_or_else(|| "Default versions".into());
            ui.add_enabled_ui(!busy, |ui| {
                egui::ComboBox::from_id_salt("project").selected_text(&current).width(220.0).truncate().show_ui(ui, |ui| {
                    if ui.selectable_label(snap.project.is_none(), "Default versions").clicked() && snap.project.is_some() {
                        actions.push(Action::Project(None));
                    }
                    for s in &snap.sites {
                        let name = &s.site.name;
                        let is = snap.project.as_deref() == Some(name.as_str());
                        let label = if s.site.versions.is_empty() { format!("{name} (default versions)") } else { name.clone() };
                        if ui.selectable_label(is, label).clicked() && !is {
                            actions.push(Action::Project(Some(name.clone())));
                        }
                    }
                });
            });
            ui.label(theme::muted("Versions from"));
        });

        if installed.is_empty() {
            let installing = self.jobs.is_pending("usualset");
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::empty_state(
                    ui,
                    "Nothing is installed yet",
                    "devstack downloads the programs you pick into its own folder. The usual set for PHP work is PHP 8.4, Apache, MySQL 8.4, Mailpit, Composer and phpMyAdmin.",
                    |ui| {
                        theme::centered_row(ui, 520.0, |ui| {
                            let label = if installing { "Installing…" } else { "Install the usual set" };
                            if theme::button(ui, Kind::Primary, Some(icon::DOWNLOAD), label, !installing).clicked() {
                                actions.push(Action::InstallUsualSet);
                            }
                            if theme::button(ui, Kind::Secondary, None, "Choose myself", true).clicked() {
                                actions.push(Action::Page("install".into()));
                            }
                            if theme::button(ui, Kind::Ghost, None, "I already have Laragon", true).clicked() {
                                actions.push(Action::Page("settings:laragon".into()));
                            }
                        });
                    },
                );
            });
            self.activity(ui, actions);
            return;
        }

        for (id, p) in &self.problems {
            let title = match &p.port {
                Some((port, owner)) => format!("{} couldn't start: port {port} is in use by {owner}", p.name),
                None => format!("{} couldn't start", p.name),
            };
            let detail = if p.port.is_some() {
                "Quit that program, or give this service another port. Everything else started.".to_string()
            } else {
                p.message.lines().skip(1).find(|l| !l.trim().is_empty()).map_or_else(|| p.message.clone(), str::to_string)
            };
            theme::banner(ui, &title, &detail, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::PLAY), "Try again", !busy).clicked() {
                    actions.push(Action::ToggleService(id.clone()));
                }
                if p.port.is_some() {
                    if theme::button_sm(ui, Kind::Secondary, None, "Change the port", true).clicked() {
                        actions.push(Action::Page("settings:ports".into()));
                    }
                } else if theme::button_sm(ui, Kind::Secondary, None, "Open the log", true).clicked() {
                    actions.push(Action::Page("logs".into()));
                }
            });
        }

        let web = snap.web.clone();
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let w = ui.available_width() - 32.0;
            let cols: [f32; 6] = [0.22, 0.20, 0.16, 0.19, 0.11, 0.12].map(|f| (w * f).floor());
            egui::Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, h) in ["Service", "Version", "Port", "Status", "In Start all", ""].into_iter().enumerate() {
                        theme::cell(ui, cols[i], 34.0, |ui| {
                            if i == 0 {
                                ui.add_space(26.0);
                            }
                            ui.label(RichText::new(h).size(12.0).color(TEXT_3));
                        });
                    }
                });
            });
            for r in &installed {
                theme::hairline(ui);
                let problem = self.problems.contains_key(&r.id);
                let frame = egui::Frame::new().inner_margin(Margin::symmetric(16, 0)).fill(if problem { theme::ERR_WASH } else { egui::Color32::TRANSPARENT });
                frame.show(ui, |ui| self.service_row(ui, r, &cols, problem, busy, &web, actions));
                // PHP under the chosen web server: the main PHP, then each extra pool.
                if r.id == web && (r.id == "apache" || r.id == "nginx") {
                    self.php_rows(ui, r, &cols, actions);
                }
            }
            let missing: Vec<&str> = snap.rows.iter().filter(|r| !r.installed && r.id != "php").map(|r| r.name.as_str()).collect();
            if !missing.is_empty() {
                theme::hairline(ui);
                theme::row_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::small(format!("Not installed: {}.", missing.join(", ")), TEXT_2));
                        if theme::link(ui, "Install…", SMALL).clicked() {
                            actions.push(Action::Page("install".into()));
                        }
                    });
                });
            }
        });
        for (host, pin) in &snap.missing_pins {
            ui.add_space(8.0);
            ui.label(theme::small(format!("{host} is set to {pin}, which isn't installed; it runs on the main PHP."), LED_WARN));
        }
        self.activity(ui, actions);
    }

    #[allow(clippy::too_many_arguments)]
    fn service_row(&self, ui: &mut Ui, r: &Row, cols: &[f32; 6], problem: bool, busy: bool, web: &str, actions: &mut Vec<Action>) {
        let h = 50.0;
        let other_web = (r.id == "apache" || r.id == "nginx") && r.id != web;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            theme::cell(ui, cols[0], h, |ui| {
                let light = if problem {
                    Light::Err
                } else {
                    match r.status.as_str() {
                        "running" => Light::On,
                        "degraded" => Light::Warn,
                        _ => Light::Off,
                    }
                };
                theme::light(ui, light);
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add_space(if other_web || r.id == web { 7.0 } else { 15.0 });
                    ui.label(RichText::new(&r.name).font(theme::strong(14.0)).color(TEXT));
                    if r.id == web {
                        ui.label(RichText::new("Web server").size(12.0).color(TEXT_3));
                    } else if other_web {
                        ui.label(RichText::new("Not the web server").size(12.0).color(TEXT_3));
                    }
                });
            });
            theme::cell(ui, cols[1], h, |ui| {
                if r.overridden {
                    ui.label(RichText::new(r.active.clone().unwrap_or_default()).font(theme::mono(SMALL)).color(TEXT_2));
                    ui.add_space(6.0);
                    theme::tag(ui, "project", Tone::Neutral)
                        .on_hover_text("Set by the chosen project. Change it on the Sites page, or choose Default versions.");
                } else if r.versions.len() > 1 {
                    let current = r.active.clone().unwrap_or_default();
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt(("version", &r.id)).selected_text(&current).width(cols[1] - 16.0).truncate().show_ui(ui, |ui| {
                            for v in &r.versions {
                                let text = if r.laragon.contains(v) { format!("{v}  (Laragon)") } else { v.clone() };
                                if ui.selectable_label(*v == current, text).clicked() && *v != current {
                                    actions.push(Action::Version(r.tool.clone(), v.clone()));
                                }
                            }
                        });
                    });
                } else {
                    theme::cut_text(ui, &r.active.clone().unwrap_or_default(), theme::mono(SMALL), TEXT_2, cols[1] - 12.0);
                }
            });
            theme::cell(ui, cols[2], h, |ui| {
                theme::cut_text(ui, &r.ports, theme::mono(SMALL), TEXT_2, cols[2] - 12.0);
            });
            theme::cell(ui, cols[3], h, |ui| {
                if problem {
                    ui.label(RichText::new("Couldn't start").color(LED_ERR));
                } else {
                    match r.status.as_str() {
                        "running" => {
                            ui.label(RichText::new("Running").color(LED_ON));
                            if let Some(u) = r.uptime {
                                ui.label(RichText::new(format!("  · {}", uptime(u))).size(SMALL).color(TEXT_3));
                            }
                        }
                        "degraded" => {
                            ui.label(RichText::new("Partly running").color(LED_WARN));
                        }
                        _ => {
                            ui.label(RichText::new("Stopped").color(TEXT_2));
                        }
                    }
                }
            });
            theme::cell(ui, cols[4], h, |ui| {
                if other_web {
                    ui.label(theme::small("n/a", TEXT_3)).on_hover_text("Choose the web server on the Tools page");
                } else if theme::toggle(ui, r.enabled, !busy).on_hover_text(format!("Start {} with Start all", r.name)).clicked() {
                    actions.push(Action::Enable(r.id.clone(), !r.enabled));
                }
            });
            theme::cell(ui, cols[5], h, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if other_web {
                        if theme::button_sm(ui, Kind::Ghost, None, "Switch to it", true).clicked() {
                            actions.push(Action::Page("tools".into()));
                        }
                        return;
                    }
                    let up = r.up();
                    let (glyph, label) = if up { (icon::STOP, "Stop") } else { (icon::PLAY, "Start") };
                    let resp = theme::button_sm(ui, Kind::Secondary, Some(glyph), label, (up || r.enabled) && !busy);
                    if !up && !r.enabled {
                        resp.on_hover_text("Turn on “In Start all” first, or choose it as the web server on Tools");
                    } else if resp.clicked() {
                        actions.push(Action::ToggleService(r.id.clone()));
                    }
                });
            });
        });
    }

    /// The PHP rows under the web server: the main PHP, then each extra pool.
    fn php_rows(&self, ui: &mut Ui, web: &Row, cols: &[f32; 6], actions: &mut Vec<Action>) {
        let snap = &self.snap;
        let Some(main) = snap.main_php() else { return };
        let php_row = snap.row("php");
        let in_apache = web.id == "apache" && main.thread_safe;
        let main_up = if in_apache { web.status == "running" } else { php_row.is_some_and(Row::up) };
        let main_desc = if in_apache {
            format!("Main, inside {}", web.name)
        } else {
            let n = php_row.map_or(0, |r| r.ports.split('–').count());
            if n > 0 { "Main, pool of php-cgi processes".to_string() } else { "Main".to_string() }
        };
        let ports = if in_apache { "with Apache".to_string() } else { php_row.map(|r| r.ports.clone()).unwrap_or_default() };
        let mut rows: Vec<(String, String, String, String, bool, Option<String>)> =
            vec![(format!("PHP {}", main.number), main_desc, main.version.clone(), ports, main_up, None)];
        for p in &snap.pools {
            rows.push((
                format!("PHP {}", p.number),
                format!("Own pool for {}", p.sites.join(", ")),
                p.version.clone(),
                crate::services::port_range(&p.ports),
                p.running,
                Some(p.version.clone()),
            ));
        }
        for (name, desc, folder, ports, up, pool) in rows {
            theme::hairline(ui);
            egui::Frame::new().inner_margin(Margin { left: 36, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let h = 42.0;
                    theme::cell(ui, cols[0] - 20.0, h, |ui| {
                        theme::light(ui, if up { Light::On } else { Light::Off });
                        ui.add_space(10.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            ui.add_space(3.0);
                            ui.label(RichText::new(&name).color(TEXT));
                            theme::cut_text(ui, &desc, theme::body(12.0), TEXT_3, cols[0] - 60.0);
                        });
                    });
                    theme::cell(ui, cols[1], h, |ui| {
                        theme::cut_text(ui, &folder, theme::mono(SMALL), TEXT_2, cols[1] - 12.0);
                    });
                    theme::cell(ui, cols[2], h, |ui| {
                        theme::cut_text(ui, &ports, theme::mono(SMALL), TEXT_2, cols[2] - 12.0);
                    });
                    theme::cell(ui, cols[3], h, |ui| {
                        if up {
                            ui.label(RichText::new("Running").color(LED_ON));
                        } else {
                            ui.label(RichText::new("Stopped").color(TEXT_2));
                        }
                    });
                    theme::cell(ui, cols[4], h, |ui| {
                        ui.label(theme::small(format!("With {}", web.name), TEXT_3))
                            .on_hover_text("Runs while the web server runs (and, for an own pool, while a site uses this version)");
                    });
                    theme::cell(ui, cols[5], h, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &pool {
                            Some(v) => {
                                if theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", up && !self.busy()).clicked() {
                                    actions.push(Action::RestartPool(v.clone()));
                                }
                            }
                            None => {
                                if theme::button_sm(ui, Kind::Ghost, None, "Change", true).clicked() {
                                    actions.push(Action::Page("php".into()));
                                }
                            }
                        });
                    });
                });
            });
        }
    }

    fn activity(&self, ui: &mut Ui, actions: &mut Vec<Action>) {
        ui.add_space(24.0);
        theme::sides(
            ui,
            |ui| {
                ui.label(RichText::new("Activity").font(theme::strong(15.0)).color(TEXT));
            },
            |ui| {
                if theme::link(ui, "All logs", 13.0).clicked() {
                    actions.push(Action::Page("logs".into()));
                }
            },
        );
        ui.add_space(4.0);
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::row_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.log.is_empty() {
                    ui.label(theme::faint("Starts, stops and installs show up here."));
                } else {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for line in self.log.iter().skip(self.log.len().saturating_sub(6)) {
                        ui.add(egui::Label::new(RichText::new(line).font(theme::mono(SMALL)).color(line_color(line))).wrap());
                    }
                }
            });
        });
    }

    // ------------------------------------------------------------------ Sites
    pub(super) fn page_sites(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let page = ui.max_rect();
        let scheme = if self.snap.ssl_on { "https" } else { "http" };
        let example = self.snap.template.replace("{name}", "name");
        let dirty = self.draft.as_ref().is_some_and(SiteDraft::dirty);
        let mut filter = std::mem::take(&mut self.site_filter);
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::page_header(ui, "Sites", &format!("Every folder in www opens at {scheme}://{example}"), |ui| {
                if theme::button(ui, if dirty { Kind::Secondary } else { Kind::Primary }, Some(icon::ADD), "New project", true).clicked() {
                    actions.push(Action::Page("new".into()));
                }
                if theme::button(ui, Kind::Secondary, Some(icon::FOLDER), "Open www", true).clicked() {
                    actions.push(Action::OpenPath(self.snap.www.clone()));
                }
                theme::field(ui, &mut filter, 180.0, "Filter sites", false, false);
            });
        });
        self.site_filter = filter;

        if self.snap.sites.is_empty() && self.snap.skipped.is_empty() {
            egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
                theme::sheet().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::empty_state(
                        ui,
                        "No projects in www yet",
                        &format!("Create one with New project, or put a folder in {}.", self.snap.www.display()),
                        |ui| {
                            theme::centered_row(ui, 280.0, |ui| {
                                if theme::button(ui, Kind::Secondary, Some(icon::ADD), "New project", true).clicked() {
                                    actions.push(Action::Page("new".into()));
                                }
                                if theme::button(ui, Kind::Secondary, Some(icon::FOLDER), "Open www", true).clicked() {
                                    actions.push(Action::OpenPath(self.snap.www.clone()));
                                }
                            });
                        },
                    );
                });
            });
            return;
        }
        if self.selected.is_none() {
            if let Some(first) = self.snap.sites.first().map(|s| s.site.name.clone()) {
                self.select_site(&first);
            }
        }

        let mut avail = ui.available_rect_before_wrap();
        avail.max.x = page.max.x; // the page's own width, whatever the header asked for
        let footer = 44.0;
        let h = (avail.height() - footer).max(200.0);
        // The list gets 330 px, less in a narrow window so the details keep at least 400.
        let list_w = (avail.width() - 16.0 - 16.0 - 400.0).clamp(240.0, 330.0);
        let left = egui::Rect::from_min_size(avail.min, egui::vec2(list_w, h));
        let right = egui::Rect::from_min_max(egui::pos2(avail.min.x + list_w + 16.0, avail.min.y), egui::pos2(avail.max.x - 16.0, avail.min.y + h));

        let mut clicked: Option<String> = None;
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(left));
        theme::sheet().show(&mut lui, |ui| {
            ui.set_min_size(left.size() - egui::vec2(2.0, 2.0));
            ui.set_max_size(left.size() - egui::vec2(2.0, 2.0));
            egui::ScrollArea::vertical().id_salt("site-list").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let f = self.site_filter.trim().to_lowercase();
                let list: Vec<&SiteInfo> =
                    self.snap.sites.iter().filter(|s| f.is_empty() || s.site.name.to_lowercase().contains(&f) || s.site.host.contains(&f)).collect();
                if list.is_empty() && !f.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(RichText::new(format!("No site matches “{}”", self.site_filter.trim())).font(theme::strong(14.0)).color(TEXT));
                        ui.label(theme::small("Folder names and host names are searched.", TEXT_2));
                    });
                }
                for s in list {
                    if self.site_list_row(ui, s) {
                        clicked = Some(s.site.name.clone());
                    }
                }
                if !self.snap.skipped.is_empty() {
                    ui.add_space(8.0);
                    egui::Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                        let n = self.snap.skipped.len();
                        let text = if n == 1 { "1 folder is not served".to_string() } else { format!("{n} folders are not served") };
                        let label = if self.show_skipped { "Hide" } else { "Why?" };
                        ui.horizontal(|ui| {
                            ui.label(theme::small(text, LED_WARN));
                            if theme::link(ui, label, SMALL).clicked() {
                                self.show_skipped = !self.show_skipped;
                            }
                        });
                        if self.show_skipped {
                            for k in &self.snap.skipped {
                                ui.label(theme::small(format!("{}: {}", k.folder, k.reason), TEXT_2));
                            }
                        }
                    });
                }
            });
        });
        if let Some(name) = clicked {
            self.select_site(&name);
        }

        let mut rui = ui.new_child(egui::UiBuilder::new().max_rect(right));
        rui.set_clip_rect(right.expand(1.0).intersect(ui.clip_rect()));
        theme::sheet().show(&mut rui, |ui| {
            ui.set_min_size(right.size() - egui::vec2(2.0, 2.0));
            ui.set_max_size(right.size() - egui::vec2(2.0, 2.0));
            let inner_w = right.width() - 2.0 - 40.0;
            egui::ScrollArea::vertical().id_salt("site-detail").auto_shrink([false, false]).show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin::same(20)).show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);
                    self.site_detail(ui, actions);
                });
            });
        });
        ui.advance_cursor_after_rect(egui::Rect::from_min_size(avail.min, egui::vec2(avail.width(), h)));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(theme::faint("Aliases, another host name and HTTPS per site are set in usr/sites.json."));
            if theme::link(ui, "Edit it", 13.0).clicked() {
                actions.push(Action::Edit(self.app().paths.usr.join("sites.json")));
            }
        });
    }

    /// One row of the site list. Returns true when clicked.
    fn site_list_row(&self, ui: &mut Ui, s: &SiteInfo) -> bool {
        let selected = self.selected.as_deref() == Some(s.site.name.as_str());
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), Sense::click());
        theme::paint_row_bg(ui, rect, selected, resp.hovered());
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, theme::LINE));
        // Lit when the web server runs and, for a site with its own PHP, its pool does too.
        let pool_down = s.site.php.as_ref().is_some_and(|pin| self.snap.pools.iter().any(|p| &p.version == pin && !p.running));
        let served = self.snap.web_up() && !pool_down;
        theme::paint_light(ui, egui::pos2(rect.left() + 18.0, rect.center().y), if served { Light::On } else { Light::Off });
        // Tags on the right first, so the text can be cut before them.
        let mut x = rect.right() - 12.0;
        let shared = self.snap.sharing.as_ref().is_some_and(|r| r.site.as_deref() == Some(s.site.name.as_str()));
        if shared {
            x -= theme::paint_tag(ui, egui::pos2(x, rect.center().y), "Shared", Tone::Run) + 6.0;
        }
        if !s.site.versions.is_empty() {
            x -= theme::paint_tag(ui, egui::pos2(x, rect.center().y), "Has versions", Tone::Neutral) + 6.0;
        }
        let text_rect = egui::Rect::from_min_max(egui::pos2(rect.left() + 34.0, rect.top()), egui::pos2(x - 4.0, rect.bottom()));
        let painter = ui.painter().with_clip_rect(text_rect);
        painter.text(egui::pos2(text_rect.left(), rect.top() + 18.0), egui::Align2::LEFT_CENTER, &s.site.host, theme::strong(14.0), TEXT);
        let php = match (&s.site.php, self.snap.main_php()) {
            (Some(p), _) => format!("PHP {} · own", parse_version(p).unwrap_or_else(|| p.clone())),
            (None, Some(m)) if s.site.proxy.is_none() => format!("PHP {}", m.number),
            _ => String::new(),
        };
        let mut second: Vec<String> = vec![];
        if let Some(port) = s.site.proxy {
            second.push(format!("App server on port {port}"));
        } else if !php.is_empty() {
            second.push(php);
        }
        second.extend(s.stack.iter().filter(|t| **t != "PHP").map(|t| t.to_string()));
        if !s.site.env.is_empty() {
            second.push(format!("{} environment value{}", s.site.env.len(), if s.site.env.len() == 1 { "" } else { "s" }));
        }
        painter.text(egui::pos2(text_rect.left(), rect.top() + 38.0), egui::Align2::LEFT_CENTER, second.join(" · "), theme::body(SMALL), TEXT_2);
        resp.on_hover_text(s.site.url()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
    }

    fn site_detail(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(info) = self.selected.as_ref().and_then(|n| self.snap.sites.iter().find(|s| &s.site.name == n)).cloned() else {
            ui.label(theme::muted("Choose a site on the left."));
            return;
        };
        let site = &info.site;
        let busy = self.busy();
        let shared = self.snap.sharing.clone().filter(|r| r.site.as_deref() == Some(site.name.as_str()));

        theme::sides(
            ui,
            |ui| {
                ui.label(RichText::new(&site.host).font(theme::strong(18.0)).color(TEXT));
                ui.add_space(4.0);
                for t in &info.stack {
                    theme::tag(ui, t, Tone::Neutral);
                }
                if site.ssl {
                    theme::tag(ui, "HTTPS", Tone::Neutral);
                }
                for a in &site.aliases {
                    theme::tag(ui, a, Tone::Neutral);
                }
            },
            |ui| {
                ui.add(egui::Label::new(RichText::new(served_from(site)).font(theme::mono(SMALL)).color(TEXT_3)).truncate())
                    .on_hover_text(fwd(&site.docroot));
            },
        );
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if theme::button_sm(ui, Kind::Secondary, Some(icon::OPEN), "Open", true).on_hover_text(site.url()).clicked() {
                actions.push(Action::OpenUrl(site.url()));
            }
            if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Folder", true).clicked() {
                actions.push(Action::OpenPath(site.path.clone()));
            }
            if theme::button_sm(ui, Kind::Secondary, Some(icon::TERMINAL), "Terminal", true).on_hover_text("A terminal in this project's folder").clicked() {
                actions.push(Action::TerminalIn(site.path.clone()));
            }
            if shared.is_some() {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::STOP), "Stop sharing", true).clicked() {
                    actions.push(Action::StopShare);
                }
            } else if theme::button_sm(ui, Kind::Secondary, Some(icon::SHARE), "Share", true)
                .on_hover_text("A public link through ngrok")
                .clicked()
            {
                actions.push(Action::Share(site.name.clone()));
            }
        });
        if let Some(url) = shared.and_then(|r| r.url) {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(theme::small("Shared at", TEXT_2));
                if theme::link(ui, url.clone(), SMALL).clicked() {
                    actions.push(Action::OpenUrl(url.clone()));
                }
                if theme::button_sm(ui, Kind::Ghost, Some(icon::COPY), "Copy", true).clicked() {
                    ui.ctx().copy_text(url.clone());
                }
            });
        }
        if let Some(port) = site.proxy {
            ui.add_space(6.0);
            ui.label(theme::small(format!("Requests go to an app server on 127.0.0.1:{port} (\"proxy\" in usr/sites.json), so this site has no PHP settings."), TEXT_2));
        }

        let snap = &self.snap;
        let main = snap.main_php().map(|p| (p.version.clone(), p.number.clone()));
        let php_installed: Vec<String> = snap.installed.get("php").map(|(v, _)| v.clone()).unwrap_or_default();
        let lists: Vec<(&str, Vec<String>, String)> = crate::core::PROJECT_TOOLS
            .iter()
            .map(|t| (*t, snap.installed.get(*t).map(|(v, _)| v.clone()).unwrap_or_default(), snap.defaults.get(*t).cloned().unwrap_or_default()))
            .collect();
        let external = snap.external.clone();
        let pools = snap.pools.clone();
        let web = snap.web.clone();
        let web_up = snap.web_up();
        let chosen = snap.project.as_deref() == Some(site.name.as_str());
        let site_children = self.app().settings.u64("php.site_children", 4);
        let reserved = snap.reserved_ports.clone();
        let taken: Vec<(u16, String)> = snap.sites.iter().filter(|s| s.site.name != site.name).filter_map(|s| s.site.port.map(|p| (p, s.site.host.clone()))).collect();
        let lan_ip = snap.lan_ip.clone();
        let lan_on = snap.lan_on;
        let env_help = &mut self.env_help;
        let Some(draft) = self.draft.as_mut().filter(|d| d.name == site.name) else { return };
        let mut pick = false;

        // --- web folder
        group(ui, "Web folder", "The folder the site is served from: the one that holds index.php");
        let auto_text = format!("Automatic ({})", if draft.has_public { "public" } else { "the project folder" });
        let current = match draft.docroot.as_deref() {
            None => auto_text.clone(),
            Some(".") => "The project folder".to_string(),
            Some(d) => d.to_string(),
        };
        ui.horizontal(|ui| {
            let candidates = draft.candidates.clone();
            let has_public = draft.has_public;
            egui::ComboBox::from_id_salt("site-docroot").selected_text(&current).width((ui.available_width() - 110.0).clamp(160.0, 280.0)).truncate().show_ui(ui, |ui| {
                if ui.selectable_label(draft.docroot.is_none(), &auto_text).clicked() {
                    draft.docroot = None;
                }
                if has_public && ui.selectable_label(draft.docroot.as_deref() == Some("."), "The project folder").clicked() {
                    draft.docroot = Some(".".into());
                }
                for c in &candidates {
                    if ui.selectable_label(draft.docroot.as_ref() == Some(c), c).clicked() {
                        draft.docroot = Some(c.clone());
                    }
                }
            });
            if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Choose…", true).clicked() {
                pick = true;
            }
        });
        if let Some(e) = &draft.error {
            ui.label(theme::small(e, LED_ERR));
        }
        if let (Some(folder), None) = (&info.hint, &draft.docroot) {
            ui.horizontal_wrapped(|ui| {
                ui.label(theme::small(format!("No index file here, but there is one in {folder}."), LED_WARN));
                if theme::link(ui, "Serve that folder", SMALL).clicked() {
                    draft.docroot = Some(folder.clone());
                }
            });
        }

        if !draft.proxy {
            // --- PHP for this site
            group(ui, "PHP for this site", "A site with its own PHP runs next to the others in its own php-cgi pool. Switching the main version or a project leaves it alone.");
            let follow = format!("Follow the main PHP ({})", main.as_ref().map(|m| m.0.as_str()).unwrap_or("none installed"));
            let current = draft.php.clone().unwrap_or_else(|| follow.clone());
            egui::ComboBox::from_id_salt("site-php").selected_text(&current).width((ui.available_width() - 110.0).clamp(160.0, 280.0)).truncate().show_ui(ui, |ui| {
                if ui.selectable_label(draft.php.is_none(), &follow).clicked() {
                    draft.php = None;
                }
                for v in &php_installed {
                    let text = if external.contains(v) { format!("{v}  (Laragon)") } else { v.clone() };
                    if ui.selectable_label(draft.php.as_ref() == Some(v), text).clicked() {
                        draft.php = Some(v.clone());
                    }
                }
            });
            if let Some(pin) = draft.php.clone() {
                let number = parse_version(&pin).unwrap_or_else(|| pin.clone());
                if !php_installed.contains(&pin) {
                    ui.label(theme::small(format!("{pin} isn't installed, so the site runs on the main PHP. Install it, or choose another version."), LED_WARN));
                } else if main.as_ref().is_some_and(|m| m.0 == pin) {
                    ui.label(theme::small(format!("{pin} is the main PHP right now, so no extra pool is needed. If the main PHP changes, this site keeps {pin}."), TEXT_2));
                } else if let Some(p) = pools.iter().find(|p| p.version == pin) {
                    let others: Vec<&String> = p.sites.iter().filter(|h| **h != draft.host).collect();
                    let also = if others.is_empty() { String::new() } else { format!(", also used by {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")) };
                    let state = if p.running { "" } else if web_up { " It isn't running: press Reload." } else { " It starts with the web server." };
                    ui.label(theme::small(
                        format!("Runs in a pool of {} php-cgi processes (ports {}{also}), with PHP {number}'s own php.ini and extensions.{state}", p.ports.len(), crate::services::port_range(&p.ports)),
                        TEXT_2,
                    ));
                } else {
                    ui.label(theme::small(format!("Saving starts a pool of {site_children} php-cgi processes for PHP {number}, with its own php.ini and extensions."), TEXT_2));
                }
                if info.htaccess_php {
                    ui.label(theme::small(
                        "This site's .htaccess has php_value or php_flag lines. They only work with PHP inside Apache, and can stop the site with its own PHP: move them to a .user.ini file.",
                        LED_WARN,
                    ));
                }
                ui.label(theme::small(format!("Applies to {}; http://localhost/{}/ uses the main PHP.", draft.host, draft.name), TEXT_3));
            }

            // --- environment
            ui.add_space(14.0);
            theme::hairline(ui);
            ui.add_space(14.0);
            theme::sides(
                ui,
                |ui| {
                    ui.label(RichText::new("Environment").font(theme::strong(14.0)).color(TEXT));
                },
                |ui| {
                    if theme::link(ui, if *env_help { "Hide the explanation" } else { "What is this?" }, SMALL).clicked() {
                        *env_help = !*env_help;
                    }
                },
            );
            ui.label(theme::small("Named values this site's code can read. Most sites don't need any.", TEXT_2));
            if *env_help {
                ui.add_space(6.0);
                theme::note_box().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (title, text) in [
                        ("What it does.", "Gives this site a few named values, like little notes, that its code can read. Only this site gets them. Nothing in the project folder changes."),
                        ("Why it's here.", "Some apps change what they do based on such a note. The usual case is a Laravel project with two settings files: .env for normal work and, for example, .env.maktaba for another setup. The note APP_ENV tells Laravel which one to read, so you switch setups without editing any file. With one .env, leave this empty."),
                        ("How it works.", "Each time a page of this site loads, devstack hands these values to PHP along with the request. The code reads them with getenv('APP_ENV'). Saving reloads the web server; the next page load sees the change."),
                        ("One catch.", "Two Laravel sites that both run inside Apache on the main PHP can read each other's .env values under load. Run php artisan config:cache in them, or give one of them its own PHP above."),
                    ] {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(RichText::new(title).font(theme::strong(13.0)).color(TEXT));
                            ui.label(RichText::new(text).size(13.0).color(TEXT_2));
                        });
                        ui.add_space(4.0);
                    }
                    ui.label(theme::small(".env.example is only a template that comes with the code; Laravel never reads it.", TEXT_2));
                });
            }
            ui.add_space(4.0);
            let mut remove = None;
            for (i, (k, v)) in draft.env.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    theme::field(ui, k, 170.0, "NAME", false, true);
                    ui.label(RichText::new("=").font(theme::mono(SMALL)).color(TEXT_3));
                    theme::field(ui, v, 200.0, "value", false, true);
                    if theme::button_sm(ui, Kind::Ghost, Some(icon::CLOSE), "", true).on_hover_text(format!("Remove {k}")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                draft.env.remove(i);
            }
            if draft.env.is_empty() {
                ui.label(theme::small("None.", TEXT_3));
            }
            if let Some(p) = draft.env_problem() {
                ui.label(theme::small(p, LED_ERR));
            }
            // What Laravel will do with APP_ENV (from file names only, never their contents).
            let app_env = draft.env.iter().find(|(k, _)| k == "APP_ENV").map(|(_, v)| v.clone());
            match app_env {
                Some(v) if !v.is_empty() && info.env_files.contains(&v) => {
                    ui.label(theme::small(format!("Laravel will read .env.{v} instead of .env."), TEXT_2));
                }
                Some(v) if !v.is_empty() => {
                    ui.label(theme::small(format!("This project has no .env.{v}, so Laravel will still read .env."), LED_WARN));
                }
                _ => {
                    if let Some(extra) = info.env_files.first() {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(theme::small(format!("This project also has .env.{extra}. To make Laravel read it instead of .env, add APP_ENV = {extra}."), TEXT_2));
                            if theme::link(ui, "Add it", SMALL).clicked() {
                                draft.env.retain(|(k, _)| k != "APP_ENV");
                                draft.env.push(("APP_ENV".into(), extra.clone()));
                            }
                        });
                    }
                }
            }
            ui.add_space(6.0);
            if theme::button_sm(ui, Kind::Secondary, Some(icon::ADD), "Add a value", true).clicked() {
                draft.env.push((String::new(), String::new()));
            }
        }

        // --- network port
        group(
            ui,
            "Network port",
            "Also serve this site on a port of its own, so other devices on your network can open it by this computer's IP address. It runs on the same PHP and values as here. Leave empty for none.",
        );
        ui.horizontal(|ui| {
            let bad = draft.port_problem(&reserved, &taken).is_some();
            theme::field(ui, &mut draft.port, 90.0, "e.g. 8001", bad, true);
            if let (Some(p), false) = (draft.port_value(), bad) {
                let addr = format!("http://{}:{p}/", lan_ip.as_deref().unwrap_or("<this computer's IP>"));
                ui.label(RichText::new(&addr).font(theme::mono(SMALL)).color(TEXT_2));
                if lan_ip.is_some() && theme::button_sm(ui, Kind::Ghost, Some(icon::COPY), "Copy", true).clicked() {
                    ui.ctx().copy_text(addr);
                }
            }
        });
        if let Some(p) = draft.port_problem(&reserved, &taken) {
            ui.label(theme::small(p, LED_ERR));
        } else if draft.port_value().is_some() {
            ui.label(theme::small(
                "Anyone on your network can open this site there, whatever “Other devices on your network” on Tools says. If another device can't connect, Windows Firewall is blocking the port (allowing it needs an administrator).",
                TEXT_3,
            ));
        }
        let _ = lan_on;

        // --- project versions
        group(ui, "Versions for this project", "Used when you switch to this project. Tools left on Default use the default version.");
        for (tool, installed, default) in &lists {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                theme::cell(ui, 130.0, 30.0, |ui| {
                    ui.label(RichText::new(tool_label(tool)).color(TEXT));
                });
                if *tool == "php" && draft.php.is_some() {
                    ui.label(theme::small(format!("Set above: this site always uses {}", draft.php.clone().unwrap_or_default()), TEXT_2));
                    return;
                }
                if installed.is_empty() {
                    ui.label(theme::small("None installed.", TEXT_3));
                    if theme::link(ui, "Install", SMALL).clicked() {
                        actions.push(Action::Page(format!("install:{tool}")));
                    }
                    return;
                }
                let default_text = format!("Default ({default})");
                let current = draft.versions.get(*tool).cloned().unwrap_or_else(|| default_text.clone());
                egui::ComboBox::from_id_salt(("site-version", *tool)).selected_text(&current).width(260.0).truncate().show_ui(ui, |ui| {
                    if ui.selectable_label(!draft.versions.contains_key(*tool), &default_text).clicked() {
                        draft.versions.remove(*tool);
                    }
                    for v in installed {
                        let text = if external.contains(v) { format!("{v}  (Laragon)") } else { v.clone() };
                        if ui.selectable_label(draft.versions.get(*tool) == Some(v), text).clicked() {
                            draft.versions.insert(tool.to_string(), v.clone());
                        }
                    }
                });
            });
        }
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if chosen {
                theme::tag(ui, "In use now", Tone::Neutral);
                if theme::button_sm(ui, Kind::Ghost, None, "Use the default versions", !busy).clicked() {
                    actions.push(Action::Project(None));
                }
            } else {
                let r = theme::button_sm(ui, Kind::Secondary, Some(icon::PLAY), "Switch to this project", !busy && !draft.dirty());
                if draft.dirty() {
                    r.on_hover_text("Save the changes first");
                } else if r.on_hover_text("Running services restart with these versions").clicked() {
                    actions.push(Action::Project(Some(draft.name.clone())));
                }
            }
        });
        let _ = web;
        if pick {
            // The native folder dialog is modal by design; it waits for the user, not for work.
            if let Some(d) = rfd::FileDialog::new().set_directory(&draft.path).pick_folder() {
                draft.pick(&d);
            }
        }
    }

    /// The save bar under the Sites page while the open site has unsaved changes.
    pub(super) fn site_bar(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(draft) = self.draft.as_ref().filter(|d| d.dirty()) else {
            self.blocked_switch = false;
            return;
        };
        let taken: Vec<(u16, String)> =
            self.snap.sites.iter().filter(|s| s.site.name != draft.name).filter_map(|s| s.site.port.map(|p| (p, s.site.host.clone()))).collect();
        let problem = draft.env_problem().or_else(|| draft.port_problem(&self.snap.reserved_ports, &taken));
        let busy = self.busy();
        let (mut save, mut discard) = (false, false);
        let text = if self.blocked_switch {
            format!("Save or discard the changes to {} first.", draft.host)
        } else {
            format!("Not saved yet. Saving reloads {}.", web_name(&self.snap.web))
        };
        egui::TopBottomPanel::bottom("site-save").frame(theme::save_bar_frame()).show_separator_line(false).show(ctx, |ui| {
            theme::sides(
                ui,
                |ui| {
                    ui.label(RichText::new(text).color(if self.blocked_switch { LED_WARN } else { TEXT_2 }));
                },
                |ui| {
                    let r = theme::button(ui, Kind::Primary, Some(icon::CHECK), "Save", problem.is_none() && !busy);
                    if let Some(p) = &problem {
                        r.on_hover_text(p);
                    } else if r.clicked() {
                        save = true;
                    }
                    if theme::button(ui, Kind::Ghost, None, "Discard", true).clicked() {
                        discard = true;
                    }
                },
            );
        });
        if save {
            actions.push(Action::SaveSite(draft.edit()));
            if let Some(d) = self.draft.as_mut() {
                // Shown as saved; the next snapshot brings the real values.
                d.port = d.port.trim().to_string();
                d.original = (d.docroot.clone(), d.versions.clone(), d.php.clone(), d.edit().env, d.port.clone());
                d.env = d.original.3.clone();
            }
            self.blocked_switch = false;
        } else if discard {
            self.draft = self.selected.as_ref().and_then(|n| self.snap.sites.iter().find(|s| &s.site.name == n)).map(SiteDraft::new);
            self.blocked_switch = false;
        }
    }

    // ------------------------------------------------------------------ New project
    pub(super) fn page_new_project(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        theme::page_header(ui, "New project", "Creates a folder in www with everything set up, then opens it in the browser.", |ui| {
            if theme::button(ui, Kind::Ghost, Some(icon::BACK), "Back to sites", true).clicked() {
                actions.push(Action::Page("sites".into()));
            }
        });
        ui.label(RichText::new("Project name").font(theme::strong(14.0)).color(TEXT));
        ui.add_space(2.0);
        let name = self.new_name.trim().to_string();
        let exists = self.snap.sites.iter().any(|s| s.site.name.eq_ignore_ascii_case(&name));
        let invalid = !name.is_empty() && (!valid_name(&name) || exists);
        theme::field(ui, &mut self.new_name, 360.0, "my-project", invalid, false);
        let name = self.new_name.trim().to_string();
        let scheme = if self.snap.ssl_on { "https" } else { "http" };
        let (hint, color) = if name.is_empty() {
            ("Letters, numbers, dots, dashes and underscores.".to_string(), TEXT_3)
        } else if !valid_name(&name) {
            ("Use letters, numbers, dots, dashes or underscores (no spaces).".to_string(), LED_ERR)
        } else if exists {
            (format!("www/{name} already exists."), LED_ERR)
        } else {
            (format!("Creates www/{name} and opens at {scheme}://{}", crate::sites::host_for(&name, &self.snap.template)), TEXT_2)
        };
        ui.label(theme::small(hint, color));
        let name_ok = valid_name(&name) && !exists;

        theme::section(ui, "Starting point");
        let mut pick = None;
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, r) in self.snap.recipes.iter().enumerate() {
                if i > 0 {
                    theme::hairline(ui);
                }
                let selected = self.new_recipe.as_deref() == Some(r.name.as_str());
                let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 52.0), Sense::click());
                theme::paint_row_bg(ui, rect, selected, resp.hovered());
                let dot = egui::pos2(rect.left() + 24.0, rect.center().y);
                let p = ui.painter();
                if selected {
                    p.circle_filled(dot, 7.0, theme::SIGNAL);
                    p.circle_filled(dot, 2.5, theme::ON_SIGNAL);
                } else {
                    p.circle_stroke(dot, 7.0, egui::Stroke::new(1.0_f32, theme::LINE_STRONG));
                }
                let right = rect.right() - 16.0;
                let tag = if r.kind == "python" { "Python" } else { "PHP" };
                let w = theme::paint_tag(ui, egui::pos2(right, rect.center().y), tag, Tone::Neutral);
                let clip = egui::Rect::from_min_max(egui::pos2(rect.left() + 44.0, rect.top()), egui::pos2(right - w - 12.0, rect.bottom()));
                let p = ui.painter().with_clip_rect(clip);
                p.text(egui::pos2(clip.left(), rect.top() + 17.0), egui::Align2::LEFT_CENTER, &r.name, theme::strong(14.0), TEXT);
                p.text(egui::pos2(clip.left(), rect.top() + 35.0), egui::Align2::LEFT_CENTER, recipe_hint(r), theme::body(SMALL), TEXT_2);
                if resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                    pick = Some(r.name.clone());
                }
            }
        });
        if pick.is_some() {
            self.new_recipe = pick;
        }

        ui.add_space(16.0);
        let index = self.new_recipe.as_ref().and_then(|n| self.snap.recipes.iter().position(|r| &r.name == n));
        let recipe = index.and_then(|i| self.snap.recipes.get(i));
        let missing: Vec<(&str, &str)> = recipe
            .map(|r| recipe_needs(r).iter().copied().filter(|(t, _)| self.snap.installed.get(*t).is_none_or(|(v, _)| v.is_empty())).collect())
            .unwrap_or_default();
        let creating = self.jobs.is_pending("quickapp");
        ui.horizontal(|ui| {
            let ready = name_ok && recipe.is_some() && missing.is_empty() && !creating;
            let label = if creating { "Creating…" } else { "Create project" };
            let r = theme::button(ui, Kind::Primary, Some(icon::ADD), label, ready);
            if ready && r.clicked() {
                if let Some(i) = index {
                    actions.push(Action::CreateProject(i, name.clone()));
                }
            }
            if creating {
                ui.spinner();
            }
            if recipe.is_none() {
                ui.label(theme::faint("Pick a starting point above."));
            } else if let Some((tool, _)) = missing.first() {
                let names: Vec<&str> = missing.iter().map(|(_, l)| *l).collect();
                ui.label(RichText::new(format!("Needs {} first.", names.join(" and "))).color(LED_WARN));
                if theme::link(ui, "Install", 14.0).clicked() {
                    actions.push(Action::Page(format!("install:{tool}")));
                }
            } else if let Some(r) = recipe {
                let uses: Vec<String> = recipe_needs(r)
                    .iter()
                    .filter_map(|(t, l)| self.snap.installed.get(*t).and_then(|(_, a)| a.clone()).map(|v| format!("{l} {}", parse_version(&v).unwrap_or(v))))
                    .collect();
                let db = if self.app().settings.bool("quick_app.create_database") && r.kind != "python" {
                    format!(" A database named {} is created when MySQL runs.", name.replace(['-', '.'], "_"))
                } else {
                    String::new()
                };
                if !uses.is_empty() || !db.is_empty() {
                    let lead = if uses.is_empty() { String::new() } else { format!("Uses {}.", uses.join(" and ")) };
                    ui.label(theme::small(format!("{lead}{db}"), TEXT_2));
                }
            }
        });
        if creating {
            ui.add_space(12.0);
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::row_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for line in self.log.iter().skip(self.log.len().saturating_sub(10)) {
                        ui.label(RichText::new(line).font(theme::mono(12.0)).color(line_color(line)));
                    }
                });
            });
        }
    }

    // ------------------------------------------------------------------ Install
    pub(super) fn page_install(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let checking = self.jobs.is_pending("discover");
        theme::page_header(ui, "Install", "Versions install side by side. Installing never switches the one in use.", |ui| {
            let label = if checking { "Checking…" } else { "Check for new versions" };
            if theme::button(ui, Kind::Secondary, Some(icon::REFRESH), label, !checking)
                .on_hover_text("Looks for new PHP, Python, Node.js, MariaDB, PostgreSQL and MongoDB series and new Laravel versions (also done once a day)")
                .clicked()
            {
                actions.push(Action::Discover);
            }
            if checking {
                ui.spinner();
            }
        });
        let mut tools: Vec<String> = vec![];
        for p in &self.snap.catalogue {
            if !tools.contains(&p.tool) {
                tools.push(p.tool.clone());
            }
        }
        if !tools.contains(&self.install_tool) {
            self.install_tool = tools.first().cloned().unwrap_or_default();
        }
        let selected = self.install_tool.clone();
        let busy = self.busy();
        let mut pick = None;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(190.0);
                ui.spacing_mut().item_spacing.y = 2.0;
                for t in &tools {
                    let n = self.snap.installed.get(t).map_or(0, |(v, _)| v.len());
                    let count = if n > 0 { n.to_string() } else { String::new() };
                    if theme::list_item(ui, &tool_label(t), &count, *t == selected).clicked() {
                        pick = Some(t.clone());
                    }
                }
            });
            ui.add_space(16.0);
            ui.vertical(|ui| {
                let (versions, active) = self.snap.installed.get(&selected).cloned().unwrap_or_default();
                let root = self.app().versions_root(&selected);
                theme::sheet().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if versions.is_empty() {
                        theme::row_frame().show(ui, |ui| {
                            ui.label(theme::muted(format!("No {} installed yet.", tool_label(&selected))));
                        });
                    }
                    for (i, v) in versions.iter().enumerate() {
                        if i > 0 {
                            theme::hairline(ui);
                        }
                        let laragon = self.snap.external.contains(v);
                        let used_by: Vec<String> = self
                            .snap
                            .pools
                            .iter()
                            .filter(|p| selected == "php" && &p.version == v)
                            .flat_map(|p| p.sites.clone())
                            .collect();
                        let is_main = active.as_deref() == Some(v.as_str());
                        let desc = if laragon {
                            "Laragon's copy, used in place".to_string()
                        } else if is_main {
                            "Installed · main version".to_string()
                        } else if !used_by.is_empty() {
                            format!("Installed · used by {}", used_by.join(", "))
                        } else {
                            "Installed".to_string()
                        };
                        theme::row_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            theme::sides(
                                ui,
                                |ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.label(RichText::new(v).font(theme::mono(13.5)).color(TEXT));
                                        ui.label(theme::small(desc, TEXT_2));
                                    });
                                },
                                |ui| {
                                    if !laragon && theme::button_sm(ui, Kind::Ghost, Some(icon::FOLDER), "", true).on_hover_text(format!("Open the {v} folder")).clicked() {
                                        actions.push(Action::OpenPath(root.join(v)));
                                    }
                                    if is_main || !used_by.is_empty() {
                                        theme::tag(ui, "In use", Tone::Neutral);
                                    }
                                    if !is_main && theme::button_sm(ui, Kind::Secondary, None, "Make it the main version", !busy).clicked() {
                                        actions.push(Action::Version(selected.clone(), v.clone()));
                                    }
                                },
                            );
                        });
                    }
                });
                theme::section(ui, "Available");
                theme::sheet().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (i, p) in self.snap.catalogue.iter().filter(|p| p.tool == selected).enumerate() {
                        if i > 0 {
                            theme::hairline(ui);
                        }
                        theme::row_frame().show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            theme::sides(
                                ui,
                                |ui| {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 1.0;
                                        ui.label(RichText::new(&p.label).font(theme::strong(14.0)).color(TEXT));
                                        ui.label(theme::small(crate::packages::checksum_note(p), TEXT_2));
                                    });
                                },
                                |ui| {
                                    if self.jobs.is_pending(&format!("quickadd:{}", p.id)) {
                                        ui.spinner();
                                        ui.label(theme::muted("Installing…"));
                                    } else if theme::button_sm(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Install", true).clicked() {
                                        actions.push(Action::QuickAdd(p.id.clone()));
                                    }
                                },
                            );
                        });
                    }
                });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(theme::faint("Your own entries go in usr/packages.json."));
                    if theme::link(ui, "Edit it", 13.0).clicked() {
                        actions.push(Action::Edit(self.app().paths.usr.join("packages.json")));
                    }
                });
            });
        });
        if let Some(t) = pick {
            self.install_tool = t;
        }
    }

    // ------------------------------------------------------------------ PHP
    pub(super) fn page_php(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let snap = &self.snap;
        let lead = match (snap.main_php(), snap.pools.len()) {
            (None, _) => "PHP is not installed yet".to_string(),
            (Some(m), 0) => format!("Main version: {}", m.version),
            (Some(_), n) => format!("{} versions run side by side.", n + 1),
        };
        theme::page_header(ui, "PHP", &lead, |ui| {
            if theme::button(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Install a version", true).clicked() {
                actions.push(Action::Page("install:php".into()));
            }
        });
        let Some(main) = snap.main_php().cloned() else { return };
        let row = snap.row("php").cloned();
        let usr = self.app().paths.usr.clone();
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let desc = if main.thread_safe {
                "Every site without its own PHP uses it. Thread-safe build: Apache loads it as a module."
            } else {
                "Every site without its own PHP uses it. It runs as a pool of php-cgi processes."
            };
            theme::set_row(ui, "Main version", desc, None, |ui| {
                let Some(r) = &row else { return };
                if r.overridden {
                    theme::tag(ui, "project", Tone::Neutral).on_hover_text("Set by the chosen project. Change it on the Sites page.");
                    ui.label(RichText::new(r.active.clone().unwrap_or_default()).font(theme::mono(SMALL)).color(TEXT_2));
                    return;
                }
                let current = r.active.clone().unwrap_or_default();
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("php-version").selected_text(&current).width(220.0).truncate().show_ui(ui, |ui| {
                        for v in &r.versions {
                            if ui.selectable_label(*v == current, v).clicked() && *v != current {
                                actions.push(Action::Version("php".into(), v.clone()));
                            }
                        }
                    });
                });
            });
            theme::hairline(ui);
            theme::set_row(ui, "php.ini additions", "Your own settings, added to the end of every generated php.ini", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::EDIT), "Edit", true).clicked() {
                    actions.push(Action::Edit(usr.join("php.ini")));
                }
            });
            theme::hairline(ui);
            theme::set_row(ui, "Limits and timezone", &snap.php_limits, None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, None, "Change in Settings", true).clicked() {
                    actions.push(Action::Page("settings:php".into()));
                }
            });
            theme::hairline(ui);
            theme::set_row(ui, "Updates", "Adds new patch releases of the PHP versions you have", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::REFRESH), "Check now", true).clicked() {
                    actions.push(Action::CheckUpdates);
                }
            });
        });

        theme::section(ui, "Running now");
        let web = snap.web.clone();
        let web_up = snap.web_up();
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let in_apache = web == "apache" && main.thread_safe;
            let up = if in_apache { web_up } else { row.as_ref().is_some_and(Row::up) };
            let main_sites: Vec<String> = snap.sites.iter().filter(|s| s.site.proxy.is_none() && !snap.pools.iter().any(|p| Some(&p.version) == s.site.php.as_ref())).map(|s| s.site.host.clone()).collect();
            let how = if web.is_empty() {
                "No web server is chosen".to_string()
            } else if in_apache {
                "Inside Apache".to_string()
            } else {
                format!("Pool of php-cgi processes on ports {}", row.as_ref().map(|r| r.ports.clone()).unwrap_or_default())
            };
            let sites = if main_sites.is_empty() { String::new() } else { format!(" · {}", main_sites.join(", ")) };
            theme::row_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::sides(
                    ui,
                    |ui| {
                        theme::light(ui, if up { Light::On } else { Light::Off });
                        ui.add_space(6.0);
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("PHP {}", main.number)).font(theme::strong(14.0)).color(TEXT));
                                theme::tag(ui, "Main", Tone::Neutral);
                            });
                            ui.add(egui::Label::new(theme::small(format!("{how}{sites}"), TEXT_2)).truncate());
                        });
                    },
                    |ui| {
                        if !in_apache && up && theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", !busy).clicked() {
                            actions.push(Action::Restart("php".into()));
                        }
                    },
                );
            });
            for p in &snap.pools {
                theme::hairline(ui);
                theme::row_frame().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    theme::sides(
                        ui,
                        |ui| {
                            theme::light(ui, if p.running { Light::On } else { Light::Off });
                            ui.add_space(6.0);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new(format!("PHP {}", p.number)).font(theme::strong(14.0)).color(TEXT));
                                let state = if p.running { "" } else { " · starts with the web server" };
                                ui.add(
                                    egui::Label::new(theme::small(
                                        format!("Own pool of {} php-cgi processes on ports {} · {}{state}", p.ports.len(), crate::services::port_range(&p.ports), p.sites.join(", ")),
                                        TEXT_2,
                                    ))
                                    .truncate(),
                                );
                            });
                        },
                        |ui| {
                            if theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", p.running && !busy).clicked() {
                                actions.push(Action::RestartPool(p.version.clone()));
                            }
                        },
                    );
                });
            }
        });

        theme::section(ui, "Extensions");
        let versions: Vec<(String, String)> = snap.php.iter().enumerate().map(|(i, p)| (p.version.clone(), if i == 0 { format!("PHP {} · main", p.number) } else { format!("PHP {}", p.number) })).collect();
        if self.ext_version.as_ref().is_none_or(|v| !versions.iter().any(|(x, _)| x == v)) {
            self.ext_version = versions.first().map(|(v, _)| v.clone());
        }
        let chosen = self.ext_version.clone().unwrap_or_default();
        let info = snap.php.iter().find(|p| p.version == chosen).cloned();
        let is_main = versions.first().is_some_and(|(v, _)| *v == chosen);
        let mut filter = std::mem::take(&mut self.ext_filter);
        ui.horizontal(|ui| {
            if versions.len() > 1 {
                let labels: Vec<&str> = versions.iter().map(|(_, l)| l.as_str()).collect();
                let sel = versions.iter().position(|(v, _)| *v == chosen).unwrap_or(0);
                if let Some(i) = theme::segmented(ui, &labels, sel, true) {
                    self.ext_version = Some(versions[i].0.clone());
                }
            }
            theme::field(ui, &mut filter, 200.0, "Filter extensions", false, false);
            if let Some(info) = &info {
                let on = info.extensions.iter().filter(|(on, _)| *on).count();
                let restarts = if !is_main {
                    let sites = snap.pools.iter().find(|p| p.version == chosen).map(|p| p.sites.join(", ")).unwrap_or_default();
                    format!("Only the PHP {} pool restarts ({sites}).", info.number)
                } else if main.thread_safe && web == "apache" {
                    "Changing one restarts Apache.".to_string()
                } else {
                    "Changing one restarts the PHP pool.".to_string()
                };
                ui.label(theme::small(format!("{on} of {} on. {restarts}", info.extensions.len()), TEXT_2));
            }
        });
        self.ext_filter = filter;
        ui.add_space(8.0);
        let Some(info) = info else { return };
        let f = self.ext_filter.trim().to_lowercase();
        let mut list: Vec<&(bool, String)> = info.extensions.iter().filter(|(_, n)| f.is_empty() || n.contains(&f)).collect();
        list.sort_by_key(|(on, n)| (!*on, n.clone()));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            if info.extensions.is_empty() {
                ui.label(theme::faint("No extensions found in this PHP's ext folder."));
            } else if list.is_empty() {
                ui.label(theme::faint("No extension matches."));
            }
            for (on, name) in list {
                let mut r = theme::chip(ui, name, *on, !busy);
                if name == "xdebug" && snap.php.len() > 1 {
                    r = r.on_hover_text("Xdebug is one switch for every PHP version");
                }
                if r.clicked() {
                    actions.push(if is_main { Action::Ext(name.clone(), !*on) } else { Action::ExtFor(chosen.clone(), name.clone(), !*on) });
                }
            }
        });
        let _ = snap.xdebug;
    }

    // ------------------------------------------------------------------ Databases
    pub(super) fn page_databases(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let paths = self.app().paths();
        let mysql = self.snap.row("mysql").cloned();
        let lead = match &mysql {
            Some(r) if r.installed && r.up() => {
                format!("{} is running on 127.0.0.1:{}.", version_label("mysql", r.active.as_deref().unwrap_or("")), r.ports)
            }
            Some(r) if r.installed => format!("{} is stopped. Start it to use the tools below.", version_label("mysql", r.active.as_deref().unwrap_or(""))),
            _ => "MySQL or MariaDB tools and backups".to_string(),
        };
        theme::page_header(ui, "Databases", &lead, |ui| {
            if theme::button(ui, Kind::Secondary, Some(icon::OPEN), "Browse the data", true)
                .on_hover_text("HeidiSQL, DBeaver or phpMyAdmin, whichever is installed")
                .clicked()
            {
                actions.push(Action::OpenDatabase);
            }
            if theme::button(ui, Kind::Secondary, Some(icon::FOLDER), "Open backups", true).clicked() {
                actions.push(Action::OpenPath(paths.backup.clone()));
            }
        });
        let Some(r) = mysql.filter(|r| r.installed) else {
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::empty_state(ui, "MySQL or MariaDB isn't installed", "Add one on the Install page; each version keeps its own data folder.", |ui| {
                    theme::centered_row(ui, 140.0, |ui| {
                        if theme::button(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Install one", true).clicked() {
                            actions.push(Action::Page("install:mysql".into()));
                        }
                    });
                });
            });
            return;
        };
        let up = r.up();
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::set_row(ui, "Version", "Each MySQL series keeps its own data folder.", None, |ui| {
                let current = r.active.clone().unwrap_or_default();
                if r.overridden {
                    theme::tag(ui, "project", Tone::Neutral).on_hover_text("Set by the chosen project");
                    ui.label(RichText::new(current).font(theme::mono(SMALL)).color(TEXT_2));
                    return;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("mysql-version").selected_text(&current).width(220.0).truncate().show_ui(ui, |ui| {
                        for v in &r.versions {
                            if ui.selectable_label(*v == current, v).clicked() && *v != current {
                                actions.push(Action::Version("mysql".into(), v.clone()));
                            }
                        }
                    });
                });
            });
            if let Some((dd, theirs)) = &self.snap.mysql_data {
                theme::hairline(ui);
                let desc = if *theirs { format!("{} · Laragon's folder, used in place", fwd(dd)) } else { fwd(dd) };
                theme::set_row(ui, "Data folder", &desc, None, |ui| {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Open", true).clicked() {
                        actions.push(Action::OpenPath(dd.clone()));
                    }
                });
            }
            theme::hairline(ui);
            theme::set_row(ui, "Root password", "Used by phpMyAdmin and your apps. If the databases already have one (set in Laragon), enter it.", None, |ui| {
                if theme::button_sm(ui, Kind::Ghost, None, "Enter existing…", true).clicked() {
                    actions.push(Action::KnownPw);
                }
                if theme::button_sm(ui, Kind::Secondary, Some(icon::LOCK), "Change…", up).on_hover_text("Start MySQL first").clicked() {
                    actions.push(Action::ChangePw);
                }
                if theme::button_sm(ui, Kind::Secondary, Some(icon::COPY), "Copy", true).clicked() {
                    actions.push(Action::CopyPw);
                }
            });
            theme::hairline(ui);
            let name = self.db_name.trim().to_string();
            let bad = !name.is_empty() && !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            let msg = if bad { Some((Msg::Bad, "Use letters, digits and _ only.")) } else { None };
            let mut db_name = std::mem::take(&mut self.db_name);
            let mut created = false;
            theme::set_row(ui, "Create a database", "utf8mb4, ready for a new project", msg, |ui| {
                let ok = up && !name.is_empty() && !bad;
                let r = theme::button_sm(ui, Kind::Secondary, Some(icon::ADD), "Create", ok);
                if !up {
                    r.on_hover_text("Start MySQL first");
                } else if r.clicked() {
                    actions.push(Action::CreateDbNamed(name.clone()));
                    created = true;
                }
                theme::field(ui, &mut db_name, 180.0, "database_name", bad, true);
            });
            self.db_name = if created { String::new() } else { db_name };
            theme::hairline(ui);
            theme::set_row(ui, "my.ini additions", "Your own [mysqld] settings", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::EDIT), "Edit", true).clicked() {
                    actions.push(Action::Edit(paths.usr.join("my.ini")));
                }
            });
        });

        theme::section(ui, "Backups");
        let snap = &self.snap;
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut desc = if snap.backup_enabled {
                format!("Every {} hours while a database runs; the last {} are kept.", snap.backup_hours, snap.backup_keep)
            } else {
                "Off. Backups only happen when you press Back up now.".to_string()
            };
            if let Some(t) = snap.last_backup {
                desc.push_str(&format!(" Last backup: {}.", when(t)));
            }
            theme::set_row(ui, "Automatic backups", &desc, None, |ui| {
                if theme::toggle(ui, snap.backup_enabled, true).clicked() {
                    actions.push(Action::SetBackups(!snap.backup_enabled));
                }
                if theme::button_sm(ui, Kind::Ghost, None, "Change", true).clicked() {
                    actions.push(Action::Page("settings:backups".into()));
                }
            });
            theme::hairline(ui);
            theme::set_row(ui, "Back up now", "Dumps every database into the backup folder", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Back up", up).on_hover_text("Start MySQL first").clicked() {
                    actions.push(Action::BackupNow);
                }
            });
        });

        theme::section(ui, "If the database won't start");
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::set_row(
                ui,
                "Recover",
                "Moves the data folder aside (nothing is deleted) and starts with an empty one. Restore your databases from a backup afterwards.",
                None,
                |ui| {
                    if theme::button_sm(ui, Kind::Danger, Some(icon::WARNING), "Move the data folder aside…", !up && !busy)
                        .on_hover_text("Stop MySQL first")
                        .clicked()
                    {
                        actions.push(Action::RecoverMysql);
                    }
                },
            );
        });
    }

    // ------------------------------------------------------------------ Tools
    pub(super) fn page_tools(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let paths = self.app().paths();
        let snap = &self.snap;
        let probe = &self.probe;
        theme::page_header(ui, "Tools", "Web server, HTTPS, the command line and maintenance.", |_| {});
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::set_row(ui, "Web server", "Serves the sites in www. Switching while running takes a few seconds.", None, |ui| {
                let selected = match snap.web.as_str() {
                    "apache" => 0,
                    "nginx" => 1,
                    _ => 2,
                };
                if let Some(i) = theme::segmented(ui, &["Apache", "Nginx", "None"], selected, !busy) {
                    actions.push(Action::WebServer(["apache", "nginx", ""][i].into()));
                }
            });
            theme::hairline(ui);
            theme::set_row(ui, "HTTPS for all sites", "Each site gets a certificate from the local CA", None, |ui| {
                if theme::toggle(ui, snap.ssl_on, !busy).clicked() {
                    actions.push(Action::Ssl(!snap.ssl_on));
                }
            });
            theme::hairline(ui);
            let (desc, trusted) = match probe.ca_trusted {
                Some(true) => ("Trusted by Windows, so browsers open https://name.test without a warning.", Some(true)),
                Some(false) => ("Not trusted yet: browsers warn on https://name.test until you trust it once.", Some(false)),
                None => ("Checking…", None),
            };
            theme::set_row(ui, "Local CA", desc, None, |ui| match trusted {
                Some(true) => {
                    if theme::button_sm(ui, Kind::Ghost, None, "Remove trust", true).clicked() {
                        actions.push(Action::UntrustCa);
                    }
                    theme::tag(ui, "Trusted", Tone::Neutral);
                }
                Some(false) => {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::LOCK), "Trust", true).clicked() {
                        actions.push(Action::TrustCa);
                    }
                    theme::tag(ui, "Not trusted yet", Tone::Neutral);
                }
                None => {}
            });
            theme::hairline(ui);
            let lan = if snap.lan_on {
                (Msg::Warn, "On: anyone on your network can browse everything in www at this computer's name or IP address.")
            } else {
                (Msg::Ok, "Off: only this computer can open your sites.")
            };
            theme::set_row(ui, "Other devices on your network", "", Some(lan), |ui| {
                if theme::toggle(ui, snap.lan_on, !busy).clicked() {
                    actions.push(Action::Lan(!snap.lan_on));
                }
            });
        });

        theme::section(ui, "Command line");
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let desc = match probe.on_path {
                Some(true) => "php, composer, node, python and mysql work in any new terminal. Currently on your PATH.",
                Some(false) => "Puts php, composer, node, python and mysql on your user PATH. Not on it now.",
                None => "php, composer, node, python and mysql in any terminal",
            };
            theme::set_row(ui, "PATH", desc, None, |ui| match probe.on_path {
                Some(true) => {
                    if theme::button_sm(ui, Kind::Secondary, None, "Remove from PATH", true).clicked() {
                        actions.push(Action::PathRemove);
                    }
                }
                Some(false) => {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::ADD), "Add to PATH", true).clicked() {
                        actions.push(Action::PathAdd);
                    }
                }
                None => {
                    if theme::button_sm(ui, Kind::Secondary, None, "Remove", true).clicked() {
                        actions.push(Action::PathRemove);
                    }
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::ADD), "Add", true).clicked() {
                        actions.push(Action::PathAdd);
                    }
                }
            });
            theme::hairline(ui);
            theme::set_row(ui, "Terminal", "Opens in www with every tool on PATH", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::TERMINAL), "Open", true).clicked() {
                    actions.push(Action::Terminal);
                }
            });
        });

        theme::section(ui, "Maintenance");
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let doctor = match &self.last_doctor {
                Some((t, 0)) => format!("Ports, runtimes, certificates and tokens. Last run {t}: no problems."),
                Some((t, n)) => format!("Ports, runtimes, certificates and tokens. Last run {t}: {n} to look at."),
                None => "Ports, runtimes, certificates and tokens.".to_string(),
            };
            theme::set_row(ui, "Check the setup", &doctor, None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::DIAGNOSTIC), "Run checks", true).clicked() {
                    actions.push(Action::Doctor);
                }
            });
            theme::hairline(ui);
            let cacert = match probe.cacert_days {
                Some(0) => "cacert.pem, used by PHP, curl and Composer. Updated today.".to_string(),
                Some(1) => "cacert.pem, used by PHP, curl and Composer. Updated yesterday.".to_string(),
                Some(d) => format!("cacert.pem, used by PHP, curl and Composer. Updated {d} days ago."),
                None => "cacert.pem, used by PHP, curl and Composer.".to_string(),
            };
            theme::set_row(ui, "CA bundle", &cacert, None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::REFRESH), "Update", true).clicked() {
                    actions.push(Action::UpdateCacert);
                }
            });
            theme::hairline(ui);
            theme::row_frame().show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Folders").font(theme::strong(14.0)).color(TEXT));
                ui.label(theme::small("Generated configs are rebuilt on every start; your own additions go in usr.", TEXT_2));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (label, path) in [
                        ("Generated configs", paths.etc.clone()),
                        ("Logs", paths.logs.clone()),
                        ("Apache additions", paths.usr.join("apache")),
                        ("Nginx additions", paths.usr.join("nginx")),
                        ("devstack folder", snap.root.clone()),
                    ] {
                        if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), label, true).clicked() {
                            actions.push(Action::OpenPath(path));
                        }
                    }
                });
            });
        });
    }

    // ------------------------------------------------------------------ Logs
    pub(super) fn page_logs(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let logs = self.app().paths.logs.clone();
        let activity = self.log_source.is_empty();
        let lines: Vec<String> = if activity { self.log.clone() } else { self.file_log.clone() };
        let find = self.log_find.trim().to_lowercase();
        let shown: Vec<&String> = lines
            .iter()
            .filter(|l| !self.log_problems || line_color(l) != TEXT_2)
            .filter(|l| find.is_empty() || l.to_lowercase().contains(&find))
            .collect();
        let mut clear = false;
        let mut load: Option<String> = None;
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::page_header(ui, "Logs", "What devstack did this session. Each service also writes its own log file.", |ui| {
                if theme::button(ui, Kind::Secondary, Some(icon::FOLDER), "Logs folder", true).clicked() {
                    actions.push(Action::OpenPath(logs.clone()));
                }
                if activity && theme::button(ui, Kind::Ghost, None, "Clear", !self.log.is_empty()).clicked() {
                    clear = true;
                }
                if !activity && theme::button(ui, Kind::Ghost, Some(icon::REFRESH), "Refresh", true).clicked() {
                    load = Some(self.log_source.clone());
                }
                if theme::button(ui, Kind::Ghost, Some(icon::COPY), "Copy", !shown.is_empty()).clicked() {
                    ui.ctx().copy_text(shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n"));
                }
            });
            ui.horizontal(|ui| {
                if let Some(i) = theme::segmented(ui, &["Everything", "Problems only"], usize::from(self.log_problems), true) {
                    self.log_problems = i == 1;
                }
                let current = if activity { "devstack activity".to_string() } else { self.log_source.clone() };
                egui::ComboBox::from_id_salt("log-source").selected_text(&current).width(200.0).truncate().show_ui(ui, |ui| {
                    if ui.selectable_label(activity, "devstack activity").clicked() {
                        self.log_source.clear();
                    }
                    for f in &self.snap.log_files {
                        if ui.selectable_label(self.log_source == *f, f).clicked() && self.log_source != *f {
                            self.log_source = f.clone();
                            self.file_log.clear();
                            load = Some(f.clone());
                        }
                    }
                });
                theme::field(ui, &mut self.log_find, 220.0, "Find in log", false, false);
            });
            ui.add_space(10.0);
        });
        if clear {
            self.log.clear();
        }
        if let Some(f) = load {
            let path = logs.join(&f);
            self.jobs.spawn(false, move |_, _| Ok(Outcome::FileLog(f, super::tail_lines(&path, 500))));
        }
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::sheet().inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if shown.is_empty() {
                    let text = if lines.is_empty() {
                        if activity { "Nothing yet. Starting, stopping and installing things writes here." } else { "This log is empty, or it's being read." }
                    } else {
                        "No line matches."
                    };
                    ui.label(theme::faint(text));
                    return;
                }
                ui.spacing_mut().item_spacing.y = 2.0;
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show_rows(ui, row_h, shown.len(), |ui, range| {
                    for line in &shown[range] {
                        ui.label(RichText::new(line.as_str()).font(theme::mono(SMALL)).color(line_color(line)));
                    }
                });
            });
        });
    }

    // ------------------------------------------------------------------ Settings
    pub(super) fn page_settings(&mut self, ui: &mut Ui, _actions: &mut Vec<Action>) {
        let app = self.jobs.app.clone();
        let probe = self.probe.clone();
        let prefs = self.prefs.get_or_insert_with(|| Prefs::load(&app));
        theme::page_header(ui, "Settings", "Saved in settings.json next to devstack.exe.", |_| {});
        if let Some(t) = theme::tabs(ui, &["General", "PHP", "Ports", "Backups and sharing", "Laragon"], prefs.tab) {
            prefs.tab = t;
        }
        ui.add_space(8.0);
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            prefs.form(ui, &probe);
        });
    }

    /// The save bar under Settings while something changed.
    pub(super) fn settings_bar(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(prefs) = self.prefs.as_ref().filter(|p| p.dirty()) else { return };
        let n = prefs.changes().len() + usize::from(prefs.token.trim() != prefs.token_original);
        let problems = prefs.problems();
        let (mut save, mut discard) = (false, false);
        egui::TopBottomPanel::bottom("settings-save").frame(theme::save_bar_frame()).show_separator_line(false).show(ctx, |ui| {
            theme::sides(
                ui,
                |ui| {
                    let text = if n == 1 { "1 change not saved yet.".to_string() } else { format!("{n} changes not saved yet.") };
                    ui.label(theme::muted(format!("{text} Saving reloads the web server.")));
                },
                |ui| {
                    let r = theme::button(ui, Kind::Primary, Some(icon::CHECK), "Save changes", problems.is_empty());
                    if let Some((_, p)) = problems.first() {
                        r.on_hover_text(format!("Fix this first: {p}"));
                    } else if r.clicked() {
                        save = true;
                    }
                    if theme::button(ui, Kind::Ghost, None, "Discard", true).clicked() {
                        discard = true;
                    }
                },
            );
        });
        if save {
            let app = self.jobs.app.clone();
            let result = self.prefs.as_ref().map_or(Ok(()), |p| p.save(&app));
            let tab = self.prefs.as_ref().map_or(0, |p| p.tab);
            match result {
                Ok(()) => {
                    let mut fresh = Prefs::load(&app);
                    fresh.tab = tab; // stay on the tab that was just saved
                    self.prefs = Some(fresh);
                    self.jobs.log("Settings saved");
                    actions.push(Action::Reload);
                }
                Err(e) => self.push_log(format!("ERROR: {e:#}")),
            }
        } else if discard {
            let app = self.jobs.app.clone();
            let tab = self.prefs.as_ref().map_or(0, |p| p.tab);
            let mut fresh = Prefs::load(&app);
            fresh.tab = tab;
            self.prefs = Some(fresh);
        }
        let _ = Page::Settings;
    }
}

// ------------------------------------------------------------------------- settings form
/// The Settings page's copy of the settings. Saving writes only the keys changed here
/// (`changed_keys`), so a setting changed elsewhere meanwhile (on Tools, with `ds`, by hand)
/// is never overwritten by this copy.
pub(super) struct Prefs {
    v: Value,
    original: Value,
    token: String,
    token_original: String,
    show_token: bool,
    pub tab: usize,
    autostart_before: bool,
    /// A Laragon folder found on this computer (for the Laragon tab).
    laragon_found: Option<PathBuf>,
    /// Text being typed into number fields (key -> text), so half-typed input survives frames.
    texts: HashMap<String, String>,
    /// MB / GB per size field.
    units: HashMap<String, String>,
    /// Whether the Laragon folder holds laragon.exe (checked when it is chosen, not per frame).
    laragon_ok: bool,
}

const SIZE_KEYS: &[&str] = &["php.memory_limit", "php.upload_max_filesize", "php.post_max_size"];

/// "512M" -> (512, "MB"); None for anything else (-1, "128K", bytes).
fn split_size(s: &str) -> Option<(u64, &'static str)> {
    let s = s.trim();
    let (num, unit) = match s.char_indices().last()? {
        (i, 'M' | 'm') => (&s[..i], "MB"),
        (i, 'G' | 'g') => (&s[..i], "GB"),
        _ => return None,
    };
    num.parse().ok().map(|n| (n, unit))
}

fn size_mb(s: &str) -> Option<u64> {
    split_size(s).map(|(n, u)| if u == "GB" { n.saturating_mul(1024) } else { n })
}

/// (label, port keys) on the Ports tab, in this order; other keys follow.
const PORT_ROWS: &[(&str, &str, &[&str])] = &[
    ("HTTP", "", &["http"]),
    ("HTTPS", "", &["https"]),
    ("MySQL", "", &["mysql"]),
    ("PostgreSQL", "", &["postgresql"]),
    ("MongoDB", "", &["mongodb"]),
    ("Redis", "", &["redis"]),
    ("Memcached", "", &["memcached"]),
    ("Mailpit", "Mail in, and the inbox page", &["mailpit_smtp", "mailpit_ui"]),
    ("php-cgi pool", "First port of the main pool, and the one to fall back to when it's taken", &["php", "php_fallback"]),
];

/// (key, lo, hi) of the number fields, for validation.
const NUMBERS: &[(&str, u64, u64)] = &[
    ("php.max_execution_time", 0, 86_400),
    ("php.children", 4, 64),
    ("php.site_children", 1, 32),
    ("backup.interval_hours", 1, 168),
    ("backup.keep", 1, 100),
];

impl Prefs {
    pub fn load(app: &App) -> Self {
        let v = app.settings.snapshot();
        let token = app.secrets.str("ngrok_authtoken");
        let mut units = HashMap::new();
        let mut texts = HashMap::new();
        for k in SIZE_KEYS {
            if let Some((n, u)) = get_dotted(&v, k).as_str().and_then(split_size) {
                units.insert(k.to_string(), u.to_string());
                texts.insert(k.to_string(), n.to_string());
            }
        }
        let dir = get_dotted(&v, "laragon_dir").as_str().unwrap_or("").to_string();
        Prefs {
            original: v.clone(),
            laragon_ok: !dir.is_empty() && crate::laragon::looks_like_laragon(Path::new(&dir)),
            v,
            token_original: token.clone(),
            token,
            show_token: false,
            tab: 0,
            autostart_before: app.settings.bool("run_on_startup"),
            laragon_found: crate::laragon::detect(app),
            texts,
            units,
        }
    }

    fn changes(&self) -> Vec<(String, Value)> {
        changed_keys(&self.original, &self.v, PREF_KEYS)
    }

    pub fn dirty(&self) -> bool {
        !self.changes().is_empty() || self.token.trim() != self.token_original
    }

    fn get(&self, key: &str) -> Value {
        get_dotted(&self.v, key)
    }

    fn set(&mut self, key: &str, val: Value) {
        set_dotted(&mut self.v, key, val);
    }

    /// (key, what's wrong) for every field that can't be saved as it is.
    fn problems(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        if let Some(p) = crate::sites::template_problem(self.get("hostname_template").as_str().unwrap_or("")) {
            out.push(("hostname_template".into(), p.to_string()));
        }
        for k in SIZE_KEYS {
            let ok = self.get(k).as_str().is_some_and(crate::configs::valid_size);
            if !ok {
                out.push((k.to_string(), "Use a number, for example 512 MB.".into()));
            }
        }
        let up = self.get("php.upload_max_filesize").as_str().and_then(size_mb);
        let post = self.get("php.post_max_size").as_str().and_then(size_mb);
        if let (Some(u), Some(p)) = (up, post) {
            if p < u {
                out.push(("php.post_max_size".into(), format!("Has to be at least as large as the largest upload ({}).", human_mb(u))));
            }
        }
        for (k, lo, hi) in NUMBERS {
            if let Some(t) = self.texts.get(*k) {
                if !t.trim().parse::<u64>().is_ok_and(|n| (*lo..=*hi).contains(&n)) {
                    out.push((k.to_string(), format!("Use a number from {lo} to {hi}.")));
                }
            }
        }
        let mut seen: HashMap<u64, String> = HashMap::new();
        if let Some(o) = self.get("ports").as_object() {
            for k in o.keys() {
                let key = format!("ports.{k}");
                let t = self.texts.get(&key).cloned().unwrap_or_else(|| o[k].to_string());
                match t.trim().parse::<u64>() {
                    Ok(n) if (1..=65535).contains(&n) => {
                        if let Some(other) = seen.insert(n, k.clone()) {
                            out.push((key, format!("{n} is also used for {}.", other.replace('_', " "))));
                        }
                    }
                    _ => out.push((key, "Use a port from 1 to 65535.".into())),
                }
            }
        }
        out
    }

    fn problem(&self, key: &str) -> Option<String> {
        self.problems().into_iter().find(|(k, _)| k == key).map(|(_, p)| p)
    }

    fn check(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str) {
        let on = self.get(key).as_bool().unwrap_or(false);
        theme::set_row(ui, title, desc, None, |ui| {
            if theme::toggle(ui, on, true).clicked() {
                self.set(key, json!(!on));
            }
        });
    }

    fn text(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, width: f32, data: bool) {
        let mut s = self.get(key).as_str().map(str::to_string).unwrap_or_default();
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        theme::set_row(ui, title, desc, msg, |ui| {
            if theme::field(ui, &mut s, width, "", problem.is_some(), data).changed() {
                self.set(key, json!(s));
            }
        });
    }

    /// A number field that keeps what is typed; the setting changes when it is valid.
    fn num_field(&mut self, ui: &mut Ui, key: &str, lo: u64, hi: u64, width: f32) {
        let current = self.get(key).as_u64().unwrap_or(lo);
        let text = self.texts.entry(key.to_string()).or_insert_with(|| current.to_string());
        let bad = !text.trim().parse::<u64>().is_ok_and(|n| (lo..=hi).contains(&n));
        let r = ui.add(
            egui::TextEdit::singleline(text).desired_width(width).margin(Margin::symmetric(10, 7)).horizontal_align(Align::Max),
        );
        if bad {
            ui.painter().rect_stroke(r.rect, 7, egui::Stroke::new(1.0_f32, LED_ERR), egui::StrokeKind::Inside);
        }
        if r.changed() {
            if let Ok(n) = text.trim().parse::<u64>() {
                if (lo..=hi).contains(&n) {
                    set_dotted(&mut self.v, key, json!(n));
                }
            }
        }
    }

    fn num(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, (lo, hi): (u64, u64), unit: &str) {
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        theme::set_row(ui, title, desc, msg, |ui| {
            if !unit.is_empty() {
                ui.label(theme::muted(unit));
            }
            self.num_field(ui, key, lo, hi, 72.0);
        });
    }

    /// A PHP size as a number and MB / GB. A value in another form (-1, 128K) gets a plain
    /// text field instead, so it is never rewritten.
    fn size(&mut self, ui: &mut Ui, title: &str, setting: &str, key: &str) {
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        if !self.units.contains_key(key) {
            self.text(ui, title, setting, key, 120.0, true);
            return;
        }
        theme::set_row(ui, title, setting, msg, |ui| {
            let before = self.units.get(key).cloned().unwrap_or_else(|| "MB".into());
            let mut unit = before.clone();
            egui::ComboBox::from_id_salt(("unit", key)).selected_text(&unit).width(56.0).show_ui(ui, |ui| {
                for u in ["MB", "GB"] {
                    ui.selectable_value(&mut unit, u.to_string(), u);
                }
            });
            let unit_changed = unit != before;
            let text = self.texts.entry(key.to_string()).or_default();
            let r = ui.add(egui::TextEdit::singleline(text).desired_width(72.0).margin(Margin::symmetric(10, 7)).horizontal_align(Align::Max));
            let value = format!("{}{}", text.trim(), if unit == "GB" { "G" } else { "M" });
            let bad = !text.trim().parse::<u64>().is_ok_and(|n| n > 0);
            if bad || problem.is_some() {
                ui.painter().rect_stroke(r.rect, 7, egui::Stroke::new(1.0_f32, LED_ERR), egui::StrokeKind::Inside);
            }
            self.units.insert(key.to_string(), unit);
            // Only when the user typed or picked something: a value stored as "512m" stays
            // as it is until then, instead of showing up as a change that nobody made.
            if r.changed() || unit_changed {
                set_dotted(&mut self.v, key, if bad { json!(text.trim()) } else { json!(value) });
            }
        });
    }

    fn choice(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, options: &[(&str, &str)]) {
        let cur = self.get(key).as_str().unwrap_or("").to_string();
        let selected = options.iter().position(|(v, _)| *v == cur).unwrap_or(0);
        let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
        theme::set_row(ui, title, desc, None, |ui| {
            if let Some(i) = theme::segmented(ui, &labels, selected, true) {
                self.set(key, json!(options[i].0));
            }
        });
    }

    fn form(&mut self, ui: &mut Ui, probe: &Probe) {
        match self.tab {
            0 => {
                self.text(ui, "Host name", "{name} is the folder name. A folder called shop opens at shop.test", "hostname_template", 220.0, true);
                theme::hairline(ui);
                let www = self.get("www_dir").as_str().unwrap_or("").to_string();
                let mut browse = false;
                let desc = if www.is_empty() { "www next to devstack.exe".to_string() } else { www.clone() };
                theme::set_row(ui, "Projects folder", &desc, None, |ui| {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Choose…", true).clicked() {
                        browse = true;
                    }
                    if !www.is_empty() && theme::button_sm(ui, Kind::Ghost, None, "Use default", true).clicked() {
                        self.set("www_dir", json!(""));
                    }
                });
                if browse {
                    // The native folder dialog is modal by design; it waits for the user only.
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.set("www_dir", json!(d.display().to_string()));
                    }
                }
                theme::hairline(ui);
                self.text(ui, "Editor", "Opens config files; empty means Notepad", "editor", 220.0, true);
                theme::hairline(ui);
                self.choice(ui, "Terminal", "Used by the Terminal buttons", "terminal", &[("cmd", "cmd"), ("powershell", "PowerShell"), ("pwsh", "pwsh"), ("wt", "Windows Terminal")]);
                theme::hairline(ui);
                self.check(ui, "Start everything when devstack opens", "", "start_all_on_launch");
                theme::hairline(ui);
                self.check(ui, "Run when Windows starts", "Starts hidden in the tray", "run_on_startup");
                theme::hairline(ui);
                self.check(ui, "Keep running in the tray", "Closing the window hides it instead of quitting", "minimize_to_tray");
                theme::hairline(ui);
                self.check(ui, "Stop services on exit", "", "stop_all_on_exit");
            }
            1 => {
                self.size(ui, "Memory limit", "memory_limit", "php.memory_limit");
                theme::hairline(ui);
                self.size(ui, "Largest upload", "upload_max_filesize", "php.upload_max_filesize");
                theme::hairline(ui);
                self.size(ui, "Largest form post", "post_max_size", "php.post_max_size");
                theme::hairline(ui);
                self.num(ui, "Time limit", "max_execution_time · 0 means no limit", "php.max_execution_time", (0, 86_400), "seconds");
                theme::hairline(ui);
                self.text(ui, "Timezone", "date.timezone, for example Asia/Karachi or Europe/London", "php.timezone", 200.0, false);
                theme::hairline(ui);
                self.choice(ui, "Build for new installs", "Thread-safe works inside Apache; the other runs as php-cgi", "php.build", &[("ts", "Thread-safe"), ("nts", "Non-thread-safe")]);
                theme::hairline(ui);
                self.num(ui, "php-cgi processes for the main PHP", "Used with Nginx; each handles one request at a time. 4 to 64.", "php.children", (4, 64), "");
                theme::hairline(ui);
                self.num(ui, "php-cgi processes for a site's own PHP", "For each extra version a site uses. 1 to 32.", "php.site_children", (1, 32), "");
                theme::hairline(ui);
                self.check(ui, "Add new patch releases", "Checked once a day", "php.auto_update");
                theme::hairline(ui);
                self.check(ui, "Switch to them too", "Otherwise the new patch waits in the version list", "php.auto_switch");
            }
            2 => {
                let keys: Vec<String> = self.get("ports").as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                let mut rows: Vec<(String, String, Vec<String>)> =
                    PORT_ROWS.iter().filter(|(_, _, ks)| ks.iter().all(|k| keys.iter().any(|x| x == k))).map(|(l, d, ks)| (l.to_string(), d.to_string(), ks.iter().map(|k| k.to_string()).collect())).collect();
                for k in &keys {
                    if !PORT_ROWS.iter().any(|(_, _, ks)| ks.contains(&k.as_str())) {
                        rows.push((k.replace('_', " "), String::new(), vec![k.clone()]));
                    }
                }
                for (i, (label, desc, ks)) in rows.iter().enumerate() {
                    if i > 0 {
                        theme::hairline(ui);
                    }
                    let problem = ks.iter().find_map(|k| self.problem(&format!("ports.{k}")));
                    let busy = ks.iter().find_map(|k| {
                        let p = self.get(&format!("ports.{k}")).as_u64().and_then(|p| u16::try_from(p).ok())?;
                        probe.busy_ports.get(&p).map(|owner| format!("{p} is in use right now by {owner}."))
                    });
                    let msg = match (&problem, &busy) {
                        (Some(p), _) => Some((Msg::Bad, p.as_str())),
                        (None, Some(b)) => Some((Msg::Warn, b.as_str())),
                        _ => None,
                    };
                    theme::set_row(ui, label, desc, msg, |ui| {
                        for k in ks.iter().rev() {
                            self.num_field(ui, &format!("ports.{k}"), 1, 65535, 80.0);
                        }
                    });
                }
            }
            4 => self.laragon_form(ui),
            _ => {
                self.check(ui, "Back up databases automatically", "Only databases that are running", "backup.enabled");
                theme::hairline(ui);
                self.num(ui, "How often", "Hours between backups", "backup.interval_hours", (1, 168), "every … hours");
                theme::hairline(ui);
                self.num(ui, "How many to keep", "Older backups are deleted", "backup.keep", (1, 100), "backups");
                theme::hairline(ui);
                self.check(ui, "New project creates a database", "Named after the project, when MySQL is running", "quick_app.create_database");
                theme::hairline(ui);
                self.check(ui, "New project opens the browser", "", "quick_app.open_browser");
                theme::hairline(ui);
                self.check(ui, "Keep cacert.pem up to date", "The CA bundle PHP and Composer use", "updates.cacert");
                theme::hairline(ui);
                let mut token = self.token.clone();
                let show = self.show_token;
                let mut toggle = false;
                theme::set_row(ui, "ngrok authtoken", "For Share; free at dashboard.ngrok.com", None, |ui| {
                    if theme::button_sm(ui, Kind::Ghost, None, if show { "Hide" } else { "Show" }, true).clicked() {
                        toggle = true;
                    }
                    let r = ui.add(egui::TextEdit::singleline(&mut token).password(!show).desired_width(240.0).margin(Margin::symmetric(10, 7)).font(theme::mono(13.0)));
                    if r.changed() {
                        self.token = token.clone();
                    }
                });
                if toggle {
                    self.show_token = !self.show_token;
                }
            }
        }
    }

    fn laragon_form(&mut self, ui: &mut Ui) {
        let dir = self.get("laragon_dir").as_str().unwrap_or("").to_string();
        let set = self.laragon_ok;
        let mut pick = false;
        let found = self.laragon_found.clone().filter(|f| f.display().to_string() != dir);
        let desc = if set {
            dir.clone()
        } else if dir.is_empty() {
            "Not set".to_string()
        } else {
            format!("{dir} (no laragon.exe there)")
        };
        let mut use_found = None;
        theme::set_row(ui, "Laragon folder", &desc, None, |ui| {
            if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Choose…", true).clicked() {
                pick = true;
            }
            if let Some(f) = &found {
                if theme::button_sm(ui, Kind::Secondary, None, &format!("Use {}", f.display()), true).clicked() {
                    use_found = Some(f.clone());
                }
            }
        });
        if pick {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                use_found = Some(d);
            }
        }
        if let Some(d) = use_found {
            self.laragon_ok = crate::laragon::looks_like_laragon(&d);
            self.set("laragon_dir", json!(d.display().to_string()));
        }
        let www = Path::new(&dir).join("www").display().to_string();
        let uses_www = set && self.get("www_dir").as_str() == Some(www.as_str());
        theme::hairline(ui);
        let www_desc = format!("Projects folder: {}", if set { www.as_str() } else { "Laragon's www" });
        theme::set_row(ui, "Use its projects", &www_desc, None, |ui| {
            if theme::toggle(ui, uses_www, set).clicked() {
                self.set("www_dir", json!(if uses_www { String::new() } else { www.clone() }));
            }
        });
        for (title, desc, key) in [
            ("Use its installed versions", "Laragon's PHP, MySQL/MariaDB, Node.js and Python appear next to devstack's, used in place.", "laragon.versions"),
            ("Use its databases", "Each MySQL/MariaDB version opens Laragon's data folder for that version (mysql-8 holds 8.0).", "laragon.data"),
            (
                "Let other versions upgrade its databases",
                "Off: only Laragon's own builds open Laragon's databases. A newer build upgrades the files, and Laragon may then refuse to open them.",
                "laragon.allow_upgrade",
            ),
        ] {
            theme::hairline(ui);
            let on = self.get(key).as_bool().unwrap_or(false);
            theme::set_row(ui, title, desc, None, |ui| {
                if theme::toggle(ui, on, set).clicked() {
                    self.set(key, json!(!on));
                }
            });
        }
        theme::hairline(ui);
        theme::row_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::light(ui, Light::Warn);
                ui.label(theme::small("Don't run Laragon and devstack at the same time: they share ports and database folders.", TEXT_2));
            });
        });
    }

    /// Write only what changed on this page, then the token and autostart.
    fn save(&self, app: &App) -> Result<()> {
        if let Some((_, p)) = self.problems().first() {
            anyhow::bail!("{p}");
        }
        let changes = self.changes();
        if !changes.is_empty() {
            app.settings.refresh(); // keep settings changed elsewhere meanwhile
            for (k, v) in &changes {
                app.settings.put(k, v.clone());
            }
            app.settings.save()?;
        }
        if self.token.trim() != self.token_original {
            app.secrets.set("ngrok_authtoken", json!(self.token.trim()))?;
        }
        app.paths().ensure()?;
        let on = app.settings.bool("run_on_startup");
        if on != self.autostart_before {
            app.set_autostart(on)?;
        }
        Ok(())
    }
}

fn human_mb(mb: u64) -> String {
    if mb >= 1024 && mb.is_multiple_of(1024) { format!("{} GB", mb / 1024) } else { format!("{mb} MB") }
}

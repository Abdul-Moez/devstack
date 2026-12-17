//! Launching a site is separate from editing it or activating a set of shared versions.
use super::*;
use crate::core::launch::{ProjectChange, OPTIONAL};
use crate::util::parse_version;
use theme::{Tone, SMALL};

#[derive(Default)]
pub(super) struct ProjectUi {
    pub palette: bool,
    query: String,
    search: String,
    profile_name: String,
    selected: Vec<String>,
    configuring: String,
}

fn order(name: &str, pinned: &[String], recent: &[String]) -> (u8, usize) {
    if let Some(i) = pinned.iter().position(|p| p == name) {
        (0, i)
    } else if let Some(i) = recent.iter().position(|p| p == name) {
        (1, i)
    } else {
        (2, 0)
    }
}

impl Snapshot {
    pub(super) fn health(&self, info: &SiteInfo) -> (&'static str, Light) {
        let installed = |id: &str| self.row(id).is_some_and(|r| r.installed);
        if !installed(&self.web) {
            return ("Needs web server", Light::Warn);
        }
        if !info.proxy_up {
            return ("App server off", Light::Warn);
        }
        let s = &info.site;
        if s.proxy.is_none() && (s.php.is_some() || info.stack.contains(&"PHP")) {
            if self.main_php().is_none() || self.missing_pins.iter().any(|(h, _)| h == &s.host) {
                return ("Needs PHP", Light::Warn);
            }
            if self.web_up()
                && (self.pools.iter().any(|p| p.sites.contains(&s.host) && !p.running)
                    || (self.pools.iter().all(|p| !p.sites.contains(&s.host))
                        && self.row("php").is_some_and(|r| r.enabled && r.status != "running")))
            {
                return ("PHP off", Light::Warn);
            }
        }
        if !self.web_up() {
            return ("Web server off", Light::Off);
        }
        for id in &info.requirements {
            if !installed(id) {
                return ("Needs install", Light::Warn);
            }
            if self.row(id).is_none_or(|r| r.status != "running") {
                return ("Service off", Light::Off);
            }
        }
        ("Ready", Light::On)
    }

    pub(super) fn switch_preview(&self, action: &Action) -> Option<String> {
        let mut details = vec![];
        let mut versions = std::collections::BTreeMap::new();
        match action {
            Action::Project(name) => {
                let prefs =
                    name.as_ref().and_then(|n| self.sites.iter().find(|s| s.site.name == *n)).map(|s| &s.site.versions);
                for &tool in crate::core::PROJECT_TOOLS {
                    if let Some(v) = prefs.and_then(|p| p.get(tool)).or_else(|| self.defaults.get(tool)) {
                        versions.insert(tool.to_owned(), v.clone());
                    }
                }
                details.push(format!("Shared tools will use {}.", name.as_deref().unwrap_or("the defaults")));
            }
            Action::Version(tool, name) => {
                if self.rows.iter().any(|r| r.tool == *tool && r.overridden) {
                    return Some(format!(
                        "The active project keeps its {tool} version. Only the default changes to {name}."
                    ));
                }
                versions.insert(tool.clone(), name.clone());
            }
            _ => return None,
        }
        for (tool, new) in versions {
            let old = self.installed.get(&tool).and_then(|(_, v)| v.as_deref()).unwrap_or("none");
            if old == new {
                continue;
            }
            details.push(format!("{}   {old} → {new}", menu::tool_label(&tool)));
            if let Some(r) = self.rows.iter().find(|r| r.tool == tool && r.up()) {
                details.push(format!("{} will restart.", r.name));
            }
            if tool == "php" {
                let affected = self
                    .sites
                    .iter()
                    .filter(|s| s.site.proxy.is_none() && s.site.php.is_none())
                    .map(|s| s.site.host.as_str())
                    .collect::<Vec<_>>();
                details.push(format!(
                    "Terminal PHP changes. Sites using shared PHP: {}.",
                    if affected.is_empty() { "none".into() } else { affected.join(", ") }
                ));
                if self.web_up() {
                    details.push(format!("{} will reload or restart.", self.web));
                }
            }
            if tool == "mysql" || tool == "postgresql" {
                details.push("A different series can use a different data folder.".into());
            }
        }
        Some(details.join("\n"))
    }

    fn description(&self, info: &SiteInfo) -> String {
        let mut desc = vec![];
        if info.site.proxy.is_some() {
            desc.push("Proxy".into());
        } else if let Some(pin) = &info.site.php {
            desc.push(format!("PHP {} · this site", parse_version(pin).unwrap_or_else(|| pin.clone())));
        } else if info.stack.contains(&"PHP") {
            desc.push(self.main_php().map_or_else(|| "PHP".into(), |p| format!("PHP {} · shared", p.number)));
        } else {
            desc.push(if info.stack.is_empty() { "Static".into() } else { info.stack.join(" + ") });
        }
        desc.extend(info.requirements.iter().map(|s| menu::tool_label(s)));
        desc.join("  ·  ")
    }
}

impl GuiApp {
    pub(super) fn page_projects(&mut self, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
        let short = ui.ctx().screen_rect().height() < 680.0;
        ui.spacing_mut().item_spacing.y = if short { 3.0 } else { 6.0 };
        let snap = &self.snap;
        let busy = self.busy();
        let state = &mut self.project_ui;
        theme::page_header(ui, "Projects", "Open a site with the services it needs.", |ui| {
            if theme::button(ui, Kind::Primary, Some(icon::ADD), "New project", !busy).clicked() {
                actions.push(Action::Page("new".into()));
            }
        });
        if snap.sites.is_empty() {
            theme::sheet().show(ui,|ui|{
                ui.set_width(ui.available_width());
                theme::row_frame().show(ui,|ui|{
                    let (title,desc)=if snap.row(&snap.web).is_some_and(|r|r.installed) {
                        ("Add your first project","Create a project or put a folder in your projects directory. Each folder gets a local address.")
                    } else {snap.without_services()};
                    ui.label(RichText::new(title).font(theme::strong(17.0)));
                    ui.label(theme::muted(desc));
                    ui.label(theme::faint(snap.www.display().to_string()));
                    ui.horizontal_wrapped(|ui|{
                        if theme::button_sm(ui,Kind::Primary,Some(icon::FOLDER),"Open folder",true).clicked(){actions.push(Action::OpenPath(snap.www.clone()));}
                        if theme::button_sm(ui,Kind::Secondary,Some(icon::DOWNLOAD),"Install tools",true).clicked(){actions.push(Action::Page("install".into()));}
                        if theme::link(ui,"Use Laragon",14.0).clicked(){actions.push(Action::Page("settings:laragon".into()));}
                    });
                });
            });
        } else {
            let count = snap.sites.len();
            ui.horizontal(|ui| {
                theme::field(ui, &mut state.search, 245.0, "Filter by host or folder", false, false);
                ui.label(theme::faint(format!("{count} project{}", if count == 1 { "" } else { "s" })));
            });
            let filter = state.search.trim().to_lowercase();
            let mut sites = snap
                .sites
                .iter()
                .filter(|s| {
                    s.site.host.to_lowercase().contains(&filter) || s.site.name.to_lowercase().contains(&filter)
                })
                .collect::<Vec<_>>();
            let key = |info: &SiteInfo| order(&info.site.name, &snap.workspace.pinned, &snap.recent);
            sites.sort_by_key(|s| key(s));
            if sites.is_empty() {
                ui.label(theme::muted("No matching projects."));
            }
            for (group, title) in ["Pinned", "Recently opened", "Other projects"].iter().enumerate() {
                let group_sites: Vec<_> = sites.iter().copied().filter(|s| key(s).0 as usize == group).collect();
                if group_sites.is_empty() {
                    continue;
                }
                let title = if group_sites.len() == sites.len() && group == 2 { "All projects" } else { title };
                ui.add_space(if short { 7.0 } else { 14.0 });
                ui.label(RichText::new(title).font(theme::strong(14.0)).color(theme::text_2()));
                theme::sheet().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for (i, info) in group_sites.into_iter().enumerate() {
                        if i > 0 {
                            theme::hairline(ui);
                        }
                        let site = &info.site;
                        let (status, light) = snap.health(info);
                        let pinned = group == 0;
                        ui.push_id(&site.name, |ui| {
                            egui::Frame::new()
                                .inner_margin(Margin::symmetric(
                                    12,
                                    if theme::compact() {
                                        5
                                    } else if short {
                                        8
                                    } else {
                                        12
                                    },
                                ))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let mut toggle_pin = false;
                                    theme::sides(
                                        ui,
                                        |ui| {
                                            let pin = if pinned { "★" } else { "☆" };
                                            if ui
                                                .add(
                                                    egui::Button::new(RichText::new(pin).size(19.0).color(if pinned {
                                                        theme::signal()
                                                    } else {
                                                        theme::text_3()
                                                    }))
                                                    .frame(false),
                                                )
                                                .on_hover_text(if pinned { "Unpin" } else { "Pin project" })
                                                .clicked()
                                            {
                                                toggle_pin = true;
                                            }
                                            ui.vertical(|ui| {
                                                ui.set_max_width((ui.available_width()).max(95.0));
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                ui.spacing_mut().interact_size.y = 16.0;
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&site.host)
                                                            .color(theme::text())
                                                            .font(theme::strong(15.0)),
                                                    )
                                                    .truncate(),
                                                )
                                                .on_hover_text(site.url());
                                                let desc = snap.description(info);
                                                ui.add(
                                                    egui::Label::new(theme::small(&desc, theme::text_2())).truncate(),
                                                )
                                                .on_hover_text(desc);
                                            });
                                        },
                                        |ui| {
                                            if theme::button_sm(ui, Kind::Ghost, None, "Customize", true).clicked() {
                                                actions.push(Action::Page(format!("sites:{}", site.name)));
                                            }
                                            let ready = light == Light::On;
                                            if theme::button_sm(
                                                ui,
                                                if i == 0 && group == key(sites[0]).0 as usize {
                                                    Kind::Primary
                                                } else {
                                                    Kind::Secondary
                                                },
                                                Some(if ready { icon::OPEN } else { icon::PLAY }),
                                                if ready { "Open" } else { "Start & open" },
                                                !busy,
                                            )
                                            .on_hover_text(site.url())
                                            .clicked()
                                            {
                                                actions.push(Action::Launch(site.name.clone()));
                                            }
                                            theme::tag(ui, status, if ready { Tone::Run } else { Tone::Neutral });
                                            theme::light(ui, light);
                                        },
                                    );
                                    if toggle_pin {
                                        actions.push(Action::Workspace(ProjectChange::Pin(site.name.clone(), !pinned)));
                                    }
                                });
                        });
                    }
                });
            }
        }
        if !snap.skipped.is_empty()
            && theme::link(ui, format!("{} skipped folders · See why", snap.skipped.len()), 14.0).clicked()
        {
            self.show_skipped = true;
            actions.push(Action::Page("sites".into()));
        }
        ui.add_space(14.0);
        theme::hairline(ui);
        ui.horizontal_wrapped(|ui| {
            let php = snap.main_php().map_or("unavailable", |p| p.number.as_str());
            let scope = if snap.sharing.is_some() {
                "Public tunnel active"
            } else if snap.lan_on || snap.sites.iter().any(|s| s.site.port.is_some()) {
                "LAN access"
            } else {
                "Local access"
            };
            ui.label(theme::small(
                format!(
                    "Terminal PHP {php}   ·   {} {}   ·   {scope}",
                    if snap.ssl_on { "HTTPS" } else { "HTTP" },
                    snap.web_port
                ),
                theme::text_2(),
            ));
            if theme::link(ui, "Shared settings", SMALL).clicked() {
                actions.push(Action::Page("settings:ports".into()));
            }
        });
    }

    pub(super) fn profile(&mut self, ui: &mut egui::Ui, info: &SiteInfo, actions: &mut Vec<Action>) {
        let w = &self.snap.workspace;
        let name = &info.site.name;
        let current = w.selection(name);
        let state = &mut self.project_ui;
        if state.configuring != *name {
            state.configuring = name.clone();
            state.profile_name.clear();
            state.selected = info.requirements.clone();
        }
        ui.label(theme::muted("Start & open uses the selected web server. Choose other services to start with it. Shared versions stay unchanged."));
        egui::ComboBox::from_id_salt(("startup", name)).selected_text(current).show_ui(ui, |ui| {
            for profile in
                ["Automatic", "Web only", "Web + MySQL"].into_iter().chain(w.profiles.keys().map(String::as_str))
            {
                if ui.selectable_label(profile == current, profile).clicked() && profile != current {
                    actions.push(Action::Workspace(ProjectChange::Profile(name.clone(), profile.to_string())));
                    state.configuring.clear();
                }
            }
        });
        ui.label(theme::faint(format!(
            "Will start {} {}",
            self.snap.web,
            info.requirements.iter().map(|s| format!("+ {}", menu::tool_label(s))).collect::<Vec<_>>().join(" ")
        )));
        ui.collapsing("Create or remove a profile", |ui| {
            theme::field(ui, &mut state.profile_name, 205.0, "Profile name", false, false);
            ui.horizontal_wrapped(|ui| {
                for &id in OPTIONAL {
                    let mut checked = state.selected.iter().any(|s| s == id);
                    if ui.checkbox(&mut checked, menu::tool_label(id)).changed() {
                        state.selected.retain(|s| s != id);
                        if checked {
                            state.selected.push(id.to_string());
                        }
                    }
                }
            });
            if theme::button_sm(ui, Kind::Secondary, None, "Save and use", !state.profile_name.trim().is_empty())
                .clicked()
            {
                actions.push(Action::Workspace(ProjectChange::Create(
                    name.clone(),
                    state.profile_name.trim().into(),
                    state.selected.clone(),
                )));
            }
            for profile in w.profiles.keys().filter(|p| !w.selected.values().any(|v| v == *p)) {
                if theme::link(ui, format!("Remove unused profile {profile}"), SMALL).clicked() {
                    actions.push(Action::Workspace(ProjectChange::Remove(profile.clone())));
                }
            }
        });
    }

    pub(super) fn commands(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        if !self.dialogs.is_empty() || self.share.is_some() {
            return;
        }
        let state = &mut self.project_ui;
        let pressed = |key| ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, key));
        if pressed(egui::Key::K) {
            state.palette = !state.palette;
            state.query.clear();
        }
        if !state.palette {
            if pressed(egui::Key::N) {
                actions.push(Action::Page("new".into()));
            }
            if pressed(egui::Key::Comma) {
                actions.push(Action::Preferences);
            }
            if pressed(egui::Key::Num1) {
                actions.push(Action::Page("projects".into()));
            }
            if pressed(egui::Key::Num2) {
                actions.push(Action::Page("services".into()));
            }
            return;
        }
        let modal = egui::Modal::new(egui::Id::new("commands")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.label(RichText::new("Find a project or command").font(theme::strong(17.0)));
            let r = ui.add(
                egui::TextEdit::singleline(&mut state.query).hint_text("Type to filter").desired_width(f32::INFINITY),
            );
            r.request_focus();
            let mut list = vec![
                ("New project    Ctrl+N".to_string(), Action::Page("new".into())),
                ("Reload services".into(), Action::Reload),
                ("Open terminal".into(), Action::Terminal),
                ("Check setup".into(), Action::Doctor),
            ];
            list.extend(
                Page::GROUPS
                    .into_iter()
                    .flatten()
                    .map(|p| (p.title().to_string(), Action::Page(p.title().to_lowercase()))),
            );
            list.extend(
                self.snap
                    .sites
                    .iter()
                    .map(|s| (format!("Start & open {}", s.site.host), Action::Launch(s.site.name.clone()))),
            );
            let query = state.query.trim().to_lowercase();
            egui::ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
                for (i, (label, a)) in list.into_iter().filter(|(l, _)| l.to_lowercase().contains(&query)).enumerate() {
                    if ui.selectable_label(i == 0, label).clicked()
                        || (i == 0 && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        actions.push(a);
                        state.palette = false;
                    }
                }
            });
            ui.label(theme::faint("Ctrl+1 Projects    Ctrl+2 Services    Ctrl+, Settings    Esc Close"));
        });
        if modal.should_close() {
            state.palette = false;
        }
    }
}

#[test]
fn pin_order_takes_precedence_over_recency() {
    let pins = vec!["a".into()];
    let recent = vec!["b".into(), "a".into()];
    assert!(order("a", &pins, &recent) < order("b", &pins, &recent));
    assert!(order("b", &pins, &recent) < order("c", &pins, &recent));
}

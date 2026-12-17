use super::*;
mod editor;
fn group(ui: &mut Ui, title: &str, desc: &str) {
    ui.add_space(14.0);
    theme::hairline(ui);
    ui.add_space(14.0);
    ui.label(RichText::new(title).font(theme::strong(14.0)).color(theme::text()));
    if !desc.is_empty() {
        ui.label(theme::small(desc, theme::text_2()));
    }
    ui.add_space(4.0);
}

// ------------------------------------------------------------------------- the Sites editor
/// What a save compares: web folder, project versions, own PHP, environment values, and the
/// network port as typed ("" = none).
type SiteFields = (Option<String>, BTreeMap<String, String>, Option<String>, Vec<(String, String)>, String);

/// The open site's settings, not saved yet.
#[cfg_attr(test, derive(Default))]
pub(in crate::gui) struct SiteDraft {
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
        (
            site.docroot_rel.clone(),
            site.versions.clone(),
            site.php.clone(),
            site.env.clone(),
            site.port.map(|p| p.to_string()).unwrap_or_default(),
        )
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
        crate::sites::env_problem(
            &self.env.iter().filter(|(k, v)| !(k.is_empty() && v.is_empty())).cloned().collect::<Vec<_>>(),
        )
    }

    fn edit(&self) -> SiteEdit {
        SiteEdit {
            name: self.name.clone(),
            original: Some(Box::new(crate::sites::SiteSettings {
                docroot: self.original.0.clone(),
                versions: self.original.1.clone(),
                php: self.original.2.clone(),
                env: self.original.3.clone(),
                port: self.original.4.parse().ok(),
            })),
            docroot: self.docroot.clone(),
            versions: self.versions.clone(),
            php: self.php.clone(),
            env: self.env.iter().filter(|(k, v)| !(k.is_empty() && v.is_empty())).cloned().collect(),
            port: self.port_value(),
        }
    }

    // A failed job never acknowledges its draft. Keep any typing done while a save was running.
    pub(in crate::gui) fn acknowledge(&mut self, mut edit: SiteEdit) {
        let unchanged = self.edit() == edit;
        if edit.php.is_some() {
            edit.versions.remove("php");
        }
        edit.env.sort_by(|a, b| a.0.cmp(&b.0));
        self.original =
            (edit.docroot, edit.versions, edit.php, edit.env, edit.port.map(|p| p.to_string()).unwrap_or_default());
        if unchanged {
            self.versions.clone_from(&self.original.1);
            self.env.clone_from(&self.original.3);
            self.port.clone_from(&self.original.4);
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

#[test]
fn site_draft_is_clean_only_after_its_own_save() {
    let mut draft = SiteDraft { name: "shop".into(), port: "8001".into(), ..Default::default() };
    let submitted = draft.edit();
    assert!(draft.dirty(), "queuing a save must leave the draft intact");
    draft.port = "8002".into();
    draft.acknowledge(submitted);
    assert!(draft.dirty(), "the user typed a new port during the save");
    assert_eq!(draft.port, "8002");
    assert_eq!(draft.edit().original.unwrap().port, Some(8001));
    draft.acknowledge(draft.edit());
    assert!(!draft.dirty());
}

impl GuiApp {
    // ------------------------------------------------------------------ Sites
    pub(in crate::gui) fn page_sites(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let page = ui.max_rect();
        let example =
            crate::sites::web_url(&self.snap.template.replace("{name}", "name"), self.snap.ssl_on, self.snap.web_port);
        let dirty = self.draft.as_ref().is_some_and(SiteDraft::dirty);
        let mut filter = std::mem::take(&mut self.site_filter);
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::page_header(ui, "Sites", &format!("Projects in www use addresses like {example}"), |ui| {
                if theme::button(
                    ui,
                    if dirty { Kind::Secondary } else { Kind::Primary },
                    Some(icon::ADD),
                    "New project",
                    true,
                )
                .clicked()
                {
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
        let list_w = (avail.width() - 16.0 - 16.0 - 400.0).clamp(210.0, 310.0);
        let left = egui::Rect::from_min_size(avail.min, egui::vec2(list_w, h));
        let right = egui::Rect::from_min_max(
            egui::pos2(avail.min.x + list_w + 16.0, avail.min.y),
            egui::pos2(avail.max.x - 16.0, avail.min.y + h),
        );

        let mut clicked: Option<String> = None;
        let mut lui = ui.new_child(egui::UiBuilder::new().max_rect(left));
        theme::sheet().show(&mut lui, |ui| {
            ui.set_min_size(left.size() - egui::vec2(2.0, 2.0));
            ui.set_max_size(left.size() - egui::vec2(2.0, 2.0));
            egui::ScrollArea::vertical().id_salt("site-list").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let f = self.site_filter.trim().to_lowercase();
                let list: Vec<&SiteInfo> = self
                    .snap
                    .sites
                    .iter()
                    .filter(|s| f.is_empty() || s.site.name.to_lowercase().contains(&f) || s.site.host.contains(&f))
                    .collect();
                if list.is_empty() && !f.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(format!("No site matches “{}”", self.site_filter.trim()))
                                .font(theme::strong(14.0))
                                .color(theme::text()),
                        );
                        ui.label(theme::small("Folder names and host names are searched.", theme::text_2()));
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
                        let text = if n == 1 {
                            "1 folder is not served".to_string()
                        } else {
                            format!("{n} folders are not served")
                        };
                        let label = if self.show_skipped { "Hide" } else { "Why?" };
                        ui.horizontal(|ui| {
                            ui.label(theme::small(text, theme::led_warn()));
                            if theme::link(ui, label, SMALL).clicked() {
                                self.show_skipped = !self.show_skipped;
                            }
                        });
                        if self.show_skipped {
                            for k in &self.snap.skipped {
                                ui.label(theme::small(format!("{}: {}", k.folder, k.reason), theme::text_2()));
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
            let inner_w = right.width() - 2.0 - 30.0;
            if let Some(info) = self.snap.sites.iter().find(|s| Some(&s.site.name) == self.selected.as_ref()) {
                let (status, light) = self.snap.health(info);
                egui::Frame::new().inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                    ui.set_width(inner_w);
                    theme::sides(
                        ui,
                        |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&info.site.host).font(theme::strong(16.0)).color(theme::text()),
                                )
                                .truncate(),
                            )
                            .on_hover_text(info.site.url());
                        },
                        |ui| {
                            ui.label(theme::muted(status));
                            theme::light(ui, light);
                        },
                    );
                });
                theme::hairline(ui);
            }
            egui::ScrollArea::vertical().id_salt(("site-detail", &self.selected)).auto_shrink([false, false]).show(
                ui,
                |ui| {
                    egui::Frame::new().inner_margin(Margin::same(14)).show(ui, |ui| {
                        ui.set_width(inner_w);
                        ui.set_max_width(inner_w);
                        self.site_detail(ui, actions);
                    });
                },
            );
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
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, egui::Stroke::new(1.0_f32, theme::line()));
        // Lit when the web server runs and, for a site with its own PHP, its pool does too.
        let pool_down =
            s.site.php.as_ref().is_some_and(|pin| self.snap.pools.iter().any(|p| &p.version == pin && !p.running));
        let served = self.snap.web_up() && !pool_down;
        theme::paint_light(
            ui,
            egui::pos2(rect.left() + 18.0, rect.center().y),
            if served { Light::On } else { Light::Off },
        );
        // Tags on the right first, so the text can be cut before them.
        let mut x = rect.right() - 12.0;
        let shared = self.snap.sharing.as_ref().is_some_and(|r| r.site.as_deref() == Some(s.site.name.as_str()));
        if shared {
            x -= theme::paint_tag(ui, egui::pos2(x, rect.center().y), "Shared", Tone::Run) + 6.0;
        }
        if !s.site.versions.is_empty() {
            x -= theme::paint_tag(ui, egui::pos2(x, rect.center().y), "Has versions", Tone::Neutral) + 6.0;
        }
        let text_rect =
            egui::Rect::from_min_max(egui::pos2(rect.left() + 34.0, rect.top()), egui::pos2(x - 4.0, rect.bottom()));
        let painter = ui.painter().with_clip_rect(text_rect);
        painter.text(
            egui::pos2(text_rect.left(), rect.top() + 18.0),
            egui::Align2::LEFT_CENTER,
            &s.site.host,
            theme::strong(14.0),
            theme::text(),
        );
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
            second.push(format!(
                "{} environment value{}",
                s.site.env.len(),
                if s.site.env.len() == 1 { "" } else { "s" }
            ));
        }
        let detail = second.join(" · ");
        let mut job = egui::text::LayoutJob::simple_singleline(detail.clone(), theme::body(SMALL), theme::text_2());
        job.wrap = egui::text::TextWrapping::truncate_at_width(text_rect.width().max(0.0));
        let galley = painter.layout_job(job);
        painter.galley(
            egui::pos2(text_rect.left(), rect.top() + 38.0 - galley.size().y / 2.0),
            galley,
            theme::text_2(),
        );
        resp.on_hover_text(format!("{}\n{detail}", s.site.url()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    }

    fn site_detail(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let Some(info) =
            self.selected.as_ref().and_then(|n| self.snap.sites.iter().find(|s| &s.site.name == n)).cloned()
        else {
            ui.label(theme::muted("Choose a site on the left."));
            return;
        };
        let site = &info.site;
        let busy = self.busy();

        theme::sides(
            ui,
            |ui| {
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
                ui.add(
                    egui::Label::new(RichText::new(served_from(site)).font(theme::mono(SMALL)).color(theme::text_3()))
                        .truncate(),
                )
                .on_hover_text(fwd(&site.docroot));
            },
        );
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            if theme::button_sm(
                ui,
                Kind::Primary,
                Some(icon::OPEN),
                if self.snap.health(&info).1 == Light::On { "Open" } else { "Start & open" },
                !busy,
            )
            .on_hover_text(site.url())
            .clicked()
            {
                actions.push(Action::Launch(site.name.clone()));
            }
            if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Folder", true).clicked() {
                actions.push(Action::OpenPath(site.path.clone()));
            }
            if theme::button_sm(ui, Kind::Secondary, Some(icon::TERMINAL), "Terminal", true)
                .on_hover_text("A terminal in this project's folder")
                .clicked()
            {
                actions.push(Action::TerminalIn(site.path.clone()));
            }
        });
        ui.collapsing("Startup profile", |ui| self.profile(ui, &info, actions));
        if let Some(port) = site.proxy {
            ui.add_space(6.0);
            ui.label(theme::small(format!("Requests go to an app server on 127.0.0.1:{port} (\"proxy\" in usr/sites.json), so this site has no PHP settings."), theme::text_2()));
        }

        let snap = &self.snap;
        let main = snap.main_php().map(|p| (p.version.clone(), p.number.clone()));
        let php_installed: Vec<String> = snap.installed.get("php").map(|(v, _)| v.clone()).unwrap_or_default();

        let external = snap.external.clone();
        let pools = snap.pools.clone();
        let web_up = snap.web_up();

        let site_children = self.app().settings.u64("php.site_children", 4);
        let local_site = crate::gui::local_url(self.app(), &format!("/{}/", site.name));

        let env_help = &mut self.env_help;
        let Some(draft) = self.draft.as_mut().filter(|d| d.name == site.name) else { return };
        editor::access(ui, draft, site, snap, actions);
        let mut pick = false;

        // --- web folder
        ui.collapsing("Web folder", |ui| {
            let auto_text = format!("Automatic ({})", if draft.has_public { "public" } else { "the project folder" });
            let current = match draft.docroot.as_deref() {
                None => auto_text.clone(),
                Some(".") => "The project folder".to_string(),
                Some(d) => d.to_string(),
            };
            ui.horizontal(|ui| {
                let candidates = draft.candidates.clone();
                let has_public = draft.has_public;
                egui::ComboBox::from_id_salt("site-docroot")
                    .selected_text(&current)
                    .width((ui.available_width() - 110.0).clamp(160.0, 280.0))
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(draft.docroot.is_none(), &auto_text).clicked() {
                            draft.docroot = None;
                        }
                        if has_public
                            && ui
                                .selectable_label(draft.docroot.as_deref() == Some("."), "The project folder")
                                .clicked()
                        {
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
                ui.label(theme::small(e, theme::led_err()));
            }
            if let (Some(folder), None) = (&info.hint, &draft.docroot) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::small(
                        format!("No index file here, but there is one in {folder}."),
                        theme::led_warn(),
                    ));
                    if theme::link(ui, "Serve that folder", SMALL).clicked() {
                        draft.docroot = Some(folder.clone());
                    }
                });
            }
        });
        if !draft.proxy {
            // --- PHP for this site
            let terminal = main.as_ref().map_or("none", |m| m.1.as_str());
            let web_php = draft
                .php
                .as_deref()
                .filter(|v| php_installed.iter().any(|p| p == v))
                .and_then(parse_version)
                .unwrap_or_else(|| terminal.to_owned());
            group(ui, "Web PHP", &format!("This site   {web_php}      ·      Terminal   {terminal}"));
            if draft.php != site.php {
                let old = site.php.as_deref().and_then(parse_version).unwrap_or_else(|| terminal.to_owned());
                ui.label(theme::muted(format!("Web PHP {old} → {web_php}. Other sites keep their PHP.")));
                if site.versions.contains_key("php") && draft.php.is_some() {
                    ui.label(theme::small(
                        "Saving this pin also removes the project's shared PHP preference.",
                        theme::led_warn(),
                    ));
                }
            }
            let follow =
                format!("Follow the main PHP ({})", main.as_ref().map(|m| m.0.as_str()).unwrap_or("none installed"));
            let current = draft.php.clone().unwrap_or_else(|| follow.clone());
            egui::ComboBox::from_id_salt("site-php")
                .selected_text(&current)
                .width((ui.available_width() - 110.0).clamp(160.0, 280.0))
                .truncate()
                .show_ui(ui, |ui| {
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
                    ui.label(theme::small(format!("{pin} isn't installed, so the site runs on the main PHP. Install it, or choose another version."), theme::led_warn()));
                } else if main.as_ref().is_some_and(|m| m.0 == pin) {
                    ui.label(theme::small(format!("{pin} is the main PHP right now, so no extra pool is needed. If the main PHP changes, this site keeps {pin}."), theme::text_2()));
                } else if let Some(p) = pools.iter().find(|p| p.version == pin) {
                    let others: Vec<&String> = p.sites.iter().filter(|h| **h != draft.host).collect();
                    let also = if others.is_empty() {
                        String::new()
                    } else {
                        format!(", also used by {}", others.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", "))
                    };
                    let description = if p.running && !p.ports.is_empty() {
                        format!("Runs in a pool of {} php-cgi processes (ports {}{also}), with PHP {number}'s own php.ini and extensions.", p.ports.len(), crate::services::port_range(&p.ports))
                    } else if web_up {
                        format!("The PHP {number} pool is stopped. Press Reload to start it.")
                    } else {
                        format!("The PHP {number} pool starts with the web server{also}.")
                    };
                    ui.label(theme::small(description, theme::text_2()));
                } else {
                    ui.label(theme::small(format!("Saving starts a pool of {site_children} php-cgi processes for PHP {number}, with its own php.ini and extensions."), theme::text_2()));
                }
                if info.htaccess_php {
                    ui.label(theme::small(
                        "This site's .htaccess has php_value or php_flag lines. They only work with PHP inside Apache, and can stop the site with its own PHP: move them to a .user.ini file.",
                        theme::led_warn(),
                    ));
                }
                ui.label(theme::small(
                    format!("Applies to {}. {local_site} uses the main PHP.", draft.host),
                    theme::text_3(),
                ));
            }

            ui.collapsing("Environment variables", |ui| editor::environment(ui, draft, &info, env_help));
        }
        ui.collapsing("Shared tool versions", |ui| editor::versions(ui, draft, snap, busy, actions));
        if pick {
            // The native folder dialog is modal by design; it waits for the user, not for work.
            if let Some(d) = rfd::FileDialog::new().set_directory(&draft.path).pick_folder() {
                draft.pick(&d);
            }
        }
    }

    /// The save bar under the Sites page while the open site has unsaved changes.
    pub(in crate::gui) fn site_bar(&mut self, ctx: &egui::Context, actions: &mut Vec<Action>) {
        let Some(draft) = self.draft.as_ref().filter(|d| d.dirty()) else {
            self.blocked_switch = false;
            return;
        };
        let taken: Vec<(u16, String)> = self
            .snap
            .sites
            .iter()
            .filter(|s| s.site.name != draft.name)
            .filter_map(|s| s.site.port.map(|p| (p, s.site.host.clone())))
            .collect();
        let problem = draft.env_problem().or_else(|| draft.port_problem(&self.snap.reserved_ports, &taken));
        let busy = self.busy();
        let (mut save, mut discard) = (false, false);
        let text = if self.blocked_switch {
            format!("Save or discard the changes to {} first.", draft.host)
        } else {
            format!("Not saved yet. Saving reloads {}.", web_name(&self.snap.web))
        };
        egui::TopBottomPanel::bottom("site-save").frame(theme::save_bar_frame()).show_separator_line(false).show(
            ctx,
            |ui| {
                theme::sides(
                    ui,
                    |ui| {
                        ui.label(RichText::new(text).color(if self.blocked_switch {
                            theme::led_warn()
                        } else {
                            theme::text_2()
                        }));
                    },
                    |ui| {
                        let r = theme::button(ui, Kind::Primary, Some(icon::CHECK), "Save", problem.is_none() && !busy);
                        if let Some(p) = &problem {
                            r.on_hover_text(p);
                        } else if r.clicked() {
                            save = true;
                        }
                        if theme::button(ui, Kind::Ghost, None, "Discard", !busy).clicked() {
                            discard = true;
                        }
                    },
                );
            },
        );
        if save {
            actions.push(Action::SaveSite(draft.edit()));
            self.blocked_switch = false;
        } else if discard {
            self.draft = self
                .selected
                .as_ref()
                .and_then(|n| self.snap.sites.iter().find(|s| &s.site.name == n))
                .map(SiteDraft::new);
            self.blocked_switch = false;
        }
    }
}

use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Install
    pub(in crate::gui) fn page_install(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let checking = self.jobs.is_pending("discover");
        theme::page_header(
            ui,
            "Install",
            "Versions install side by side. Installing never switches the one in use.",
            |ui| {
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
            },
        );
        if self.jobs.app.settings.bool("downloads.require_checksum") {
            ui.label(theme::muted(
                "Checksums required. Downloads without a publisher checksum need a matching pin in usr/checksums.json.",
            ));
        }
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
                                        ui.label(RichText::new(v).font(theme::mono(13.5)).color(theme::text()));
                                        ui.label(theme::small(desc, theme::text_2()));
                                    });
                                },
                                |ui| {
                                    if !laragon
                                        && theme::button_sm(ui, Kind::Ghost, Some(icon::FOLDER), "", true)
                                            .on_hover_text(format!("Open the {v} folder"))
                                            .clicked()
                                    {
                                        actions.push(Action::OpenPath(root.join(v)));
                                    }
                                    if is_main || !used_by.is_empty() {
                                        theme::tag(ui, "In use", Tone::Neutral);
                                    }
                                    if !is_main
                                        && theme::button_sm(
                                            ui,
                                            Kind::Secondary,
                                            None,
                                            "Make it the main version",
                                            !busy,
                                        )
                                        .clicked()
                                    {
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
                                        ui.label(
                                            RichText::new(&p.label).font(theme::strong(14.0)).color(theme::text()),
                                        );
                                        ui.label(theme::small(crate::packages::checksum_note(p), theme::text_2()));
                                    });
                                },
                                |ui| {
                                    if self.jobs.is_pending(&format!("quickadd:{}", p.id)) {
                                        ui.spinner();
                                        ui.label(theme::muted("Installing…"));
                                    } else if theme::button_sm(
                                        ui,
                                        Kind::Secondary,
                                        Some(icon::DOWNLOAD),
                                        "Install",
                                        true,
                                    )
                                    .clicked()
                                    {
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
}

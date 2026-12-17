use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ PHP
    pub(in crate::gui) fn page_php(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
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
                    theme::tag(ui, "project", Tone::Neutral)
                        .on_hover_text("Set by the chosen project. Change it on the Sites page.");
                    ui.label(
                        RichText::new(r.active.clone().unwrap_or_default())
                            .font(theme::mono(SMALL))
                            .color(theme::text_2()),
                    );
                    return;
                }
                let current = r.active.clone().unwrap_or_default();
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("php-version")
                        .selected_text(&current)
                        .width(220.0)
                        .truncate()
                        .show_ui(ui, |ui| {
                            for v in &r.versions {
                                if ui.selectable_label(*v == current, v).clicked() && *v != current {
                                    actions.push(Action::Version("php".into(), v.clone()));
                                }
                            }
                        });
                });
            });
            theme::hairline(ui);
            theme::set_row(
                ui,
                "php.ini additions",
                "Your own settings, added to the end of every generated php.ini",
                None,
                |ui| {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::EDIT), "Edit", true).clicked() {
                        actions.push(Action::Edit(usr.join("php.ini")));
                    }
                },
            );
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
            let main_sites: Vec<String> = snap
                .sites
                .iter()
                .filter(|s| {
                    s.site.proxy.is_none() && !snap.pools.iter().any(|p| Some(&p.version) == s.site.php.as_ref())
                })
                .map(|s| s.site.host.clone())
                .collect();
            let how = if web.is_empty() {
                "No web server is chosen".to_string()
            } else if in_apache {
                "Inside Apache".to_string()
            } else {
                format!(
                    "Pool of php-cgi processes on ports {}",
                    row.as_ref().map(|r| r.ports.clone()).unwrap_or_default()
                )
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
                                ui.label(
                                    RichText::new(format!("PHP {}", main.number))
                                        .font(theme::strong(14.0))
                                        .color(theme::text()),
                                );
                                theme::tag(ui, "Main", Tone::Neutral);
                            });
                            ui.add(egui::Label::new(theme::small(format!("{how}{sites}"), theme::text_2())).truncate());
                        });
                    },
                    |ui| {
                        if !in_apache
                            && up
                            && theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", !busy).clicked()
                        {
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
                                ui.label(
                                    RichText::new(format!("PHP {}", p.number))
                                        .font(theme::strong(14.0))
                                        .color(theme::text()),
                                );
                                let description = if p.running && !p.ports.is_empty() {
                                    format!(
                                        "Own pool of {} php-cgi processes on ports {} · {}",
                                        p.ports.len(),
                                        crate::services::port_range(&p.ports),
                                        p.sites.join(", ")
                                    )
                                } else if snap.web_up() {
                                    format!("Stopped · Reload to restart · {}", p.sites.join(", "))
                                } else {
                                    format!("Starts with the web server · {}", p.sites.join(", "))
                                };
                                ui.add(egui::Label::new(theme::small(description, theme::text_2())).truncate());
                            });
                        },
                        |ui| {
                            if theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", p.running && !busy)
                                .clicked()
                            {
                                actions.push(Action::RestartPool(p.version.clone()));
                            }
                        },
                    );
                });
            }
        });

        theme::section(ui, "Extensions");
        let versions: Vec<(String, String)> = snap
            .php
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    p.version.clone(),
                    if i == 0 { format!("PHP {} · main", p.number) } else { format!("PHP {}", p.number) },
                )
            })
            .collect();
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
                    let sites =
                        snap.pools.iter().find(|p| p.version == chosen).map(|p| p.sites.join(", ")).unwrap_or_default();
                    format!("Only the PHP {} pool restarts ({sites}).", info.number)
                } else if main.thread_safe && web == "apache" {
                    "Changing one restarts Apache.".to_string()
                } else {
                    "Changing one restarts the PHP pool.".to_string()
                };
                ui.label(theme::small(format!("{on} of {} on. {restarts}", info.extensions.len()), theme::text_2()));
            }
        });
        self.ext_filter = filter;
        ui.add_space(8.0);
        let Some(info) = info else { return };
        let f = self.ext_filter.trim().to_lowercase();
        let mut list: Vec<&(bool, String)> =
            info.extensions.iter().filter(|(_, n)| f.is_empty() || n.contains(&f)).collect();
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
                    actions.push(if is_main {
                        Action::Ext(name.clone(), !*on)
                    } else {
                        Action::ExtFor(chosen.clone(), name.clone(), !*on)
                    });
                }
            }
        });
        let _ = snap.xdebug;
    }
}

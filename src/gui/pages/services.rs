use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Overview
    pub(in crate::gui) fn page_overview(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let snap = &self.snap;
        let installed: Vec<&Row> = snap.rows.iter().filter(|r| r.installed && r.id != "php").collect();
        theme::page_header(ui, "Services", "", |ui| {
            if installed.is_empty() {
                return;
            }
            let current = snap.project.clone().unwrap_or_else(|| "Default versions".into());
            ui.add_enabled_ui(!busy, |ui| {
                egui::ComboBox::from_id_salt("project").selected_text(&current).width(220.0).truncate().show_ui(
                    ui,
                    |ui| {
                        if ui.selectable_label(snap.project.is_none(), "Default versions").clicked()
                            && snap.project.is_some()
                        {
                            actions.push(Action::Project(None));
                        }
                        for s in &snap.sites {
                            let name = &s.site.name;
                            let is = snap.project.as_deref() == Some(name.as_str());
                            let label = if s.site.versions.is_empty() {
                                format!("{name} (default versions)")
                            } else {
                                name.clone()
                            };
                            if ui.selectable_label(is, label).clicked() && !is {
                                actions.push(Action::Project(Some(name.clone())));
                            }
                        }
                    },
                );
            });
            ui.label(theme::muted("Shared versions"));
        });

        if installed.is_empty() {
            let installing = self.jobs.is_pending("usualset");
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::empty_state(ui, snap.without_services().0, snap.without_services().1, |ui| {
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
                });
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
                p.message
                    .lines()
                    .skip(1)
                    .find(|l| !l.trim().is_empty())
                    .map_or_else(|| p.message.clone(), str::to_string)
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
            let cols: [f32; 6] = [0.21, 0.20, 0.15, 0.17, 0.11, 0.16].map(|f| (w * f).floor());
            egui::Frame::new().inner_margin(Margin::symmetric(16, 0)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    for (i, h) in ["Service", "Version", "Port", "Status", "In Start all", ""].into_iter().enumerate() {
                        theme::cell(ui, cols[i], 34.0, |ui| {
                            if i == 0 {
                                ui.add_space(26.0);
                            }
                            ui.label(RichText::new(h).size(12.0).color(theme::text_3()));
                        });
                    }
                });
            });
            for r in &installed {
                theme::hairline(ui);
                let problem = self.problems.contains_key(&r.id);
                let frame = egui::Frame::new().inner_margin(Margin::symmetric(16, 0)).fill(if problem {
                    theme::err_wash()
                } else {
                    egui::Color32::TRANSPARENT
                });
                frame.show(ui, |ui| self.service_row(ui, r, &cols, problem, busy, &web, actions));
                // PHP under the chosen web server: the main PHP, then each extra pool.
                if r.id == web && (r.id == "apache" || r.id == "nginx") {
                    self.php_rows(ui, r, &cols, actions);
                }
            }
            let missing: Vec<&str> =
                snap.rows.iter().filter(|r| !r.installed && r.id != "php").map(|r| r.name.as_str()).collect();
            if !missing.is_empty() {
                theme::hairline(ui);
                theme::row_frame().show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(theme::small(format!("Not installed: {}.", missing.join(", ")), theme::text_2()));
                        if theme::link(ui, "Install…", SMALL).clicked() {
                            actions.push(Action::Page("install".into()));
                        }
                    });
                });
            }
        });
        for (host, pin) in &snap.missing_pins {
            ui.add_space(8.0);
            ui.label(theme::small(
                format!("{host} is set to {pin}, which isn't installed; it runs on the main PHP."),
                theme::led_warn(),
            ));
        }
        self.activity(ui, actions);
    }

    #[allow(clippy::too_many_arguments)]
    fn service_row(
        &self,
        ui: &mut Ui,
        r: &Row,
        cols: &[f32; 6],
        problem: bool,
        busy: bool,
        web: &str,
        actions: &mut Vec<Action>,
    ) {
        let h = if theme::compact() { 44.0 } else { 50.0 };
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
                    ui.add_space(if other_web || r.id == web { (h - 36.0) * 0.5 } else { (h - 20.0) * 0.5 });
                    ui.label(RichText::new(&r.name).font(theme::strong(14.0)).color(theme::text()));
                    if r.id == web {
                        ui.label(RichText::new("Web server").size(12.0).color(theme::text_3()));
                    } else if other_web {
                        ui.label(RichText::new("Alternative").size(12.0).color(theme::text_3()));
                    }
                });
            });
            theme::cell(ui, cols[1], h, |ui| {
                if r.overridden {
                    ui.label(
                        RichText::new(r.active.clone().unwrap_or_default())
                            .font(theme::mono(SMALL))
                            .color(theme::text_2()),
                    );
                    ui.add_space(6.0);
                    theme::tag(ui, "project", Tone::Neutral).on_hover_text(
                        "Set by the chosen project. Change it on the Sites page, or choose Default versions.",
                    );
                } else if r.versions.len() > 1 {
                    let current = r.active.clone().unwrap_or_default();
                    ui.add_enabled_ui(!busy, |ui| {
                        egui::ComboBox::from_id_salt(("version", &r.id))
                            .selected_text(&current)
                            .width(cols[1] - 16.0)
                            .truncate()
                            .show_ui(ui, |ui| {
                                for v in &r.versions {
                                    let text =
                                        if r.laragon.contains(v) { format!("{v}  (Laragon)") } else { v.clone() };
                                    if ui.selectable_label(*v == current, text).clicked() && *v != current {
                                        actions.push(Action::Version(r.tool.clone(), v.clone()));
                                    }
                                }
                            });
                    });
                } else {
                    theme::cut_text(
                        ui,
                        &r.active.clone().unwrap_or_default(),
                        theme::mono(SMALL),
                        theme::text_2(),
                        cols[1] - 12.0,
                    );
                }
            });
            theme::cell(ui, cols[2], h, |ui| {
                theme::cut_text(ui, &r.ports, theme::mono(SMALL), theme::text_2(), cols[2] - 12.0);
            });
            theme::cell(ui, cols[3], h, |ui| {
                if problem {
                    ui.label(RichText::new("Couldn't start").color(theme::led_err()));
                } else {
                    match r.status.as_str() {
                        "running" => {
                            ui.label(RichText::new("Running").color(theme::led_on()));
                            if let Some(u) = r.uptime {
                                ui.label(
                                    RichText::new(format!("  · {}", uptime(u))).size(SMALL).color(theme::text_3()),
                                );
                            }
                        }
                        "degraded" => {
                            ui.label(RichText::new("Partly running").color(theme::led_warn()));
                        }
                        _ => {
                            ui.label(RichText::new("Stopped").color(theme::text_2()));
                        }
                    }
                }
            });
            theme::cell(ui, cols[4], h, |ui| {
                if other_web {
                    ui.label(theme::small("n/a", theme::text_3()))
                        .on_hover_text("Choose the web server on the Tools page");
                } else if theme::toggle(ui, r.enabled, !busy)
                    .on_hover_text(format!("Start {} with Start all", r.name))
                    .clicked()
                {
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
                    let (glyph, label) = if up {
                        (Some(icon::STOP), "Stop")
                    } else if r.enabled {
                        (Some(icon::PLAY), "Start")
                    } else {
                        (None, "Start once")
                    };
                    if theme::button_sm(ui, Kind::Secondary, glyph, label, !busy).clicked() {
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
            if n > 0 {
                "Main, pool of php-cgi processes".to_string()
            } else {
                "Main".to_string()
            }
        };
        let ports =
            if in_apache { "with Apache".to_string() } else { php_row.map(|r| r.ports.clone()).unwrap_or_default() };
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
                            ui.label(RichText::new(&name).color(theme::text()));
                            theme::cut_text(ui, &desc, theme::body(12.0), theme::text_3(), cols[0] - 60.0);
                        });
                    });
                    theme::cell(ui, cols[1], h, |ui| {
                        theme::cut_text(ui, &folder, theme::mono(SMALL), theme::text_2(), cols[1] - 12.0);
                    });
                    theme::cell(ui, cols[2], h, |ui| {
                        theme::cut_text(ui, &ports, theme::mono(SMALL), theme::text_2(), cols[2] - 12.0);
                    });
                    theme::cell(ui, cols[3], h, |ui| {
                        if up {
                            ui.label(RichText::new("Running").color(theme::led_on()));
                        } else {
                            ui.label(RichText::new("Stopped").color(theme::text_2()));
                        }
                    });
                    theme::cell(ui, cols[4], h, |ui| {
                        ui.label(theme::small(format!("With {}", web.name), theme::text_3())).on_hover_text(
                            "Runs while the web server runs (and, for an own pool, while a site uses this version)",
                        );
                    });
                    theme::cell(ui, cols[5], h, |ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| match &pool {
                            Some(v) => {
                                if theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Restart", up && !self.busy())
                                    .clicked()
                                {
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
                ui.label(RichText::new("Activity").font(theme::strong(15.0)).color(theme::text()));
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
                        ui.add(
                            egui::Label::new(RichText::new(line).font(theme::mono(SMALL)).color(line_color(line)))
                                .wrap(),
                        );
                    }
                }
            });
        });
    }
}

use super::*;
impl GuiApp {
    pub(super) fn sidebar(&mut self, ctx: &egui::Context) {
        let narrow = ctx.screen_rect().width() < 1030.0;
        let frame =
            egui::Frame::new().fill(theme::surface()).inner_margin(Margin { left: 12, right: 12, top: 16, bottom: 12 });
        let mut actions = vec![];
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(if narrow { 174.0 } else { 202.0 })
            .frame(frame)
            .show_separator_line(false)
            .show(ctx, |ui| {
                // A hairline on the right edge only.
                let r = ui.max_rect();
                let x = r.right() + 11.5;
                ui.painter().with_clip_rect(ctx.screen_rect()).vline(
                    x,
                    (r.top() - 16.0)..=(r.bottom() + 12.0),
                    Stroke::new(1.0_f32, theme::line()),
                );
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    ui.add(egui::Image::new((self.logo.id(), egui::vec2(28.0, 28.0))));
                    ui.add_space(2.0);
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        ui.label(RichText::new("devstack").font(theme::strong(16.0)).color(theme::text()));
                        ui.label(RichText::new(crate::VERSION).size(12.0).color(theme::text_3()));
                    });
                });
                ui.add_space(8.0);
                if theme::button_sm(ui, Kind::Ghost, None, "Find   Ctrl+K", true).clicked() {
                    self.project_ui.palette = true;
                }
                ui.add_space(4.0);
                for (g, group) in Page::GROUPS.iter().enumerate() {
                    if g > 0 {
                        ui.add_space(1.0);
                        theme::hairline(ui);
                        ui.add_space(1.0);
                    }
                    for &p in *group {
                        let count = if p == Page::Sites && !self.snap.sites.is_empty() {
                            self.snap.sites.len().to_string()
                        } else {
                            String::new()
                        };
                        let selected = self.page == p || (p == Page::Sites && self.page == Page::NewProject);
                        if theme::nav_item(ui, p.icon(), p.title(), &count, selected).clicked() {
                            self.set_page(p);
                        }
                        ui.add_space(2.0);
                    }
                }
                // The shortcuts only when they fit under the pages (a short window leaves them out).
                if ui.available_height() < 140.0 {
                    return;
                }
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let www = self.snap.www.clone();
                    for (glyph, label, a) in [
                        (icon::FOLDER, "www folder", Action::OpenPath(www)),
                        (icon::MAIL, "Mail inbox", Action::OpenMail),
                        (icon::TERMINAL, "Terminal", Action::Terminal),
                        (icon::OPEN, "localhost", Action::OpenWeb),
                    ] {
                        if theme::quick_item(ui, glyph, label).clicked() {
                            actions.push(a);
                        }
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Open").size(12.0).color(theme::text_3()));
                    ui.add_space(6.0);
                    theme::hairline(ui);
                });
            });
        for a in actions {
            self.dispatch(a);
        }
    }

    /// The bar above every page: one light per installed service, what's going on in one
    /// sentence, and Reload / Stop all / Start all.
    pub(super) fn strip(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new().fill(theme::canvas()).inner_margin(Margin::symmetric(24, 0));
        let mut actions = vec![];
        let mut left_actions = vec![];
        let busy = self.busy();
        egui::TopBottomPanel::top("strip").exact_height(54.0).frame(frame).show_separator_line(false).show(ctx, |ui| {
            let r = ui.max_rect();
            ui.painter().with_clip_rect(ctx.screen_rect()).hline(
                (r.left() - 24.0)..=(r.right() + 24.0),
                r.top() + 53.5,
                Stroke::new(1.0_f32, theme::line()),
            );
            ui.add_space(11.0);
            let installed: Vec<&Row> = self.snap.rows.iter().filter(|r| r.installed && r.id != "php").collect();
            let up: Vec<&&Row> = installed.iter().filter(|r| r.up()).collect();
            let wanted: Vec<&&Row> = installed.iter().filter(|r| r.enabled).collect();
            let all_up = !wanted.is_empty() && wanted.iter().all(|r| r.up());
            let first_problem = self.problems.values().next().cloned();
            ui.horizontal_centered(|ui| {
                theme::sides(
                    ui,
                    |ui| {
                        if !installed.is_empty() {
                            egui::Frame::new()
                                .fill(theme::surface())
                                .stroke(Stroke::new(1.0_f32, theme::line()))
                                .corner_radius(7)
                                .inner_margin(Margin::symmetric(6, 3))
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    for r in &installed {
                                        let l = if self.problems.contains_key(&r.id) {
                                            Light::Err
                                        } else if r.status == "running" {
                                            Light::On
                                        } else if r.status == "degraded" {
                                            Light::Warn
                                        } else {
                                            Light::Off
                                        };
                                        let state = match l {
                                            Light::Err => "couldn't start",
                                            Light::On => "running",
                                            Light::Warn => "partly running",
                                            Light::Off => "stopped",
                                        };
                                        let resp = theme::light(ui, l)
                                            .interact(egui::Sense::click())
                                            .on_hover_text(format!("{}: {state}", r.name));
                                        if resp.clicked() {
                                            left_actions.push(Action::Page("overview".into()));
                                        }
                                    }
                                });
                            ui.add_space(8.0);
                        }
                        let (say, more, bad) = if installed.is_empty() {
                            (self.snap.without_services().0.to_string(), String::new(), false)
                        } else if let Some(p) = &first_problem {
                            (
                                format!("{} couldn't start", p.name),
                                p.port.as_ref().map_or_else(
                                    || first_line(&p.message),
                                    |(port, owner)| format!("Port {port} is in use by {owner}"),
                                ),
                                true,
                            )
                        } else if up.is_empty() {
                            ("Everything is stopped".to_string(), String::new(), false)
                        } else {
                            let mut names: Vec<String> = up.iter().map(|r| r.name.clone()).collect();
                            let mut php: Vec<String> = self
                                .snap
                                .main_php()
                                .filter(|_| self.snap.web_up())
                                .map(|p| p.number.clone())
                                .into_iter()
                                .collect();
                            php.extend(self.snap.pools.iter().filter(|p| p.running).map(|p| p.number.clone()));
                            if !php.is_empty() {
                                names.push(format!("PHP {}", php.join(" · ")));
                            }
                            (format!("{} running", up.len()), names.join(", "), false)
                        };
                        ui.label(RichText::new(say).font(theme::strong(14.0)).color(theme::text()));
                        if !more.is_empty() {
                            ui.add(
                                egui::Label::new(RichText::new(&more).color(if bad {
                                    theme::led_err()
                                } else {
                                    theme::text_2()
                                }))
                                .truncate(),
                            )
                            .on_hover_text(more);
                        }
                    },
                    |ui| {
                        if installed.is_empty() {
                            return;
                        }
                        if !all_up {
                            let label = if up.is_empty() { "Start all" } else { "Start the rest" };
                            let r = theme::button(ui, Kind::Primary, Some(icon::PLAY), label, !busy);
                            if busy {
                                r.on_hover_text("Wait for the current task to finish");
                            } else if r.clicked() {
                                actions.push(Action::StartAll);
                            }
                        }
                        if !up.is_empty()
                            && theme::button(ui, Kind::Secondary, Some(icon::STOP), "Stop all", !busy).clicked()
                        {
                            actions.push(Action::StopAll);
                        }
                        if theme::button(ui, Kind::Ghost, Some(icon::REFRESH), "Reload", !busy)
                            .on_hover_text("Regenerate configs and restart only what changed")
                            .clicked()
                        {
                            actions.push(Action::Reload);
                        }
                        if busy {
                            ui.spinner();
                        }
                    },
                );
            });
        });
        actions.extend(left_actions);
        for a in actions {
            if matches!(a, Action::StartAll) {
                self.problems.clear();
            }
            if let Action::Page(p) = &a {
                self.go(p);
                continue;
            }
            self.dispatch(a);
        }
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::new()
            .fill(theme::surface())
            .stroke(Stroke::new(1.0_f32, theme::line_strong()))
            .corner_radius(10)
            .inner_margin(Margin::same(24))
            .shadow(egui::Shadow { offset: [0, 18], blur: 48, spread: 0, color: theme::shadow() });
        let backdrop = theme::backdrop();

        let mut close = false;
        let mut input_result = None;
        let mut confirmed = false;
        if let Some(d) = self.dialogs.front_mut() {
            let modal =
                egui::Modal::new(egui::Id::new("dialog")).frame(frame).backdrop_color(backdrop).show(ctx, |ui| {
                    ui.set_width(440.0);
                    let title = match d {
                        Dialog::Input { title, .. } | Dialog::Confirm { title, .. } | Dialog::Info { title, .. } => {
                            title.clone()
                        }
                    };
                    ui.label(RichText::new(title).font(theme::strong(18.0)).color(theme::text()));
                    ui.add_space(8.0);
                    match d {
                        Dialog::Input { prompt, value, password, .. } => {
                            ui.label(theme::muted(prompt.as_str()));
                            let r = ui.add(
                                egui::TextEdit::singleline(value)
                                    .password(*password)
                                    .desired_width(f32::INFINITY)
                                    .margin(Margin::symmetric(10, 7)),
                            );
                            r.request_focus();
                            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            ui.add_space(14.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::button(ui, Kind::Primary, None, "OK", true).clicked() || enter {
                                    input_result = Some(value.clone());
                                    close = true;
                                }
                                if theme::button(ui, Kind::Ghost, None, "Cancel", true).clicked() {
                                    close = true;
                                }
                            });
                        }
                        Dialog::Confirm { text, yes, .. } => {
                            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                                ui.label(theme::muted(text.as_str()));
                            });
                            ui.add_space(14.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::button(ui, Kind::Primary, None, yes, true).clicked() {
                                    confirmed = true;
                                    close = true;
                                }
                                if theme::button(ui, Kind::Ghost, None, "Cancel", true).clicked() {
                                    close = true;
                                }
                            });
                        }
                        Dialog::Info { text, .. } => {
                            egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                                ui.label(
                                    RichText::new(text.as_str()).font(theme::mono(theme::SMALL)).color(theme::text_2()),
                                );
                            });
                            ui.add_space(14.0);
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if theme::button(ui, Kind::Primary, None, "OK", true).clicked() {
                                    close = true;
                                }
                            });
                        }
                    }
                });
            if modal.should_close() {
                close = true;
            }
        }
        if close {
            match self.dialogs.pop_front() {
                Some(Dialog::Input { then, .. }) => {
                    if let Some(v) = input_result {
                        self.input_done(then, v);
                    }
                }
                Some(Dialog::Confirm { then, .. }) => {
                    if confirmed {
                        self.confirm_done(then);
                    } else if let ConfirmThen::ForceStopAll { then_exit: true } = then {
                        self.quit();
                    } else if let ConfirmThen::UseLaragon(_) = then {
                        let _ = self.app().settings.set("laragon.asked", json!(true));
                        // don't ask again
                    }
                }
                _ => {}
            }
        }

        let mut close_share = false;
        let mut stop_share = false;
        if let Some(s) = &self.share {
            let modal =
                egui::Modal::new(egui::Id::new("share")).frame(frame).backdrop_color(backdrop).show(ctx, |ui| {
                    ui.label(RichText::new("Shared on the internet").font(theme::strong(18.0)).color(theme::text()));
                    ui.add_space(6.0);
                    if theme::link(ui, s.url.clone(), 14.0).clicked() {
                        let _ = winutil::open_url(&s.url);
                    }
                    ui.add_space(12.0);
                    ui.add(egui::Image::new((s.tex.id(), s.tex.size_vec2())).corner_radius(8));
                    ui.add_space(10.0);
                    ui.label(theme::muted(
                        "Scan it to open the site on your phone. The link works while sharing is on.",
                    ));
                    ui.add_space(14.0);
                    ui.horizontal(|ui| {
                        if theme::button(ui, Kind::Secondary, Some(icon::COPY), "Copy link", true).clicked() {
                            ui.ctx().copy_text(s.url.clone());
                        }
                        if theme::button(ui, Kind::Secondary, Some(icon::STOP), "Stop sharing", true).clicked() {
                            stop_share = true;
                        }
                        if theme::button(ui, Kind::Ghost, None, "Close", true).clicked() {
                            close_share = true;
                        }
                    });
                });
            if modal.should_close() {
                close_share = true;
            }
        }
        if stop_share {
            background(&self.jobs, &Action::StopShare);
        }
        if stop_share || close_share {
            self.share = None;
        }
    }
}

use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Logs
    pub(in crate::gui) fn page_logs(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let logs = self.app().paths.logs.clone();
        let activity = self.log_source.is_empty();
        let lines: Vec<String> = if activity { self.log.clone() } else { self.file_log.clone() };
        let find = self.log_find.trim().to_lowercase();
        let shown: Vec<&String> = lines
            .iter()
            .filter(|l| !self.log_problems || line_color(l) != theme::text_2())
            .filter(|l| find.is_empty() || l.to_lowercase().contains(&find))
            .collect();
        let mut clear = false;
        let mut load: Option<String> = None;
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::page_header(
                ui,
                "Logs",
                "What devstack did this session. Each service also writes its own log file.",
                |ui| {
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
                },
            );
            ui.horizontal(|ui| {
                if let Some(i) =
                    theme::segmented(ui, &["Everything", "Problems only"], usize::from(self.log_problems), true)
                {
                    self.log_problems = i == 1;
                }
                let current = if activity { "devstack activity".to_string() } else { self.log_source.clone() };
                egui::ComboBox::from_id_salt("log-source").selected_text(&current).width(200.0).truncate().show_ui(
                    ui,
                    |ui| {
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
                    },
                );
                theme::field(ui, &mut self.log_find, 220.0, "Find in log", false, false);
            });
            ui.add_space(10.0);
        });
        if clear {
            self.log.clear();
        }
        if let Some(f) = load {
            let path = logs.join(&f);
            self.jobs.spawn(false, move |_, _| Ok(Outcome::FileLog(f, crate::gui::tail_lines(&path, 500))));
        }
        egui::Frame::new().inner_margin(Margin { left: 0, right: 16, top: 0, bottom: 0 }).show(ui, |ui| {
            theme::sheet().inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                if shown.is_empty() {
                    let text = if lines.is_empty() {
                        if activity {
                            "Nothing yet. Starting, stopping and installing things writes here."
                        } else {
                            "This log is empty, or it's being read."
                        }
                    } else {
                        "No line matches."
                    };
                    ui.label(theme::faint(text));
                    return;
                }
                ui.spacing_mut().item_spacing.y = 2.0;
                let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
                egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show_rows(
                    ui,
                    row_h,
                    shown.len(),
                    |ui, range| {
                        for line in &shown[range] {
                            ui.label(RichText::new(line.as_str()).font(theme::mono(SMALL)).color(line_color(line)));
                        }
                    },
                );
            });
        });
    }
}

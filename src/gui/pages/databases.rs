use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Databases
    pub(in crate::gui) fn page_databases(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let paths = self.app().paths();
        let mysql = self.snap.row("mysql").cloned();
        let lead = match &mysql {
            Some(r) if r.installed && r.up() => {
                format!(
                    "{} is running on 127.0.0.1:{}.",
                    version_label("mysql", r.active.as_deref().unwrap_or("")),
                    r.ports
                )
            }
            Some(r) if r.installed => format!(
                "{} is stopped. Start it to use the tools below.",
                version_label("mysql", r.active.as_deref().unwrap_or(""))
            ),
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
        if let Some(tab) = theme::tabs(ui, &["Database tools", "Backup history"], self.db_tab) {
            self.db_tab = tab;
            if tab == 1 {
                actions.push(Action::BackupHistory);
            }
        }
        if self.db_tab == 1 {
            self.backup_history(ui, actions);
            return;
        }
        let Some(r) = mysql.filter(|r| r.installed) else {
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::empty_state(
                    ui,
                    "MySQL or MariaDB isn't installed",
                    "Add one on the Install page; each version keeps its own data folder.",
                    |ui| {
                        theme::centered_row(ui, 140.0, |ui| {
                            if theme::button(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Install one", true).clicked() {
                                actions.push(Action::Page("install:mysql".into()));
                            }
                        });
                    },
                );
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
                    ui.label(RichText::new(current).font(theme::mono(SMALL)).color(theme::text_2()));
                    return;
                }
                ui.add_enabled_ui(!busy, |ui| {
                    egui::ComboBox::from_id_salt("mysql-version")
                        .selected_text(&current)
                        .width(220.0)
                        .truncate()
                        .show_ui(ui, |ui| {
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
            theme::set_row(
                ui,
                "Root password",
                "Used by phpMyAdmin and your apps. If the databases already have one (set in Laragon), enter it.",
                None,
                |ui| {
                    if theme::button_sm(ui, Kind::Ghost, None, "Enter existing…", true).clicked() {
                        actions.push(Action::KnownPw);
                    }
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::LOCK), "Change…", up)
                        .on_hover_text("Start MySQL first")
                        .clicked()
                    {
                        actions.push(Action::ChangePw);
                    }
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::COPY), "Copy", true).clicked() {
                        actions.push(Action::CopyPw);
                    }
                },
            );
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

    fn backup_history(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let up = ["mysql", "postgresql"].iter().any(|id| self.snap.row(id).is_some_and(Row::up))
            && !self.jobs.is_pending("backup");
        theme::section(ui, "Backups");
        let snap = &self.snap;
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            let mut desc = if snap.backup_enabled {
                format!(
                    "Every {} hours while a database runs. Keep {} backups per data folder.",
                    snap.backup_hours, snap.backup_keep
                )
            } else {
                "Off. Backups only happen when you press Back up now.".to_string()
            };
            if let Some(t) = snap.last_backup {
                desc.push_str(&format!(" Last backup for this data folder: {}.", when(t)));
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
            theme::set_row(ui, "Back up now", "Back up running MySQL, MariaDB and PostgreSQL servers", None, |ui| {
                if theme::button_sm(ui, Kind::Secondary, Some(icon::DOWNLOAD), "Back up", up)
                    .on_hover_text("Start a database server first")
                    .clicked()
                {
                    actions.push(Action::BackupNow);
                }
            });
        });

        for (source, success, attempt, outcome) in &self.history.clocks {
            ui.label(RichText::new(source).font(theme::strong(14.0)));
            let time = |t: &Option<u64>| t.map(when).unwrap_or_else(|| "Never".into());
            ui.label(theme::muted(format!(
                "Last completed  {}     ·     Last attempt  {}  {outcome}",
                time(success),
                time(attempt)
            )));
        }
        theme::section(ui, "Recorded backups");
        ui.horizontal_wrapped(|ui| {
            theme::field(ui, &mut self.history_filter, 260.0, "Engine, version, folder or date", false, false);
            if theme::button_sm(ui, Kind::Ghost, Some(icon::REFRESH), "Refresh", !self.jobs.is_pending("history"))
                .clicked()
            {
                actions.push(Action::BackupHistory);
            }
        });
        let query = self.history_filter.to_lowercase();
        let mut count = 0;
        for b in &self.history.runs {
            let source = format!("{} {}   ·   {}   ·   {}", b.engine, b.series, b.version, b.data_dir.display());
            if !format!("{source} {}", b.stamp).to_lowercase().contains(&query) {
                continue;
            }
            count += 1;
            let pg = b.engine == "postgresql";
            let ready = if pg {
                self.snap.row("postgresql").is_some_and(|r| !r.up())
            } else {
                self.snap.row("mysql").is_some_and(|r| r.status == "running")
            };
            let status = if !b.complete {
                "Incomplete"
            } else if !b.current {
                "Different data folder or series"
            } else if pg && !ready {
                "Stop PostgreSQL to review a full cluster restore"
            } else if pg {
                "Full cluster · restores into a new data folder"
            } else if !ready {
                "Start the matching database to restore"
            } else {
                "Current data folder"
            };
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                let title = format!("{}   ·   {} SQL file(s)", b.stamp, b.dumps.len());
                theme::set_row(
                    ui,
                    &title,
                    &source,
                    Some((if b.current && b.complete { Msg::Ok } else { Msg::Warn }, status)),
                    |ui| {
                        if theme::button_sm(ui, Kind::Ghost, Some(icon::FOLDER), "Folder", true).clicked() {
                            actions.push(Action::OpenPath(b.path.clone()));
                        }
                        if b.complete
                            && b.current
                            && theme::button_sm(ui, Kind::Secondary, None, "Review restore…", ready && !self.busy())
                                .clicked()
                        {
                            actions.push(Action::ReviewBackup(b.path.clone()));
                        }
                    },
                );
            });
        }
        if count == 0 {
            ui.label(theme::muted(
                "No matching recorded backups. Older SQL folders remain available through Open backups.",
            ));
        }
    }
}

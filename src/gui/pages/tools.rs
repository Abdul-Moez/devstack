use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Tools
    pub(in crate::gui) fn page_tools(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let busy = self.busy();
        let paths = self.app().paths();
        let snap = &self.snap;
        let probe = &self.probe;
        theme::page_header(ui, "Tools", "Web server, HTTPS, the command line and maintenance.", |_| {});
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            theme::set_row(
                ui,
                "Web server",
                "Serves the sites in www. Switching while running takes a few seconds.",
                None,
                |ui| {
                    let selected = match snap.web.as_str() {
                        "apache" => 0,
                        "nginx" => 1,
                        _ => 2,
                    };
                    if let Some(i) = theme::segmented(ui, &["Apache", "Nginx", "None"], selected, !busy) {
                        actions.push(Action::WebServer(["apache", "nginx", ""][i].into()));
                    }
                },
            );
            theme::hairline(ui);
            theme::set_row(ui, "HTTPS for all sites", "Each site gets a certificate from the local CA", None, |ui| {
                if theme::toggle(ui, snap.ssl_on, !busy).clicked() {
                    actions.push(Action::Ssl(!snap.ssl_on));
                }
            });
            theme::hairline(ui);
            let (desc, trusted) = match probe.ca_trusted {
                Some(true) => ("Trusted by Windows, so browsers open https://name.test without a warning.", Some(true)),
                Some(false) => {
                    ("Not trusted yet: browsers warn on https://name.test until you trust it once.", Some(false))
                }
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
                (
                    Msg::Warn,
                    "On: anyone on your network can browse everything in www at this computer's name or IP address.",
                )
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
                ui.label(RichText::new("Folders").font(theme::strong(14.0)).color(theme::text()));
                ui.label(theme::small(
                    "Generated configs are rebuilt on every start; your own additions go in usr.",
                    theme::text_2(),
                ));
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
}

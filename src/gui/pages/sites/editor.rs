//! Panels for site-specific settings and for the separate shared tool selection.
use super::*;
use crate::gui::Snapshot;

pub(super) fn environment(ui: &mut Ui, draft: &mut SiteDraft, info: &SiteInfo, env_help: &mut bool) {
    theme::sides(
        ui,
        |ui| {
            ui.label(RichText::new("Environment").font(theme::strong(14.0)).color(theme::text()));
        },
        |ui| {
            if theme::link(ui, if *env_help { "Hide the explanation" } else { "What is this?" }, SMALL).clicked() {
                *env_help = !*env_help;
            }
        },
    );
    ui.label(theme::small("Named values this site's code can read. Most sites don't need any.", theme::text_2()));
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
                            ui.label(RichText::new(title).font(theme::strong(13.0)).color(theme::text()));
                            ui.label(RichText::new(text).size(13.0).color(theme::text_2()));
                        });
                        ui.add_space(4.0);
                    }
                    ui.label(theme::small(".env.example is only a template that comes with the code; Laravel never reads it.", theme::text_2()));
                });
    }
    ui.add_space(4.0);
    let mut remove = None;
    for (i, (k, v)) in draft.env.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            let width = ((ui.available_width() - 100.0) * 0.5).clamp(75.0, 230.0);
            theme::field(ui, k, width, "NAME", false, true);
            ui.label(RichText::new("=").font(theme::mono(SMALL)).color(theme::text_3()));
            theme::field(ui, v, width, "value", false, true);
            if theme::button_sm(ui, Kind::Ghost, Some(icon::CLOSE), "", true)
                .on_hover_text(format!("Remove {k}"))
                .clicked()
            {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        draft.env.remove(i);
    }
    if draft.env.is_empty() {
        ui.label(theme::small("None.", theme::text_3()));
    }
    if let Some(p) = draft.env_problem() {
        ui.label(theme::small(p, theme::led_err()));
    }
    // What Laravel will do with APP_ENV (from file names only, never their contents).
    let app_env = draft.env.iter().find(|(k, _)| k == "APP_ENV").map(|(_, v)| v.clone());
    match app_env {
        Some(v) if !v.is_empty() && info.env_files.contains(&v) => {
            ui.label(theme::small(format!("Laravel will read .env.{v} instead of .env."), theme::text_2()));
        }
        Some(v) if !v.is_empty() => {
            ui.label(theme::small(
                format!("This project has no .env.{v}, so Laravel will still read .env."),
                theme::led_warn(),
            ));
        }
        _ => {
            if let Some(extra) = info.env_files.first() {
                ui.horizontal_wrapped(|ui| {
                            ui.label(theme::small(format!("This project also has .env.{extra}. To make Laravel read it instead of .env, add APP_ENV = {extra}."), theme::text_2()));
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

pub(super) fn access(
    ui: &mut Ui,
    draft: &mut SiteDraft,
    site: &crate::sites::Site,
    snap: &Snapshot,
    actions: &mut Vec<Action>,
) {
    let shared = snap.sharing.as_ref().filter(|r| r.site.as_deref() == Some(&site.name));
    let network = match site.port {
        Some(port) => format!("Port {port}"),
        None if snap.lan_on => "Enabled".into(),
        _ => "Off".into(),
    };
    theme::note_box().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::muted("Local"));
            ui.add(egui::Label::new(RichText::new(site.url()).font(theme::mono(SMALL))).truncate())
                .on_hover_text(site.url());
            if theme::link(ui, "Copy", SMALL).clicked() {
                ui.ctx().copy_text(site.url());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(theme::muted(format!("LAN  {network}")));
            ui.separator();
            ui.label(theme::muted(if shared.is_some() { "Public · Active" } else { "Public · Off" }));
            if shared.is_some() {
                if theme::button_sm(ui, Kind::Danger, Some(icon::STOP), "Stop sharing", true).clicked() {
                    actions.push(Action::StopShare);
                }
            } else if theme::button_sm(ui, Kind::Secondary, Some(icon::SHARE), "Share", true)
                .on_hover_text("Create a public link through ngrok")
                .clicked()
            {
                actions.push(Action::Share(site.name.clone()));
            }
        });
        if let Some(url) = shared.and_then(|s| s.url.as_deref()) {
            ui.horizontal_wrapped(|ui| {
                if theme::link(ui, url, SMALL).clicked() {
                    actions.push(Action::OpenUrl(url.to_owned()));
                }
                if theme::link(ui, "Copy", SMALL).clicked() {
                    ui.ctx().copy_text(url.to_owned());
                }
            });
        }
        ui.collapsing("LAN access", |ui| network_port(ui, draft, site, snap));
    });
}

fn network_port(ui: &mut Ui, draft: &mut SiteDraft, site: &crate::sites::Site, snap: &Snapshot) {
    let lan_ip = snap.lan_ip.as_deref();
    let reserved = &snap.reserved_ports;
    let taken: Vec<(u16, String)> = snap
        .sites
        .iter()
        .filter(|s| s.site.name != site.name)
        .filter_map(|s| s.site.port.map(|p| (p, s.site.host.clone())))
        .collect();
    ui.label(theme::muted("An extra port enables LAN access for this site even when global LAN access is off. Clear the field to remove it."));
    ui.horizontal_wrapped(|ui| {
        let bad = draft.port_problem(reserved, &taken).is_some();
        theme::field(ui, &mut draft.port, 90.0, "e.g. 8001", bad, true);
        if let (Some(p), false) = (draft.port_value(), bad) {
            let addr = format!("http://{}:{p}/", lan_ip.unwrap_or("<this computer's IP>"));
            ui.label(RichText::new(&addr).font(theme::mono(SMALL)).color(theme::text_2()));
            if lan_ip.is_some() && theme::button_sm(ui, Kind::Ghost, Some(icon::COPY), "Copy", true).clicked() {
                ui.ctx().copy_text(addr);
            }
        }
    });
    if let Some(p) = draft.port_problem(reserved, &taken) {
        ui.label(theme::small(p, theme::led_err()));
    } else if draft.port_value().is_some() {
        ui.label(theme::small(
            "Anyone on this network can open that address. Windows Firewall may require a rule for this port.",
            theme::text_3(),
        ));
    }
}

pub(super) fn versions(ui: &mut Ui, draft: &mut SiteDraft, snap: &Snapshot, busy: bool, actions: &mut Vec<Action>) {
    let chosen = snap.project.as_deref() == Some(&draft.name);
    let external = &snap.external;
    let lists: Vec<(&str, Vec<String>, String)> = crate::core::PROJECT_TOOLS
        .iter()
        .map(|t| {
            (
                *t,
                snap.installed.get(*t).map(|(v, _)| v.clone()).unwrap_or_default(),
                snap.defaults.get(*t).cloned().unwrap_or_default(),
            )
        })
        .collect();
    ui.label(theme::muted("Activating these versions changes terminal tools and shared services. Other projects without a web PHP pin follow the active PHP."));
    for (tool, installed, default) in &lists {
        ui.add_space(2.0);
        ui.horizontal_wrapped(|ui| {
            theme::cell(ui, 130.0, 30.0, |ui| {
                ui.label(RichText::new(tool_label(tool)).color(theme::text()));
            });
            if *tool == "php" && draft.php.is_some() {
                ui.label(theme::small(
                    format!("Set above: this site always uses {}", draft.php.clone().unwrap_or_default()),
                    theme::text_2(),
                ));
                return;
            }
            if installed.is_empty() {
                ui.label(theme::small("None installed.", theme::text_3()));
                if theme::link(ui, "Install", SMALL).clicked() {
                    actions.push(Action::Page(format!("install:{tool}")));
                }
                return;
            }
            let default_text = format!("Default ({default})");
            let current = draft.versions.get(*tool).cloned().unwrap_or_else(|| default_text.clone());
            egui::ComboBox::from_id_salt(("site-version", *tool))
                .selected_text(&current)
                .width(ui.available_width().clamp(110.0, 260.0))
                .truncate()
                .show_ui(ui, |ui| {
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
            let r = theme::button_sm(
                ui,
                Kind::Secondary,
                Some(icon::PLAY),
                "Switch to this project",
                !busy && !draft.dirty(),
            );
            if draft.dirty() {
                r.on_hover_text("Save the changes first");
            } else if r.on_hover_text("Running services restart with these versions").clicked() {
                actions.push(Action::Project(Some(draft.name.clone())));
            }
        }
    });
    if chosen && draft.versions != draft.original.1 {
        let names = crate::core::PROJECT_TOOLS
            .iter()
            .filter(|&&tool| draft.versions.get(tool) != draft.original.1.get(tool))
            .map(|s| tool_label(s))
            .collect::<Vec<_>>();
        ui.label(theme::small(
            format!("Saving updates shared versions now. Running services may restart for {}.", names.join(", ")),
            theme::led_warn(),
        ));
    }
}

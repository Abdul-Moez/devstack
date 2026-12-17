use super::*;
fn recipe_groups(recipes: &[crate::quickapp::Recipe]) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = vec![];
    for (i, r) in recipes.iter().enumerate() {
        let label = match r.name.split_whitespace().next() {
            Some(family @ ("Laravel" | "Symfony" | "CodeIgniter" | "Django" | "Flask")) => family,
            _ => &r.name,
        };
        if let Some((_, ids)) = groups.iter_mut().find(|(n, _)| n == label) {
            ids.push(i);
        } else {
            groups.push((label.to_owned(), vec![i]));
        }
    }
    groups
}

#[test]
fn grouping_preserves_recipe_indices() {
    let r:Vec<crate::quickapp::Recipe>=serde_json::from_str(r#"[{"name":"Laravel","type":"composer"},{"name":"Blank","type":"blank"},{"name":"Laravel starter kit: React","type":"composer"},{"name":"Laravel 11","type":"composer"}]"#).unwrap();
    assert_eq!(recipe_groups(&r), vec![("Laravel".into(), vec![0, 2, 3]), ("Blank".into(), vec![1])]);
}

fn recipe_hint(r: &crate::quickapp::Recipe) -> String {
    match r.kind.as_str() {
        "blank" => "An empty folder with an index.php".into(),
        "zip" if r.wordpress => "Latest WordPress, wp-config.php filled in".into(),
        "zip" => "Downloads and unpacks a starter".into(),
        "composer" => format!("composer create-project {}", r.package.as_deref().unwrap_or("")),
        "command" => r.command.clone().unwrap_or_default().replace("{name}", "<name>"),
        "python" => format!("A virtualenv with {}, and a dev server behind https://name.test", r.pip.join(", ")),
        other => other.to_string(),
    }
}

/// Tools a recipe needs, as (tool, label).
fn recipe_needs(r: &crate::quickapp::Recipe) -> &'static [(&'static str, &'static str)] {
    match r.kind.as_str() {
        "composer" | "command" => &[("php", "PHP"), ("composer", "Composer")],
        "python" => &[("python", "Python")],
        _ => &[],
    }
}

impl GuiApp {
    // ------------------------------------------------------------------ New project
    pub(in crate::gui) fn page_new_project(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        theme::page_header(
            ui,
            "New project",
            "Creates a folder in www with everything set up, then opens it in the browser.",
            |ui| {
                if theme::button(ui, Kind::Ghost, Some(icon::BACK), "Back to sites", true).clicked() {
                    actions.push(Action::Page("sites".into()));
                }
            },
        );
        ui.label(RichText::new("Project name").font(theme::strong(14.0)).color(theme::text()));
        ui.add_space(2.0);
        let name = self.new_name.trim().to_string();
        let exists = self.snap.sites.iter().any(|s| s.site.name.eq_ignore_ascii_case(&name));
        let invalid = !name.is_empty() && (!valid_name(&name) || exists);
        theme::field(ui, &mut self.new_name, 360.0, "my-project", invalid, false);
        let name = self.new_name.trim().to_string();
        let host = crate::sites::host_for(&name, &self.snap.template);
        let url = crate::sites::web_url(&host, self.snap.ssl_on, self.snap.web_port);
        let collision = self.snap.sites.iter().any(|s| s.site.host == host || s.site.aliases.contains(&host));
        let (hint, color) = if name.is_empty() {
            ("Letters, numbers, dots, dashes and underscores.".to_string(), theme::text_3())
        } else if !valid_name(&name) {
            ("Use letters, numbers, dots, dashes or underscores (no spaces).".to_string(), theme::led_err())
        } else if exists {
            (format!("www/{name} already exists."), theme::led_err())
        } else if !crate::sites::valid_host(&host) {
            ("Choose a name that produces a valid hostname.".into(), theme::led_err())
        } else if collision {
            (format!("{host} is already used by another site."), theme::led_err())
        } else {
            (format!("Creates www/{name} and opens at {url}"), theme::text_2())
        };
        ui.label(theme::small(hint, color));
        let name_ok = valid_name(&name) && !exists && !collision && crate::sites::valid_host(&host);

        theme::section(ui, "Starting point");
        let recipes = &self.snap.recipes;
        let groups = recipe_groups(recipes);
        let selected = self.new_recipe.as_ref().and_then(|n| recipes.iter().position(|r| &r.name == n));
        let mut group = selected.and_then(|i| groups.iter().position(|(_, ids)| ids.contains(&i)));
        ui.horizontal_wrapped(|ui| {
            for (i, (name, ids)) in groups.iter().enumerate() {
                if ui.selectable_label(group == Some(i), name).clicked() {
                    group = Some(i);
                    self.new_recipe = Some(recipes[ids[0]].name.clone());
                }
            }
        });
        if let Some((_, ids)) = group.and_then(|i| groups.get(i)) {
            if ids.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(theme::muted("Version or starter kit"));
                    egui::ComboBox::from_id_salt("recipe-variant")
                        .width(270.0)
                        .selected_text(self.new_recipe.as_deref().unwrap_or("Choose"))
                        .show_ui(ui, |ui| {
                            for i in ids {
                                let r = &recipes[*i];
                                ui.selectable_value(&mut self.new_recipe, Some(r.name.clone()), &r.name);
                            }
                        });
                });
            }
            if let Some(r) = recipes.iter().find(|r| Some(&r.name) == self.new_recipe.as_ref()) {
                ui.label(theme::muted(recipe_hint(r)));
            }
        }

        ui.add_space(16.0);
        let index = self.new_recipe.as_ref().and_then(|n| self.snap.recipes.iter().position(|r| &r.name == n));
        let recipe = index.and_then(|i| self.snap.recipes.get(i));
        let missing: Vec<(&str, &str)> = recipe
            .map(|r| {
                recipe_needs(r)
                    .iter()
                    .copied()
                    .filter(|(t, _)| self.snap.installed.get(*t).is_none_or(|(v, _)| v.is_empty()))
                    .collect()
            })
            .unwrap_or_default();
        let creating = self.jobs.is_pending("quickapp");
        ui.horizontal(|ui| {
            let ready = name_ok && recipe.is_some() && missing.is_empty() && !creating;
            let label = if creating { "Creating…" } else { "Create project" };
            let r = theme::button(ui, Kind::Primary, Some(icon::ADD), label, ready);
            if ready && r.clicked() {
                if let Some(i) = index {
                    actions.push(Action::CreateProject(i, name.clone()));
                }
            }
            if creating {
                ui.spinner();
            }
            if recipe.is_none() {
                ui.label(theme::faint("Pick a starting point above."));
            } else if let Some((tool, _)) = missing.first() {
                let names: Vec<&str> = missing.iter().map(|(_, l)| *l).collect();
                ui.label(RichText::new(format!("Needs {} first.", names.join(" and "))).color(theme::led_warn()));
                if theme::link(ui, "Install", 14.0).clicked() {
                    actions.push(Action::Page(format!("install:{tool}")));
                }
            } else if let Some(r) = recipe {
                let uses: Vec<String> = recipe_needs(r)
                    .iter()
                    .filter_map(|(t, l)| {
                        self.snap
                            .installed
                            .get(*t)
                            .and_then(|(_, a)| a.clone())
                            .map(|v| format!("{l} {}", parse_version(&v).unwrap_or(v)))
                    })
                    .collect();
                let db = if self.app().settings.bool("quick_app.create_database") && r.kind != "python" {
                    format!(" A database named {} is created when MySQL runs.", name.replace(['-', '.'], "_"))
                } else {
                    String::new()
                };
                if !uses.is_empty() || !db.is_empty() {
                    let lead = if uses.is_empty() { String::new() } else { format!("Uses {}.", uses.join(" and ")) };
                    ui.label(theme::small(format!("{lead}{db}"), theme::text_2()));
                }
            }
        });
        if creating {
            ui.add_space(12.0);
            theme::sheet().show(ui, |ui| {
                ui.set_width(ui.available_width());
                theme::row_frame().show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    for line in self.log.iter().skip(self.log.len().saturating_sub(10)) {
                        ui.label(RichText::new(line).font(theme::mono(12.0)).color(line_color(line)));
                    }
                });
            });
        }
    }
}

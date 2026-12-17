use super::*;

impl GuiApp {
    // ------------------------------------------------------------------ Settings
    pub(in crate::gui) fn page_settings(&mut self, ui: &mut Ui, actions: &mut Vec<Action>) {
        let app = self.jobs.app.clone();
        let probe = self.probe.clone();
        let prefs = self.prefs.get_or_insert_with(|| Prefs::load(&app));
        theme::page_header(ui, "Settings", "Saved in settings.json next to devstack.exe.", |_| {});
        if let Some(t) = theme::tabs(ui, &["General", "PHP", "Ports", "Backups", "Laragon", "Appearance"], prefs.tab) {
            prefs.tab = t;
        }
        ui.add_space(8.0);
        theme::sheet().show(ui, |ui| {
            ui.set_width(ui.available_width());
            prefs.form(ui, &probe);
            if prefs.tab == 3 && cfg!(windows) {
                theme::hairline(ui);
                let protected = app.secrets.protected();
                theme::set_row(
                    ui,
                    "Windows Credential Manager",
                    "Off uses Windows file encryption on save. Run ds secrets export before moving to another computer.",
                    None,
                    |ui| {
                        if theme::toggle(ui, protected, !prefs.dirty())
                            .on_hover_text("Save or discard pending settings first")
                            .clicked()
                        {
                            actions.push(Action::CredentialStorage(!protected));
                        }
                    },
                );
            }
        });
        if prefs.dirty() {
            theme::section(ui, "Review changes");
            for (key, value) in prefs.changes() {
                let previous = get_dotted(&prefs.original, &key);
                ui.label(theme::muted(format!("{key}    {previous} → {value}")));
                if matches!(key.as_str(), "ports.https" | "ports.http") {
                    let https = key == "ports.https";
                    let names = self
                        .snap
                        .sites
                        .iter()
                        .filter(|s| s.site.ssl == https)
                        .map(|s| s.site.host.as_str())
                        .collect::<Vec<_>>();
                    if !names.is_empty() {
                        ui.label(theme::faint(format!("Addresses change for {}", names.join(", "))));
                    }
                }
            }
            if prefs.token.trim() != prefs.token_original {
                ui.label(theme::muted("ngrok token changed (hidden)"));
            }
            if let Some(impact) = prefs.impact(&self.snap) {
                ui.label(theme::small(impact, theme::led_warn()));
            }
        }
        if prefs.tab == 5 && theme::link(ui, "Preview saved home page", 14.0).clicked() {
            actions.push(Action::Page(app.settings.str("appearance.home")));
        }
        ui.add_space(2.0);
    }

    /// The save bar under Settings while something changed.
    pub(in crate::gui) fn settings_bar(&mut self, ctx: &egui::Context, _actions: &mut Vec<Action>) {
        let Some(prefs) = self.prefs.as_ref().filter(|p| p.dirty()) else { return };
        let n = prefs.changes().len() + usize::from(prefs.token.trim() != prefs.token_original);
        let saving = self.jobs.is_pending("settings");
        let problems = prefs.problems();
        let (mut save, mut discard) = (false, false);
        egui::TopBottomPanel::bottom("settings-save").frame(theme::save_bar_frame()).show_separator_line(false).show(
            ctx,
            |ui| {
                theme::sides(
                    ui,
                    |ui| {
                        let text = if n == 1 {
                            "1 change not saved yet.".to_string()
                        } else {
                            format!("{n} changes not saved yet.")
                        };
                        ui.label(theme::muted(if saving { "Applying changes…".to_owned() } else { text }));
                    },
                    |ui| {
                        let r = theme::button(
                            ui,
                            Kind::Primary,
                            Some(icon::CHECK),
                            "Save changes",
                            !saving && problems.is_empty(),
                        );
                        if let Some((_, p)) = problems.first() {
                            r.on_hover_text(format!("Fix this first: {p}"));
                        } else if r.clicked() {
                            save = true;
                        }
                        if theme::button(ui, Kind::Ghost, None, "Discard", !saving).clicked() {
                            discard = true;
                        }
                    },
                );
            },
        );
        if save {
            let app = self.jobs.app.clone();
            let pending = prefs.clone();
            self.jobs.spawn_keyed("settings".into(), move |_, log| {
                pending.save(&app, log)?;
                Ok(Outcome::SettingsSaved(Box::new(pending)))
            });
        } else if discard {
            let app = self.jobs.app.clone();
            let tab = self.prefs.as_ref().map_or(0, |p| p.tab);
            let mut fresh = Prefs::load(&app);
            fresh.tab = tab;
            self.prefs = Some(fresh);
        }
        let _ = Page::Settings;
    }
}

// ------------------------------------------------------------------------- settings form
/// The Settings page's copy of the settings. Saving writes only the keys changed here
/// (`changed_keys`), so a setting changed elsewhere meanwhile (on Tools, with `ds`, by hand)
/// is never overwritten by this copy.
#[derive(Clone)]
pub struct Prefs {
    v: Value,
    original: Value,
    token: String,
    token_original: String,
    show_token: bool,
    pub tab: usize,
    /// A Laragon folder found on this computer (for the Laragon tab).
    laragon_found: Option<PathBuf>,
    /// Text being typed into number fields (key -> text), so half-typed input survives frames.
    texts: HashMap<String, String>,
    /// MB / GB per size field.
    units: HashMap<String, String>,
    /// Whether the Laragon folder holds laragon.exe (checked when it is chosen, not per frame).
    laragon_ok: bool,
}

const SIZE_KEYS: &[&str] = &["php.memory_limit", "php.upload_max_filesize", "php.post_max_size"];

/// "512M" -> (512, "MB"); None for anything else (-1, "128K", bytes).
fn split_size(s: &str) -> Option<(u64, &'static str)> {
    let s = s.trim();
    let (num, unit) = match s.char_indices().last()? {
        (i, 'M' | 'm') => (&s[..i], "MB"),
        (i, 'G' | 'g') => (&s[..i], "GB"),
        _ => return None,
    };
    num.parse().ok().map(|n| (n, unit))
}

fn size_mb(s: &str) -> Option<u64> {
    split_size(s).map(|(n, u)| if u == "GB" { n.saturating_mul(1024) } else { n })
}

/// (label, port keys) on the Ports tab, in this order; other keys follow.
const PORT_ROWS: &[(&str, &str, &[&str])] = &[
    ("HTTP", "", &["http"]),
    ("HTTPS", "", &["https"]),
    ("MySQL", "", &["mysql"]),
    ("PostgreSQL", "", &["postgresql"]),
    ("MongoDB", "", &["mongodb"]),
    ("Redis", "", &["redis"]),
    ("Memcached", "", &["memcached"]),
    ("Mailpit", "Mail in, and the inbox page", &["mailpit_smtp", "mailpit_ui"]),
    (
        "php-cgi pool",
        "First port of the main pool, and the one to fall back to when it's taken",
        &["php", "php_fallback"],
    ),
];

/// (key, lo, hi) of the number fields, for validation.
const NUMBERS: &[(&str, u64, u64)] = &[
    ("php.max_execution_time", 0, 86_400),
    ("php.children", 4, 64),
    ("php.site_children", 1, 32),
    ("backup.interval_hours", 1, 168),
    ("backup.keep", 1, 100),
];

impl Prefs {
    pub fn load(app: &App) -> Self {
        let v = app.settings.snapshot();
        let token = app.secrets.str("ngrok_authtoken");
        let mut units = HashMap::new();
        let mut texts = HashMap::new();
        for k in SIZE_KEYS {
            if let Some((n, u)) = get_dotted(&v, k).as_str().and_then(split_size) {
                units.insert(k.to_string(), u.to_string());
                texts.insert(k.to_string(), n.to_string());
            }
        }
        let dir = get_dotted(&v, "laragon_dir").as_str().unwrap_or("").to_string();
        Prefs {
            original: v.clone(),
            laragon_ok: !dir.is_empty() && crate::laragon::looks_like_laragon(Path::new(&dir)),
            v,
            token_original: token.clone(),
            token,
            show_token: false,
            tab: 0,
            laragon_found: crate::laragon::detect(app),
            texts,
            units,
        }
    }

    fn changes(&self) -> Vec<(String, Value)> {
        changed_keys(&self.original, &self.v, PREF_KEYS)
    }

    pub fn dirty(&self) -> bool {
        !self.changes().is_empty() || self.token.trim() != self.token_original
    }

    fn get(&self, key: &str) -> Value {
        get_dotted(&self.v, key)
    }

    fn set(&mut self, key: &str, val: Value) {
        set_dotted(&mut self.v, key, val);
    }

    /// (key, what's wrong) for every field that can't be saved as it is.
    fn problems(&self) -> Vec<(String, String)> {
        let mut out = vec![];
        if let Some(p) = crate::sites::template_problem(self.get("hostname_template").as_str().unwrap_or("")) {
            out.push(("hostname_template".into(), p.to_string()));
        }
        for k in SIZE_KEYS {
            let ok = self.get(k).as_str().is_some_and(crate::configs::valid_size);
            if !ok {
                out.push((k.to_string(), "Use a number, for example 512 MB.".into()));
            }
        }
        let up = self.get("php.upload_max_filesize").as_str().and_then(size_mb);
        let post = self.get("php.post_max_size").as_str().and_then(size_mb);
        if let (Some(u), Some(p)) = (up, post) {
            if p < u {
                out.push((
                    "php.post_max_size".into(),
                    format!("Has to be at least as large as the largest upload ({}).", human_mb(u)),
                ));
            }
        }
        for (k, lo, hi) in NUMBERS {
            if let Some(t) = self.texts.get(*k) {
                if !t.trim().parse::<u64>().is_ok_and(|n| (*lo..=*hi).contains(&n)) {
                    out.push((k.to_string(), format!("Use a number from {lo} to {hi}.")));
                }
            }
        }
        let mut seen: HashMap<u64, String> = HashMap::new();
        if let Some(o) = self.get("ports").as_object() {
            for k in o.keys() {
                let key = format!("ports.{k}");
                let t = self.texts.get(&key).cloned().unwrap_or_else(|| o[k].to_string());
                match t.trim().parse::<u64>() {
                    Ok(n) if (1..=65535).contains(&n) => {
                        if let Some(other) = seen.insert(n, k.clone()) {
                            out.push((key, format!("{n} is also used for {}.", other.replace('_', " "))));
                        }
                    }
                    _ => out.push((key, "Use a port from 1 to 65535.".into())),
                }
            }
        }
        out
    }

    fn problem(&self, key: &str) -> Option<String> {
        self.problems().into_iter().find(|(k, _)| k == key).map(|(_, p)| p)
    }

    fn check(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str) {
        let on = self.get(key).as_bool().unwrap_or(false);
        theme::set_row(ui, title, desc, None, |ui| {
            if theme::toggle(ui, on, true).clicked() {
                self.set(key, json!(!on));
            }
        });
    }

    fn text(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, width: f32, data: bool) {
        let mut s = self.get(key).as_str().map(str::to_string).unwrap_or_default();
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        theme::set_row(ui, title, desc, msg, |ui| {
            if theme::field(ui, &mut s, width, "", problem.is_some(), data).changed() {
                self.set(key, json!(s));
            }
        });
    }

    /// A number field that keeps what is typed; the setting changes when it is valid.
    fn num_field(&mut self, ui: &mut Ui, key: &str, lo: u64, hi: u64, width: f32) {
        let current = self.get(key).as_u64().unwrap_or(lo);
        let text = self.texts.entry(key.to_string()).or_insert_with(|| current.to_string());
        let bad = !text.trim().parse::<u64>().is_ok_and(|n| (lo..=hi).contains(&n));
        let r = ui.add(
            egui::TextEdit::singleline(text)
                .desired_width(width)
                .margin(Margin::symmetric(10, 7))
                .horizontal_align(Align::Max),
        );
        if bad {
            ui.painter().rect_stroke(r.rect, 7, egui::Stroke::new(1.0_f32, theme::led_err()), egui::StrokeKind::Inside);
        }
        if r.changed() {
            if let Ok(n) = text.trim().parse::<u64>() {
                if (lo..=hi).contains(&n) {
                    set_dotted(&mut self.v, key, json!(n));
                }
            }
        }
    }

    fn num(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, (lo, hi): (u64, u64), unit: &str) {
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        theme::set_row(ui, title, desc, msg, |ui| {
            if !unit.is_empty() {
                ui.label(theme::muted(unit));
            }
            self.num_field(ui, key, lo, hi, 72.0);
        });
    }

    /// A PHP size as a number and MB / GB. A value in another form (-1, 128K) gets a plain
    /// text field instead, so it is never rewritten.
    fn size(&mut self, ui: &mut Ui, title: &str, setting: &str, key: &str) {
        let problem = self.problem(key);
        let msg = problem.as_deref().map(|p| (Msg::Bad, p));
        if !self.units.contains_key(key) {
            self.text(ui, title, setting, key, 120.0, true);
            return;
        }
        theme::set_row(ui, title, setting, msg, |ui| {
            let before = self.units.get(key).cloned().unwrap_or_else(|| "MB".into());
            let mut unit = before.clone();
            egui::ComboBox::from_id_salt(("unit", key)).selected_text(&unit).width(56.0).show_ui(ui, |ui| {
                for u in ["MB", "GB"] {
                    ui.selectable_value(&mut unit, u.to_string(), u);
                }
            });
            let unit_changed = unit != before;
            let text = self.texts.entry(key.to_string()).or_default();
            let r = ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(72.0)
                    .margin(Margin::symmetric(10, 7))
                    .horizontal_align(Align::Max),
            );
            let value = format!("{}{}", text.trim(), if unit == "GB" { "G" } else { "M" });
            let bad = !text.trim().parse::<u64>().is_ok_and(|n| n > 0);
            if bad || problem.is_some() {
                ui.painter().rect_stroke(
                    r.rect,
                    7,
                    egui::Stroke::new(1.0_f32, theme::led_err()),
                    egui::StrokeKind::Inside,
                );
            }
            self.units.insert(key.to_string(), unit);
            // Only when the user typed or picked something: a value stored as "512m" stays
            // as it is until then, instead of showing up as a change that nobody made.
            if r.changed() || unit_changed {
                set_dotted(&mut self.v, key, if bad { json!(text.trim()) } else { json!(value) });
            }
        });
    }

    fn choice(&mut self, ui: &mut Ui, title: &str, desc: &str, key: &str, options: &[(&str, &str)]) {
        let cur = self.get(key).as_str().unwrap_or("").to_string();
        let selected = options.iter().position(|(v, _)| *v == cur).unwrap_or(0);
        let labels: Vec<&str> = options.iter().map(|(_, l)| *l).collect();
        theme::set_row(ui, title, desc, None, |ui| {
            if let Some(i) = theme::segmented(ui, &labels, selected, true) {
                self.set(key, json!(options[i].0));
            }
        });
    }

    fn form(&mut self, ui: &mut Ui, probe: &Probe) {
        match self.tab {
            0 => {
                self.text(
                    ui,
                    "Host name",
                    "{name} is the folder name. A folder called shop opens at shop.test",
                    "hostname_template",
                    220.0,
                    true,
                );
                theme::hairline(ui);
                let www = self.get("www_dir").as_str().unwrap_or("").to_string();
                let mut browse = false;
                let desc = if www.is_empty() { "www next to devstack.exe".to_string() } else { www.clone() };
                theme::set_row(ui, "Projects folder", &desc, None, |ui| {
                    if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Choose…", true).clicked() {
                        browse = true;
                    }
                    if !www.is_empty() && theme::button_sm(ui, Kind::Ghost, None, "Use default", true).clicked() {
                        self.set("www_dir", json!(""));
                    }
                });
                if browse {
                    // The native folder dialog is modal by design; it waits for the user only.
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.set("www_dir", json!(d.display().to_string()));
                    }
                }
                theme::hairline(ui);
                self.text(ui, "Editor", "Opens config files; empty means Notepad", "editor", 220.0, true);
                theme::hairline(ui);
                self.choice(
                    ui,
                    "Terminal",
                    "Used by the Terminal buttons",
                    "terminal",
                    &[("cmd", "cmd"), ("powershell", "PowerShell"), ("pwsh", "pwsh"), ("wt", "Windows Terminal")],
                );
                theme::hairline(ui);
                self.check(ui, "Start everything when devstack opens", "", "start_all_on_launch");
                theme::hairline(ui);
                self.check(ui, "Run when Windows starts", "Starts hidden in the tray", "run_on_startup");
                theme::hairline(ui);
                self.check(
                    ui,
                    "Keep running in the tray",
                    "Closing the window hides it instead of quitting",
                    "minimize_to_tray",
                );
                theme::hairline(ui);
                self.check(ui, "Stop services on exit", "", "stop_all_on_exit");
            }
            1 => {
                self.size(ui, "Memory limit", "memory_limit", "php.memory_limit");
                theme::hairline(ui);
                self.size(ui, "Largest upload", "upload_max_filesize", "php.upload_max_filesize");
                theme::hairline(ui);
                self.size(ui, "Largest form post", "post_max_size", "php.post_max_size");
                theme::hairline(ui);
                self.num(
                    ui,
                    "Time limit",
                    "max_execution_time · 0 means no limit",
                    "php.max_execution_time",
                    (0, 86_400),
                    "seconds",
                );
                theme::hairline(ui);
                self.text(
                    ui,
                    "Timezone",
                    "date.timezone, for example Asia/Karachi or Europe/London",
                    "php.timezone",
                    200.0,
                    false,
                );
                theme::hairline(ui);
                self.choice(
                    ui,
                    "Build for new installs",
                    "Thread-safe works inside Apache; the other runs as php-cgi",
                    "php.build",
                    &[("ts", "Thread-safe"), ("nts", "Non-thread-safe")],
                );
                theme::hairline(ui);
                self.num(
                    ui,
                    "php-cgi processes for the main PHP",
                    "Used with Nginx; each handles one request at a time. 4 to 64.",
                    "php.children",
                    (4, 64),
                    "",
                );
                theme::hairline(ui);
                self.num(
                    ui,
                    "php-cgi processes for a site's own PHP",
                    "For each extra version a site uses. 1 to 32.",
                    "php.site_children",
                    (1, 32),
                    "",
                );
                theme::hairline(ui);
                self.check(ui, "Add new patch releases", "Checked once a day", "php.auto_update");
                theme::hairline(ui);
                self.check(
                    ui,
                    "Switch to them too",
                    "Otherwise the new patch waits in the version list",
                    "php.auto_switch",
                );
            }
            2 => {
                let keys: Vec<String> =
                    self.get("ports").as_object().map(|o| o.keys().cloned().collect()).unwrap_or_default();
                let mut rows: Vec<(String, String, Vec<String>)> = PORT_ROWS
                    .iter()
                    .filter(|(_, _, ks)| ks.iter().all(|k| keys.iter().any(|x| x == k)))
                    .map(|(l, d, ks)| (l.to_string(), d.to_string(), ks.iter().map(|k| k.to_string()).collect()))
                    .collect();
                for k in &keys {
                    if !PORT_ROWS.iter().any(|(_, _, ks)| ks.contains(&k.as_str())) {
                        rows.push((k.replace('_', " "), String::new(), vec![k.clone()]));
                    }
                }
                for (i, (label, desc, ks)) in rows.iter().enumerate() {
                    if i > 0 {
                        theme::hairline(ui);
                    }
                    let problem = ks.iter().find_map(|k| self.problem(&format!("ports.{k}")));
                    let busy = ks.iter().find_map(|k| {
                        let p = self.get(&format!("ports.{k}")).as_u64().and_then(|p| u16::try_from(p).ok())?;
                        probe.busy_ports.get(&p).map(|owner| format!("{p} is in use right now by {owner}."))
                    });
                    let msg = match (&problem, &busy) {
                        (Some(p), _) => Some((Msg::Bad, p.as_str())),
                        (None, Some(b)) => Some((Msg::Warn, b.as_str())),
                        _ => None,
                    };
                    theme::set_row(ui, label, desc, msg, |ui| {
                        for k in ks.iter().rev() {
                            self.num_field(ui, &format!("ports.{k}"), 1, 65535, 80.0);
                        }
                    });
                }
            }
            4 => self.laragon_form(ui),
            5 => {
                self.choice(
                    ui,
                    "Home page",
                    "Shown when the window opens",
                    "appearance.home",
                    &[("projects", "Projects"), ("services", "Services"), ("sites", "Sites")],
                );
                theme::hairline(ui);
                self.choice(
                    ui,
                    "Theme",
                    "System follows Windows",
                    "appearance.theme",
                    &[("system", "System"), ("light", "Light"), ("dark", "Dark")],
                );
                theme::hairline(ui);
                self.choice(
                    ui,
                    "Accent",
                    "Primary buttons and selections",
                    "appearance.accent",
                    &[("orange", "Orange"), ("blue", "Blue"), ("teal", "Teal")],
                );
                theme::hairline(ui);
                self.choice(
                    ui,
                    "Row spacing",
                    "Project, service and settings rows",
                    "appearance.density",
                    &[("comfortable", "Comfortable"), ("compact", "Compact")],
                );
            }
            _ => {
                self.check(ui, "Back up databases automatically", "Only databases that are running", "backup.enabled");
                theme::hairline(ui);
                self.num(ui, "How often", "Hours between backups", "backup.interval_hours", (1, 168), "every … hours");
                theme::hairline(ui);
                self.num(ui, "How many to keep", "Older backups are deleted", "backup.keep", (1, 100), "backups");
                theme::hairline(ui);
                self.check(
                    ui,
                    "New project creates a database",
                    "Named after the project, when MySQL is running",
                    "quick_app.create_database",
                );
                theme::hairline(ui);
                self.check(ui, "New project opens the browser", "", "quick_app.open_browser");
                theme::hairline(ui);
                self.check(ui, "Require checksums", "Block packages and ZIP recipes without a publisher checksum or a trusted URL in usr/checksums.json.", "downloads.require_checksum");
                theme::hairline(ui);
                self.check(ui, "Keep cacert.pem up to date", "The CA bundle PHP and Composer use", "updates.cacert");
                theme::hairline(ui);
                let mut token = self.token.clone();
                let show = self.show_token;
                let mut toggle = false;
                theme::set_row(ui, "ngrok authtoken", "For Share; free at dashboard.ngrok.com", None, |ui| {
                    if theme::button_sm(ui, Kind::Ghost, None, if show { "Hide" } else { "Show" }, true).clicked() {
                        toggle = true;
                    }
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut token)
                            .password(!show)
                            .desired_width(240.0)
                            .margin(Margin::symmetric(10, 7))
                            .font(theme::mono(13.0)),
                    );
                    if r.changed() {
                        self.token = token.clone();
                    }
                });
                if toggle {
                    self.show_token = !self.show_token;
                }
            }
        }
    }

    fn laragon_form(&mut self, ui: &mut Ui) {
        let dir = self.get("laragon_dir").as_str().unwrap_or("").to_string();
        let set = self.laragon_ok;
        let mut pick = false;
        let found = self.laragon_found.clone().filter(|f| f.display().to_string() != dir);
        let desc = if set {
            dir.clone()
        } else if dir.is_empty() {
            "Not set".to_string()
        } else {
            format!("{dir} (no laragon.exe there)")
        };
        let mut use_found = None;
        theme::set_row(ui, "Laragon folder", &desc, None, |ui| {
            if theme::button_sm(ui, Kind::Secondary, Some(icon::FOLDER), "Choose…", true).clicked() {
                pick = true;
            }
            if let Some(f) = &found {
                if theme::button_sm(ui, Kind::Secondary, None, &format!("Use {}", f.display()), true).clicked() {
                    use_found = Some(f.clone());
                }
            }
        });
        if pick {
            if let Some(d) = rfd::FileDialog::new().pick_folder() {
                use_found = Some(d);
            }
        }
        if let Some(d) = use_found {
            self.laragon_ok = crate::laragon::looks_like_laragon(&d);
            self.set("laragon_dir", json!(d.display().to_string()));
        }
        let www = Path::new(&dir).join("www").display().to_string();
        let uses_www = set && self.get("www_dir").as_str() == Some(www.as_str());
        theme::hairline(ui);
        let www_desc = format!("Projects folder: {}", if set { www.as_str() } else { "Laragon's www" });
        theme::set_row(ui, "Use its projects", &www_desc, None, |ui| {
            if theme::toggle(ui, uses_www, set).clicked() {
                self.set("www_dir", json!(if uses_www { String::new() } else { www.clone() }));
            }
        });
        for (title, desc, key) in [
            ("Use its installed versions", "Laragon's PHP, MySQL/MariaDB, Node.js and Python appear next to devstack's, used in place.", "laragon.versions"),
            ("Use its databases", "Each MySQL/MariaDB version opens Laragon's data folder for that version (mysql-8 holds 8.0).", "laragon.data"),
            (
                "Let other versions upgrade its databases",
                "Off: only Laragon's own builds open Laragon's databases. A newer build upgrades the files, and Laragon may then refuse to open them.",
                "laragon.allow_upgrade",
            ),
        ] {
            theme::hairline(ui);
            let on = self.get(key).as_bool().unwrap_or(false);
            theme::set_row(ui, title, desc, None, |ui| {
                if theme::toggle(ui, on, set).clicked() {
                    self.set(key, json!(!on));
                }
            });
        }
        theme::hairline(ui);
        theme::row_frame().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::light(ui, Light::Warn);
                ui.label(theme::small(
                    "Don't run Laragon and devstack at the same time: they share ports and database folders.",
                    theme::text_2(),
                ));
            });
        });
    }

    fn impact(&self, snap: &crate::gui::Snapshot) -> Option<String> {
        let changes = self.changes();
        let keys = changes.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>();
        let web = keys.iter().any(|k| {
            k.starts_with("php.")
                || k.starts_with("laragon")
                || matches!(*k, "hostname_template" | "www_dir" | "ports.http" | "ports.https")
        });
        let mut affected = vec![];
        for row in snap.rows.iter().filter(|r| r.up()) {
            if (web && (row.id == snap.web || row.id == "php"))
                || keys.iter().any(|k| k.strip_prefix("ports.").is_some_and(|p| p.starts_with(&row.id)))
            {
                affected.push(row.name.clone());
            }
        }
        (!affected.is_empty()).then(|| format!("May restart or reload {}", affected.join(", ")))
    }

    pub(in crate::gui) fn acknowledge(&mut self, saved: Self, app: &App) {
        let tab = self.tab;
        if self.v == saved.v && self.token == saved.token && self.texts == saved.texts {
            *self = Self::load(app);
            self.tab = tab;
        } else {
            self.original = saved.v;
            self.token_original = saved.token.trim().to_owned();
        }
    }

    fn save(&self, app: &App, log: crate::Log) -> Result<()> {
        if let Some((_, problem)) = self.problems().first() {
            anyhow::bail!("{problem}");
        }
        let token =
            (self.token.trim() != self.token_original).then_some((self.token_original.as_str(), self.token.trim()));
        app.apply_preferences(&self.original, &self.changes(), token, log)
    }
}
fn human_mb(mb: u64) -> String {
    if mb >= 1024 && mb.is_multiple_of(1024) {
        format!("{} GB", mb / 1024)
    } else {
        format!("{mb} MB")
    }
}

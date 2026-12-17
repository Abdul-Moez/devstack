//! In-memory window checks. No servers, project directories or native windows.
use super::*;

fn sample() -> Snapshot {
    let mut snap = Snapshot {
        web: "apache".into(),
        web_port: 8443,
        ssl_on: true,
        php: vec![PhpInfo {
            version: "php-8.4.14-ts".into(),
            number: "8.4.14".into(),
            thread_safe: true,
            extensions: vec![],
        }],
        ..Default::default()
    };
    snap.workspace.pinned.push("shop".into());
    snap.recent = vec!["legacy".into(), "docs".into()];
    for (id, label, up) in
        [("apache", "Apache", true), ("mysql", "MySQL", true), ("redis", "Redis", false), ("mailpit", "Mailpit", true)]
    {
        snap.rows.push(Row {
            id: id.into(),
            name: label.into(),
            tool: id.into(),
            status: if up { "running" } else { "stopped" }.into(),
            enabled: up,
            installed: true,
            ..Default::default()
        });
    }
    for (name, pin, requires) in [
        ("shop", None, vec!["mysql"]),
        ("legacy", Some("php-7.4.33-ts"), vec!["mysql"]),
        ("docs", None, vec![]),
        ("inventory", None, vec!["mysql", "redis"]),
    ] {
        let site = Site {
            name: name.into(),
            host: format!("{name}.test"),
            web_port: 8443,
            ssl: true,
            php: pin.map(String::from),
            proxy: None,
            port: None,
            path: PathBuf::new(),
            docroot: PathBuf::new(),
            docroot_rel: None,
            aliases: vec![],
            cert: String::new(),
            key: String::new(),
            versions: Default::default(),
            env: vec![],
        };
        snap.sites.push(SiteInfo {
            site,
            stack: vec!["PHP"],
            requirements: requires.into_iter().map(String::from).collect(),
            env_files: vec![],
            proxy_up: true,
            htaccess_php: false,
            hint: None,
            has_public: true,
        });
    }
    snap.pools.push(PoolRow {
        version: "php-7.4.33-ts".into(),
        number: "7.4.33".into(),
        sites: vec!["legacy.test".into()],
        ports: vec![11000, 11001],
        running: true,
    });
    snap
}

fn draw(page: Page, width: f32, height: f32, theme: &str, density: &str) -> (egui::Context, egui::FullOutput) {
    let ctx = egui::Context::default();
    let app = Arc::new(App::preview(theme, density));
    let mut gui = GuiApp::build_view(&ctx, 0, app, false, None, false, Some(sample()));
    gui.page = page;
    if page == Page::Sites {
        gui.selected = Some("shop".into());
        let mut draft = pages::SiteDraft::default();
        draft.name = "shop".into();
        gui.draft = Some(draft);
    }
    let mut result = egui::FullOutput::default();
    for i in 0..4 {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, height))),
            time: Some(i as f64 * 0.1),
            ..Default::default()
        };
        gui.last_refresh = Instant::now();
        result.append(ctx.run(input, |c| gui.frame(c)));
    }
    (ctx, result)
}

#[cfg(windows)]
#[test]
#[ignore = "requires a Windows desktop with a notification area"]
fn native_tray_icon_lifecycle() {
    let ctx = egui::Context::default();
    let gui =
        GuiApp::build_view(&ctx, 0, Arc::new(App::preview("dark", "comfortable")), false, None, false, Some(sample()));
    tray::create(gui.jobs.clone()).unwrap();
    assert!(tray::exists());
    tray::set_running(false);
    tray::set_running(true);
    tray::set_exiting();
    tray::remove();
    assert!(!tray::exists());
}

#[test]
fn projects_fit_the_supported_window_sizes() {
    for (w, h, theme, density) in
        [(940., 620., "light", "compact"), (1140., 760., "dark", "comfortable"), (940., 620., "dark", "comfortable")]
    {
        let (ctx, out) = draw(Page::Projects, w, h, theme, density);
        assert_eq!(ctx.style().visuals.dark_mode, theme == "dark");
        let mut labels = vec![];
        for shape in &out.shapes {
            if let egui::Shape::Text(t) = &shape.shape {
                let label = t.galley.text();
                labels.push(label);
                if matches!(label, "shop.test" | "New project" | "Customize" | "Start & open" | "Settings") {
                    let rect = t.visual_bounding_rect();
                    assert!(
                        rect.right() <= w + 1.0
                            && rect.bottom() <= h + 1.0
                            && shape.clip_rect.expand(2.).contains_rect(rect),
                        "{label} clipped at {w}×{h}: {rect:?} inside {:?}",
                        shape.clip_rect
                    );
                }
            }
        }
        assert!(labels.contains(&"Projects") && labels.contains(&"shop.test") && labels.contains(&"Customize"));
    }
}

#[test]
fn service_health_is_independent_of_start_all_membership() {
    let mut snap = sample();
    assert_eq!(snap.health(&snap.sites[3]).1, Light::Off);
    snap.rows[2].status = "running".into();
    assert_eq!(snap.health(&snap.sites[3]).1, Light::On);
    assert_eq!(snap.health(&snap.sites[1]).1, Light::On);
    snap.pools[0].running = false;
    assert_ne!(snap.health(&snap.sites[1]).1, Light::On);
}

#[test]
fn compact_workflows_keep_primary_controls_visible() {
    for (page, labels) in [
        (Page::Overview, vec!["Start once", "Services"]),
        (Page::Sites, vec!["shop.test", "Terminal", "Web folder"]),
        (Page::NewProject, vec!["Starting point", "Create project"]),
        (Page::Databases, vec!["Backup history", "Database tools"]),
    ] {
        let (_, out) = draw(page, 940., 620., "light", "compact");
        for label in labels {
            let visible = out.shapes.iter().any(|s| {
                if let egui::Shape::Text(t) = &s.shape {
                    if t.galley.text() == label {
                        return s.clip_rect.expand(2.).contains_rect(t.visual_bounding_rect());
                    }
                }
                false
            });
            assert!(visible, "Missing or clipped {label} on {page:?}");
        }
    }
}

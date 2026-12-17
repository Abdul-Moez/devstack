//! Integration checks with disposable data, a private hosts file and no installed servers.
use devstack::{core::App, database, sites, util};
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

mod support;

struct Fixture {
    app: App,
    root: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let root = support::temp_root();
        let app = App::new(Some(root.clone())).unwrap();
        app.settings.set("updates.cacert", json!(false)).unwrap();
        app.settings.set("ssl", json!(false)).unwrap();
        fs::write(root.join("hosts"), "127.0.0.1 localhost\n").unwrap();
        Self { app, root }
    }

    fn dir(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    fn ds(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_ds"))
            .arg("--root")
            .arg(&self.root)
            .env("DEVSTACK_HOSTS", self.root.join("hosts"))
            .env("TEMP", &self.root)
            .env("TMP", &self.root)
            .env("TMPDIR", &self.root)
            .args(args)
            .output()
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn unrelated_and_legacy_directories_are_never_pruned() {
    let f = Fixture::new();
    let base = f.dir("backup/mysql");
    let dump = f.dir("backup/mysql/20261201-090000");
    fs::write(dump.join("shop.sql"), "SELECT 1;").unwrap();
    for name in ["001-archive", "manual-notes", "personal-incomplete", "20261202-090000", "20261203-090000.partial"] {
        fs::write(f.dir(&format!("backup/mysql/{name}")).join("notes.txt"), "keep me").unwrap();
    }
    assert_eq!(database::newest_backup(&base), Some(dump));
    database::prune(&base, 1);
    database::prune_incomplete(&base, 0);
    assert_eq!(fs::read_dir(&base).unwrap().count(), 6);
}

#[test]
fn an_invalid_pin_preserves_every_byte_of_the_previous_edit() {
    let f = Fixture::new();
    f.dir("www/shop");
    fs::write(f.dir("bin/php/php-8.4.0-ts").join(util::exe("php-cgi")), "").unwrap();
    let path = f.root.join("usr/sites.json");
    let before = r#"{"shop":{"versions":{"php":"php-8.4.0-ts","mysql":"mysql-8.4.4"},"aliases":["demo.test"]}}"#;
    fs::write(&path, before).unwrap();
    let result = f.ds(&["site", "shop", "php", "php-7.4.33-ts"]);
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("installed"));
    assert_eq!(fs::read_to_string(path).unwrap(), before);
}

#[test]
fn broken_preferences_and_non_utf8_overrides_survive_a_write() {
    let f = Fixture::new();
    let settings = f.app.settings.path();
    let old = f.app.settings.snapshot();
    fs::write(settings, r#"{"editor":"unfinished","#).unwrap();
    assert!(f.app.settings.set("ssl", json!(true)).is_err());
    assert_eq!(fs::read_to_string(settings).unwrap(), r#"{"editor":"unfinished","#);
    assert_eq!(f.app.settings.snapshot(), old);
    let overrides = f.root.join("usr/sites.json");
    let bytes = [0xff, 0xfe, b'{', 0, b'}', 0];
    fs::write(&overrides, bytes).unwrap();
    assert!(sites::set_env(&f.app, "shop", &[("APP_ENV".into(), "dev".into())]).is_err());
    assert_eq!(fs::read(overrides).unwrap(), bytes);
}

#[test]
fn simultaneous_cli_edits_keep_both_sites() {
    let f = Fixture::new();
    f.dir("www/shop");
    f.dir("www/docs");
    let start = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        for name in ["shop", "docs"] {
            let (f, start) = (&f, &start);
            scope.spawn(move || {
                start.wait();
                let out = f.ds(&["site", name, "env", &format!("APP_ENV={name}")]);
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            });
        }
    });
    let overrides = util::load_json(&f.root.join("usr/sites.json")).unwrap();
    for name in ["shop", "docs"] {
        assert_eq!(overrides[name]["env"]["APP_ENV"], name);
    }
}

#[test]
fn discovered_sites_use_the_configured_port_and_report_conflicts() {
    let f = Fixture::new();
    f.dir("www/my-blog");
    f.dir("www/my_blog");
    f.app.settings.set("ports.http", json!(8080)).unwrap();
    let (found, skipped) = sites::discover_all(&f.app);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].url(), "http://my-blog.test:8080");
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0].reason.contains("my-blog.test"));
    f.app.settings.set("ports.https", json!(8443)).unwrap();
    f.app.settings.set("ssl", json!(true)).unwrap();
    assert_eq!(f.app.sites()[0].url(), "https://my-blog.test:8443");
}

#[test]
fn reload_rejection_switch_rollback_and_empty_backup_on_native_cli() {
    let f = Fixture::new();
    let stub = f.root.join(util::exe("stub"));
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let status = Command::new(rustc)
        .env("TEMP", &f.root)
        .env("TMP", &f.root)
        .env("TMPDIR", &f.root)
        .args(["--edition=2021", "tests/support/service.rs", "-o"])
        .arg(&stub)
        .status()
        .unwrap();
    assert!(status.success());
    let old = f.dir("bin/nginx/nginx-1.28.0");
    let new = f.dir("bin/nginx/nginx-1.29.0");
    for dir in [&old, &new] {
        fs::copy(&stub, dir.join(util::exe("nginx"))).unwrap();
    }
    let port = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap().local_addr().unwrap().port();
    fs::write(old.join("port"), port.to_string()).unwrap();
    f.app.settings.set("ports.http", json!(port)).unwrap();
    f.app.settings.set("web_server", json!("nginx")).unwrap();
    f.app.settings.set("versions.nginx", json!("nginx-1.28.0")).unwrap();
    let start = f.ds(&["start", "nginx"]);
    assert!(start.status.success(), "{start:?}");
    fs::write(old.join("reject"), "").unwrap();
    f.app.state.put("config_dirty", json!(["nginx"])).unwrap();
    let reload = f.ds(&["reload"]);
    assert!(!reload.status.success());
    assert!(String::from_utf8_lossy(&reload.stderr).contains("simulated config rejection"));
    assert_eq!(f.app.state.value("config_dirty"), json!(["nginx"]));

    fs::remove_file(old.join("reject")).unwrap();
    fs::write(new.join("reject"), "").unwrap();
    let switch = f.ds(&["use", "nginx", "nginx-1.29.0"]);
    assert!(!switch.status.success());
    assert!(String::from_utf8_lossy(&switch.stderr).contains("simulated config rejection"));
    f.app.settings.load().unwrap();
    assert_eq!(f.app.settings.str("versions.nginx"), "nginx-1.28.0");
    assert!(f.app.svc("nginx").running(&f.app));
    // Also exercise a failure after preflight, when the old process is already stopped.
    fs::remove_file(new.join("reject")).unwrap();
    fs::write(new.join("exit-early"), "").unwrap();
    let start_failure = f.ds(&["use", "nginx", "nginx-1.29.0"]);
    assert!(!start_failure.status.success());
    f.app.settings.load().unwrap();
    assert_eq!(f.app.settings.str("versions.nginx"), "nginx-1.28.0");
    assert!(f.app.svc("nginx").running(&f.app));
    assert!(f.ds(&["stop", "nginx"]).status.success());

    // A failed process-registration write must tear down the spawned service.
    let state = f.root.join("tmp/state.json");
    let before = fs::read(&state).unwrap();
    fs::write(&state, b"{").unwrap();
    let failed = f.app.svc("nginx").start(&f.app, &|_| {}).unwrap_err();
    assert!(format!("{failed:#}").contains("Could not record"));
    assert!(!devstack::procs::port_open(port));
    assert_eq!(fs::read(&state).unwrap(), b"{");
    fs::write(state, before).unwrap();

    let bin = f.dir("bin/mysql/mysql-8.4.1/bin");
    fs::write(bin.join(util::exe("mysqld")), "").unwrap();
    fs::copy(stub, bin.join(util::exe("mysql"))).unwrap();
    // Only liveness is checked for a backup. No server is started or stopped here.
    f.app.state.set_procs("mysql", &[devstack::procs::record(std::process::id())]).unwrap();
    let backup = f.ds(&["db", "backup"]);
    assert!(backup.status.success(), "{backup:?}");
    assert!(String::from_utf8_lossy(&backup.stdout).contains("No databases to back up"));
    assert!(f.app.state.value("last_backup").is_null());
    assert!(database::newest_backup(&f.root.join("backup/mysql")).is_none());
}

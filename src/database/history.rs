//! The restore picker is backed only by inspected, complete runs.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    pub engine: String,
    pub series: String,
    pub version: String,
    pub data_dir: PathBuf,
    pub stamp: String,
    pub dumps: Vec<String>,
    hashes: Vec<String>,
    pub databases: Vec<String>,
    pub current: bool,
    pub complete: bool,
}

impl Backup {
    fn from_run(path: PathBuf, m: Manifest, source: Option<&Source>) -> Self {
        let current = source == Some(&m.source);
        Self {
            path,
            engine: m.source.engine,
            series: m.source.series,
            version: m.version,
            data_dir: m.source.data_dir,
            stamp: m.stamp,
            dumps: m.files,
            hashes: m.sha256,
            databases: m.databases,
            current,
            complete: m.complete,
        }
    }

    pub fn preview(&self) -> String {
        if self.engine == "postgresql" {
            return format!("PostgreSQL {} · {}\n{}\n\nRestores the entire cluster, including roles and every database. Devstack tests the dump in a new data folder first. The previous folder is kept under backup. PostgreSQL stays stopped until you start it.\n\nOnly restore SQL from a trusted source.",self.series,self.stamp,self.data_dir.display());
        }
        let targets = if self.databases.is_empty() {
            format!("SQL files (original database names unavailable)\n{}", self.dumps.join("\n"))
        } else {
            format!("Databases\n{}", self.databases.join("\n"))
        };
        format!("{} {} · {}\nSource and destination folder\n{}\n\n{targets}\n\nExisting data can be replaced. Only restore SQL from a trusted backup. This cannot be undone.", self.engine,self.series,self.stamp,self.data_dir.display())
    }
}

#[derive(Default)]
pub struct History {
    pub runs: Vec<Backup>,
    pub clocks: Vec<(String, Option<u64>, Option<u64>, String)>,
}

pub fn history(app: &App) -> History {
    let mut out = History::default();
    let clocks = app.state.value("backups");
    for id in ["mysql", "postgresql"] {
        let folder = app.paths.backup.join(id);
        let source =
            app.active(id).map(|v| if id == "mysql" { Source::mysql(app, &v) } else { Source::postgres(app, &v) });
        if let Some(s) = &source {
            let c = &clocks[s.key()];
            let status = match c["outcome"].as_str() {
                Some("empty") => "No user databases",
                Some("failed") => "Failed",
                Some("saved") => "Completed",
                _ => "",
            };
            out.clocks.push((s.key(), c["success"].as_u64(), c["attempt"].as_u64(), status.into()));
        }
        for complete in [true, false] {
            out.runs.extend(
                managed_runs(&folder, complete).into_iter().map(|(path, m)| Backup::from_run(path, m, source.as_ref())),
            );
        }
    }
    out.runs.sort_by(|a, b| b.stamp.cmp(&a.stamp));
    out
}

pub fn newest_postgres(app: &App) -> Result<PathBuf> {
    let v = app.active("postgresql").ok_or_else(|| service_err("PostgreSQL is not installed."))?;
    let source = Source::postgres(app, &v);
    managed_runs(&app.paths.backup.join("postgresql"), true)
        .into_iter()
        .filter(|(_, m)| m.source == source)
        .map(|(p, _)| p)
        .max()
        .ok_or_else(|| service_err("No complete backup for this PostgreSQL data folder."))
}

pub fn preview(app: &App, path: &Path) -> Result<Backup> {
    let mut m = inspect_run(path, true).ok_or_else(|| service_err("This backup is incomplete or has changed."))?;
    let pg = m.source.engine == "postgresql";
    let id = if pg { "postgresql" } else { "mysql" };
    ensure!(path.parent() == Some(&app.paths.backup.join(id)), "Choose a backup from this installation's history.");
    let source = if pg {
        let v = app.active(id).ok_or_else(|| service_err("PostgreSQL is not installed."))?;
        postgres_restore::destination(app, &v)?;
        ensure!(m.files == ["all.sql"], "Expected one PostgreSQL cluster dump.");
        Source::postgres(app, &v)
    } else {
        Source::mysql(app, &MySqlTools::new(app).version()?)
    };
    m.sha256 = verify_files(path, &m)?;
    ensure!(m.source == source, "The active database or data folder has changed. Review the backup again.");
    Ok(Backup::from_run(path.to_owned(), m, Some(&source)))
}

pub fn restore_confirmed(app: &App, expected: &Backup, log: Log) -> Result<()> {
    let _g = app.lock();
    let _switch = crate::util::write_lock(&app.paths.tmp.join("version-switch"))?;
    let _backup = crate::util::write_lock(&app.paths.tmp.join("backup"))?;
    app.settings.load()?;
    let current = preview(app, &expected.path)?;
    ensure!(&current == expected, "The backup inventory changed. Review it again before restoring.");
    if current.engine == "postgresql" {
        postgres_restore::restore(app, &current.path.join("all.sql"), &current.hashes[0], log)
    } else {
        MySqlTools::new(app).restore(&current.path, log)
    }
}

#[test]
fn preview_uses_the_original_database_name_and_checks_the_source() {
    let source = Source { engine: "mysql".into(), series: "8.4".into(), data_dir: "data/db".into() };
    let m = Manifest {
        stamp: "20261201-123456".into(),
        source: source.clone(),
        version: "8.4.1".into(),
        complete: true,
        files: vec!["shop_app.sql".into()],
        databases: vec!["shop app".into()],
        sha256: vec![],
    };
    let other = Source { series: "5.7".into(), ..source };
    let b = Backup::from_run("test".into(), m, Some(&other));
    assert!(!b.current);
    assert!(b.preview().contains("shop app"));
}

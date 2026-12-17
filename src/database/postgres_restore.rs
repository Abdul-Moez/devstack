//! A pg_dumpall script changes multiple databases and cannot run in a single transaction.
//! Import it into a fresh cluster. Only a successful, cleanly stopped cluster is promoted.
use super::*;
use crate::util::{run_logged, write_lock};
use anyhow::{bail, Context};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::process::Command;

pub(super) fn destination(app: &App, v: &Version) -> Result<PathBuf> {
    let dd = crate::services::pg_data_dir(app, v);
    ensure!(
        dd.parent() == Some(&app.paths.data)
            && !crate::laragon::owns(app, &dd)
            && !crate::winutil::is_link(&app.paths.data)
            && !crate::winutil::is_link(&dd),
        "Restore is available only for Devstack's own PostgreSQL data folder."
    );
    ensure!(
        !app.svc("postgresql").running(app) && !dd.join("postmaster.pid").try_exists()?,
        "Stop PostgreSQL before restoring. If it is already stopped, check postmaster.pid."
    );
    if dd.try_exists()? {
        let version =
            fs::read_to_string(dd.join("PG_VERSION")).context("Cannot identify existing PostgreSQL data folder")?;
        ensure!(version.trim() == v.major(), "The data folder has a different PostgreSQL major version.");
    }
    Ok(dd)
}

fn tool(v: &Version, name: &str) -> Command {
    let mut cmd = command(v.path.join("bin").join(exe(name)), [] as [&str; 0]);
    cmd.current_dir(&v.path);
    // An inherited service definition or PGHOSTADDR must never redirect this import.
    for key in [
        "PGHOSTADDR",
        "PGHOST",
        "PGPORT",
        "PGDATABASE",
        "PGSERVICE",
        "PGSERVICEFILE",
        "PGOPTIONS",
        "PGUSER",
        "PGPASSWORD",
        "PGPASSFILE",
        "PGTARGETSESSIONATTRS",
    ] {
        cmd.env_remove(key);
    }
    cmd
}

// initdb has already created postgres. Ignore only the matching CREATE in the
// cluster's role section. After that, copy bytes unchanged (including COPY values).
fn prepare_sql(mut reader: impl BufRead, mut writer: impl Write) -> Result<()> {
    let mut roles = false;
    let mut skipped = false;
    let mut cluster = false;
    let mut line = Vec::new();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let statement = line.trim_ascii();
        if statement == b"-- PostgreSQL database cluster dump" {
            cluster = true;
        }
        if statement == b"-- Roles" {
            roles = true;
        }
        if statement.starts_with(b"\\connect ") || statement.starts_with(b"COPY ") {
            writer.write_all(&line)?;
            std::io::copy(&mut reader, &mut writer)?;
            break;
        }
        if statement.starts_with(b"CREATE TABLESPACE ") {
            bail!("This older dump references external tablespaces. Restore it manually on a prepared server.");
        }
        if roles && !skipped && (statement == b"CREATE ROLE postgres;" || statement == b"CREATE ROLE \"postgres\";") {
            skipped = true;
            continue;
        }
        writer.write_all(&line)?;
    }
    ensure!(cluster && skipped, "Expected a pg_dumpall script with a postgres role.");
    writer.flush()?;
    Ok(())
}

fn stage_dump(dump: &Path, expected: &str, sql: &Path) -> Result<()> {
    let mut input = fs::File::open(dump)?;
    let size = input.metadata()?.len();
    input.seek(std::io::SeekFrom::Start(size.saturating_sub(4096)))?;
    let mut footer = Vec::new();
    input.read_to_end(&mut footer)?;
    ensure!(
        footer.split(|b| *b == b'\n').any(|s| s.trim_ascii() == b"-- PostgreSQL database cluster dump complete"),
        "The PostgreSQL dump is truncated."
    );
    input.rewind()?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.access_mode(0x40000000 | 0x00040000); // GENERIC_WRITE | WRITE_DAC
    }
    let file = options.open(sql)?;
    crate::winutil::restrict(&file)?;
    prepare_sql(BufReader::new(input), BufWriter::new(file))?;
    ensure!(crate::packages::sha256_of(dump)? == expected, "Dump changed during restore.");
    Ok(())
}

fn import(v: &Version, stage: &Path, sql: &Path, log_file: &Path) -> Result<()> {
    let mut init = tool(v, "initdb");
    init.arg("-D").arg(stage).args(["-U", "postgres", "-A", "trust", "-E", "UTF8", "--no-locale"]);
    let out = run(init, Duration::from_secs(600))?;
    ensure!(out.ok(), "Could not initialize the restore cluster: {}", out.message());
    let port = std::net::TcpListener::bind(("127.0.0.1", 0))?.local_addr()?.port().to_string();
    // Windows pg_ctl opens the server log for exclusive output. Keep its own
    // stdout and stderr on a different file, as in the normal service start.
    let ctl_log = log_file.with_extension("ctl.log");
    let mut start = tool(v, "pg_ctl");
    start
        .args(["start", "-w", "-t", "60", "-D"])
        .arg(stage)
        .arg("-l")
        .arg(log_file)
        .arg("-o")
        .arg(format!("-p {port} -c listen_addresses=127.0.0.1"));
    let result = (|| -> Result<()> {
        ensure!(
            run_logged(start, &ctl_log, Duration::from_secs(90))? == 0,
            "Temporary PostgreSQL failed to start. See {} and {}",
            ctl_log.display(),
            log_file.display()
        );
        let mut psql = tool(v, "psql");
        psql.args([
            "-X",
            "-w",
            "-q",
            "-v",
            "ON_ERROR_STOP=1",
            "-h",
            "127.0.0.1",
            "-p",
            &port,
            "-U",
            "postgres",
            "-d",
            "postgres",
            "-f",
        ])
        .arg(sql);
        let out = run(psql, Duration::from_secs(3600))?;
        ensure!(out.ok(), "PostgreSQL import failed: {}", out.message());
        Ok(())
    })();
    if stage.join("postmaster.pid").try_exists()? {
        let mut stop = tool(v, "pg_ctl");
        stop.args(["stop", "-w", "-m", "fast", "-D"]).arg(stage);
        let stopped = run_logged(stop, &ctl_log, Duration::from_secs(90));
        if !matches!(stopped, Ok(0)) || stage.join("postmaster.pid").try_exists()? {
            let reason = result.err().map(|e| format!("{e:#}\n")).unwrap_or_default();
            bail!(
                "{reason}Could not stop the temporary cluster at {}. Check {} before using pg_ctl.",
                stage.display(),
                log_file.display()
            );
        }
    } else if result.is_ok() {
        bail!("The restore cluster exited unexpectedly. See {}", log_file.display());
    }
    result?;
    let mut conf = fs::OpenOptions::new().append(true).open(stage.join("postgresql.conf"))?;
    writeln!(
        conf,
        "\n# devstack: your settings go in usr/postgresql.conf\ninclude_if_exists = '../../usr/postgresql.conf'"
    )?;
    Ok(())
}

fn promote(
    dd: &Path,
    stage: &Path,
    old: &Path,
    rename: impl Fn(&Path, &Path) -> std::io::Result<()>,
    existing: bool,
) -> Result<()> {
    if existing {
        rename(dd, old)?;
    }
    if let Err(error) = rename(stage, dd) {
        if existing {
            if let Err(rollback) = rename(old, dd) {
                bail!("Could not activate the restored cluster: {error}. Rollback failed: {rollback}. Original data is in {}",old.display());
            }
        }
        return Err(error.into());
    }
    Ok(())
}

pub(super) fn restore(app: &App, dump: &Path, expected: &str, log: Log) -> Result<()> {
    let _guard = write_lock(&app.paths.tmp.join("postgres-data"))?;
    let v = app.active("postgresql").context("PostgreSQL is not installed")?;
    let dd = destination(app, &v)?;
    let tag = format!("{}-{}", timestamp(), crate::util::random_hex(10));
    let stage = app.paths.data.join(format!("restore-{tag}"));
    let old = app.paths.backup.join(format!("previous-postgresql-{tag}"));
    let sql = app.paths.tmp.join(format!("restore-{tag}.sql"));
    let log_file = app.paths.logs.join(format!("restore-postgresql-{tag}.log"));
    ensure!(!stage.try_exists()? && !old.try_exists()? && !sql.try_exists()?, "Restore path is already in use");
    log("Checking the backup and importing it into a new PostgreSQL data folder…");
    let result = stage_dump(dump, expected, &sql).and_then(|_| import(&v, &stage, &sql, &log_file));
    if let Err(e) = fs::remove_file(&sql) {
        if e.kind() != std::io::ErrorKind::NotFound {
            log(&format!("Remove the temporary dump at {}: {e}", sql.display()));
        }
    }
    result.with_context(|| {
        format!("The active data folder was left alone. Check {} for staged files", stage.display())
    })?;
    ensure!(destination(app, &v)? == dd, "The data folder changed during import");
    let existing = dd.try_exists()?;
    if existing {
        // Do not silently replace an existing account's authentication rules with initdb defaults.
        for name in ["pg_hba.conf", "pg_ident.conf"] {
            let from = dd.join(name);
            ensure!(fs::symlink_metadata(&from)?.is_file(), "Cannot safely preserve {}", from.display());
            fs::copy(&from, stage.join(name)).with_context(|| format!("Cannot preserve {}", from.display()))?;
        }
    }
    promote(&dd, &stage, &old, |a, b| fs::rename(a, b), existing)?;
    if existing {
        log(&format!("Previous cluster preserved in {}", old.display()));
    }
    log("PostgreSQL restored. Start PostgreSQL to use the restored cluster.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_only_the_bootstrap_create_and_preserve_copy_bytes() {
        let header = "-- PostgreSQL database cluster dump\r\n-- Roles\r\n";
        let rest="ALTER ROLE postgres WITH SUPERUSER;\r\n\\connect shop\r\nCOPY products FROM stdin;\r\nCREATE ROLE postgres;\r\n\\.\r\n";
        let mut out = vec![];
        prepare_sql(format!("{header}CREATE ROLE postgres;\r\n{rest}").as_bytes(), &mut out).unwrap();
        assert_eq!(out, format!("{header}{rest}").as_bytes());
        assert!(prepare_sql(b"SELECT 1;".as_slice(), vec![]).is_err());
        assert!(prepare_sql(
            format!("{header}CREATE ROLE postgres;\nCREATE TABLESPACE other LOCATION '/tmp';").as_bytes(),
            vec![]
        )
        .is_err());
    }

    #[test]
    fn failed_cluster_promotion_rolls_back_and_reports_double_failure() {
        let (dd, tmp, saved) = (Path::new("data"), Path::new("stage"), Path::new("previous"));
        for fail_twice in [false, true] {
            let calls = std::cell::RefCell::new(vec![]);
            let err = promote(
                dd,
                tmp,
                saved,
                |from, to| {
                    calls.borrow_mut().push((from.to_owned(), to.to_owned()));
                    if from == tmp || (fail_twice && from == saved) {
                        Err(std::io::Error::other("busy"))
                    } else {
                        Ok(())
                    }
                },
                true,
            )
            .unwrap_err();
            assert_eq!(calls.borrow()[2], (saved.to_owned(), dd.to_owned()));
            assert_eq!(err.to_string().contains("Rollback failed"), fail_twice);
        }
    }
}

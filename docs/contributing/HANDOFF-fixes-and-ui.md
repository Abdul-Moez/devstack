# Handoff: bug fixes and the new UI (devstack 1.0.1)

> **Status 2026-12-14 (later the same day): built.** Parts A, B and C are done in this folder.
> See "Status" at the top of `CLAUDE.md` for what was tested live and what wasn't. Section 2.1
> below is out of date: the C++ tools turned out to be in `D:\laragon\bin\msvc`.

Written 2026-12-14 for the model or engineer who will build this. You have not seen the
conversation that produced it; everything you need is here or in the files it names.

The user speaks plainly and wants plain answers. Reports go in the chat reply, never in an
Artifact or a Claude Docs document (their global rule 10).

---

## 0. What this is

A review of the whole codebase on 2026-12-14 found one serious bug, about a dozen medium
ones, and a user interface the user is not happy with. A redesign was drawn as a clickable
HTML mockup and the user said: build it. This document is the specification and the order
of work.

There are three pieces of work. They touch the same files, so the order matters.

| Part | What | Source of truth |
|---|---|---|
| A | Bug fixes | Section 4 of this file |
| B | The new UI | Section 5 of this file + `mockups/ui-redesign.html` |
| C | A PHP version per site | `HANDOFF-per-site-php.md` + the changes to it in section 6 here |

**Nothing has been built yet.** No source file was changed by the review. Part C was designed
on 2026-12-10 and, as far as this PC knows, has not been built either (the user said it was
being built on another PC: ask before starting Part C, see section 9).

**Status of the claims in this file.** The review was done by reading the code; the project
could not be compiled on this PC (see 2.1). Items marked **[confirmed]** were re-read line by
line by the author. Items marked **[audit]** came from a read-only audit pass and were not
re-read: confirm them in the source before you change anything. Line numbers are from the
1.0.1 source on 2026-12-14 and will drift as you work: **find code by function name**.

---

## 1. Read these first, in this order

1. `CLAUDE.md` (project rules 1-18, the map of files, how the window and the tray work).
   Its rules bind you. Where this handoff changes a rule (rule 14, the look), it says so.
2. This file.
3. `mockups/ui-redesign.html`: open it in a browser. The bar at the top switches between
   four states (Running, Port conflict, Stopped, First run). Sidebar, sites, tabs and
   switches are clickable. It is a picture of the target, not code to port: section 5.2 lists
   the places where **this file overrules the mockup**.
4. `HANDOFF-per-site-php.md` only when you reach Part C. `mockups/per-site-php.html` belongs
   to it; its styling is replaced by the new UI, its wording is still the reference.

Source files you will change most: `src/gui/pages.rs` (1423 lines), `src/gui/mod.rs` (1226),
`src/gui/theme.rs` (519), `src/core.rs` (623), `src/services.rs` (820), `src/settings.rs`
(253), `src/database.rs` (223), `src/sites.rs` (287), `src/ssl.rs` (219), `src/hosts.rs` (155),
`tests/basics.rs`.

---

## 2. Environment and precautions

### 2.1 How to build on this PC

Checked 2026-12-14. The build works, but only from a shell prepared like this:

- Rust: `cargo 1.100.1`, `rustc 1.100.1`, clippy, toolchain `stable-x86_64-pc-windows-msvc`,
  in `C:\Users\108693\.cargo\bin`. It is **not on PATH** in every shell.
- The C++ tools are a portable copy in `D:\laragon\bin\msvc` (MSVC 14.52.37025, Windows SDK
  10.0.28000.0). They are **not on PATH** and not registered with Windows. Without them every
  cargo command stops with `failed to find tool "cl.exe"`. `setup_x64.bat` in that folder
  sets PATH, INCLUDE and LIB for one shell.
- So run every cargo command through cmd, in one line:

  ```
  cmd /c "call D:\laragon\bin\msvc\setup_x64.bat && "%USERPROFILE%\.cargo\bin\cargo.exe" build"
  ```

- Baseline on the untouched 1.0.1 source, run this way on 2026-12-14: `cargo build` passes
  (about 50 s from clean, a few seconds after that), `cargo clippy --all-targets -- -D
  warnings` passes with no code warnings, `cargo test` passes (31 tests).
- One build warning: `could not embed the icon: The system cannot find the path specified`.
  `build.rs` (winresource) does not find the resource compiler through the portable setup,
  so a build made here has **no icon in the exe**. That is fine for development. Do not ship
  an installer built on this PC without fixing or checking that; releases come from CI.
- The account is a standard (non-admin) Windows account. Nothing in this work may need admin
  rights.

The UI must be checked with screenshots of the real window (project rule 14).

### 2.2 There is no version control

`d:\laragon\www\devstack` is not a git repository. Before the first change:

- Ask the user whether to run `git init` (and which branch the work goes to: their global
  rule 13 says to ask for every task). Never commit or push unless they ask.
- If they say no to git, make a dated zip of `src`, `assets`, `tests`, `installer`, `scripts`,
  `Cargo.toml`, `Cargo.lock`, `build.rs` outside the repo before each phase, and say where it
  is. You need a way back.

### 2.3 Do not disturb what is running on this PC

- **An installed devstack runs from `D:\devstack`** and holds ports 80 and 443. It is the
  user's working copy. Never stop it, never write into `D:\devstack`, never install over it
  without asking. A dev build uses a different root (`./dev-root`, set in
  `.cargo/config.toml`), so both can run at once; you will see two tray icons.
- **Laragon** is at `D:\laragon` with the user's real projects and databases. Its folders are
  read, never written (rule 17).
- **Stop only processes you started**, by their process id.
- **Ports:** `dev-root` does not exist yet. The first `cargo run` creates it with the default
  ports (80, 443, 3306, 1025, 8025), which are taken. Before starting any service in
  `dev-root`, set test ports in `dev-root/settings.json` (http 18080, https 18443, mysql
  13306, mailpit 11025/18025, php 10987 is usually free).
- **Hosts file:** anything that runs `prepare` (start, reload, set project, quick app) syncs
  the Windows hosts file and asks for admin rights, which this account cannot give. Set
  `DEVSTACK_HOSTS` to a fake file (for example `dev-root/hosts`) in the shell before every
  `cargo run` and every `ds` command. In tests use the `fake_hosts(&root)` helper in
  `tests/basics.rs`.
- **The "Laragon found" dialog** appears on the first run of a fresh root. Its Yes button
  turns on Laragon's projects, versions **and databases**. Press **Cancel**. To get real
  binaries for testing, follow CLAUDE.md "Testing": `ds laragon on`, keep `laragon.data`
  false, start single services (`ds start apache`), never plain `ds start`.
- **Databases:** the user's dev databases live on another host and are not part of this work.
  devstack's own MySQL data in `dev-root/data` is disposable. Never point a test at Laragon's
  data folders.
- **Secrets:** `usr/secrets.json` holds the MySQL root password and the ngrok token. Never
  print them, never put them in a screenshot, a log excerpt or a test fixture.
- **No backslashes through the shell.** On this machine bash heredocs and `node -e "..."`
  strip backslashes. Write scripts to a file with the Write tool, then run the file.
- **Close test browsers and test windows yourself** when a check is done; do not leave a dev
  devstack running in the tray at the end of a session.

### 2.4 Rules of the code that are easy to break

- **`op_lock` is a plain `std::sync::Mutex`. It is not re-entrant.** A function that holds it
  and calls another function that takes it hangs the app with no error. Before you add
  `self.lock()` to any function, grep every caller and check none of them already holds the
  lock. Public `App` operations take the lock; `*_inner` helpers assume it is held (rule 6).
- **The GUI thread never blocks** (rule 8): no disk walks, no process spawning, no network in
  `update()` or in any `page_*` function. Slow work goes through `Jobs::spawn`.
- **Win32 code only in `winutil.rs`** (rule 7). Everything else must still compile and pass
  `cargo test` on Linux.
- **Tray:** read "The window and the tray" in CLAUDE.md before touching `gui/mod.rs` or
  `gui/tray.rs`. Never show the window from inside a tray handler; never use SW_HIDE; never
  give the tray a muda menu. Test tray changes on a process that has run for 10 minutes.
- **`Action` is serialized** (the tray uses its JSON as a menu id). Adding variants is fine.
  Renaming or reordering fields of existing variants breaks the round trip; the test
  `menu_actions_round_trip_through_tray_ids` covers it.
- **Shared functions:** before changing a function, grep every caller and keep the others'
  behaviour (new optional behaviour defaults to the old). List the callers and the impact in
  your report (user's global rule 2). Reuse existing helpers instead of writing new ones
  (global rule 1).
- **Security invariants in rule 18 stay true.** Part A touches the elevated hosts helper, the
  CA and the config templates: add tests for every change there.
- **Templates:** every value that reaches a `.j2` file is a number, a validated name, a
  single line, or escaped. Never add a raw setting to a template.
- **Generated files are disposable** (rule 1): fix templates and code, never files in `etc/`.

### 2.5 What "tested" means here

The user's rule 3: test means you run it yourself, end to end, in the real app. Unit tests
are required but are not enough. For each phase: `cargo build`, `cargo clippy --all-targets
-- -D warnings` (CI fails on warnings), `cargo test`, then the live check written in that
phase. Report results honestly, including what you could not test and why.

---

## 3. Order of work

Do the phases in this order. The app must build, pass tests and run after every phase, so the
work can stop at any phase boundary.

| Phase | Work | Why here |
|---|---|---|
| 0 | Build tools, backup or git, baseline | Nothing else is trustworthy without it |
| A | Fixes A1-A15 | Several sit in code that B and C rebuild on |
| B0 | New colours and type, no layout change | Mechanical, easy to verify alone |
| B1 | Move `refresh()` off the GUI thread | Riskiest UI step; do it before the pages lean on it |
| B2 | Shell: sidebar, control strip, start failures, dialog queue | Every page sits in it |
| B3-B6 | Pages: Overview, Sites + New project, PHP + Databases + Install, Tools + Logs + Settings | One page group at a time, screenshot each |
| B7 | Wording sweep, dead code, docs | |
| C | Per-site PHP | Its UI goes into the new Sites and PHP pages |

### Phase 0: baseline

1. Build tools in place (2.1); `cargo build` succeeds.
2. Backup or git decided (2.2).
3. Run `cargo clippy --all-targets -- -D warnings` and `cargo test` on the untouched code and
   **write down the result**. CLAUDE.md says both were clean on 2026-11-09 with an older
   toolchain; clippy 1.100 may have new lints. Fix new clippy warnings in a separate first
   step so later diffs stay readable.
4. Create `dev-root` safely (2.3), then take a screenshot of every page of the **current**
   UI (`cargo run --bin devstack -- --page=overview`, `sites`, `new`, `install`, `php`,
   `databases`, `tools`, `logs`, `settings`). Keep them: they are the "before" for the user.

---

## 4. Part A: fixes

Each item says what is wrong, where, what to do, and how to prove it. Do them in this order.
Add each test to `tests/basics.rs` unless the item says otherwise, with a name that reads as a
sentence, like the existing ones.

### A1. Settings saves a stale copy of every setting [confirmed, most serious]

**Wrong:** `Prefs::load` (`gui/pages.rs`) snapshots all settings when the Settings page is
first drawn and keeps the snapshot until Save or Discard. `Prefs::save` then writes **every**
key in `PREF_KEYS` (`gui/mod.rs`), changed or not. `lan_access` is one of them. So: open
Settings, go to Tools, turn "Other devices on your network" off, go back to Settings, change
the timezone, Save: LAN access is on again and the web server listens on every interface. The
same happens to ports, the projects folder and the Laragon options when they change elsewhere
(another page, `ds`, a hand edit).

**Do:**
1. Add a small pure function in `settings.rs`, for example
   `changed_keys(original: &Value, edited: &Value, keys: &[&str]) -> Vec<(String, Value)>`,
   that returns only the keys whose value differs between the two snapshots. Treat `ports`
   per port (`ports.http`, `ports.mysql`, ...), not as one object.
2. `Prefs::save` writes only what that function returns. The autostart call compares against
   `original`, as now.
3. Drop the snapshot when the user leaves the Settings page with nothing changed (`self.prefs
   = None` when the page changes and `!prefs.dirty()`), so coming back shows current values.
   Do not reload it every frame: `Prefs::load` calls `laragon::detect`, which reads the disk.
4. Remove `lan_access` from the Settings page and from `PREF_KEYS`. The switch lives on the
   Tools page only (the mockup already has it that way).
5. `Prefs::set` indexes into JSON and panics if a parent is not an object (a hand-edited
   `"php": 5`). Walk it the way `JsonStore::put` does.

**Callers:** `Prefs::save` is called once (`page_settings`). `PREF_KEYS` is used by
`Prefs::dirty` and `Prefs::save` only.

**Test:** unit test for `changed_keys` (unchanged keys are absent; one changed port yields
one entry). Live: repeat the steps above; LAN access must stay off and `settings.json` must
show only the timezone changed.

### A2. A default install has no session or upload folder [confirmed]

**Wrong:** `php.ini.j2` points `session.save_path` at `tmp/php/sessions` and `upload_tmp_dir`
at `tmp/php/uploads`. The folders are only created in `Php::prepare` (`services.rs`), which
runs when the php-cgi pool starts. With Apache and a thread-safe PHP (the default) the pool
never starts, so sessions and uploads fail on a fresh install (phpMyAdmin login included).

**Do:** create both folders in `Paths::ensure` (`paths.rs`), next to `tmp/phpmyadmin`. Leave
`Php::prepare` as it is.

**Test:** `App::new` on an empty temp root, then assert both folders exist.

### A3. Failed backups push out good ones [confirmed]

**Wrong:** `MySqlTools::backup_all` (`database.rs`) creates the timestamp folder first, logs
a failed `mysqldump` but carries on, reports "Backed up N database(s)", then prunes to the
last `backup.keep` folders. A run where every dump failed still counts, so five bad runs
delete every good backup. With a wrong root password `databases()` fails after the folder was
created: an empty folder every 10 minutes. `restore` only logs failures and returns Ok.

**Do (the rules that must hold):**
- List the databases **before** creating any folder.
- Dump into `<timestamp>.partial`. Only when every dump succeeded, rename it to
  `<timestamp>`, then prune. A run with any failure never triggers pruning and is never
  returned by `newest_backup`.
- When some dumps failed: keep the ones that worked in `<timestamp>-incomplete`, delete the
  failed files, return an error that names the failed databases. `prune` and `newest_backup`
  ignore `.partial` and `-incomplete` folders for the keep count; keep at most the two newest
  incomplete folders.
- `auto_backup` records a failure time (state key `last_backup_failed`) and tries again after
  one hour, not on the next 10-minute tick.
- `restore` tries every file, then returns an error if any failed.
- `postgres_backup`: remove the folder when `pg_dumpall` fails.
- `databases()` splits the server's answer with `split_whitespace`; a name with a space
  becomes two. Split on lines. A database name is not a safe file name: build the dump's file
  name by replacing every character outside `[A-Za-z0-9._-]` with `_` (add a number on a
  clash) and pass the real name to mysqldump. Skip, with a log line, any name that starts
  with `-`.

**Callers:** `backup_all`: `auto_backup` and `cli.rs`. `auto_backup`: the ticker, the
"Back up now" action, `cli.rs`. `prune`, `newest_backup`: `database.rs` only. `restore`: GUI
`ConfirmThen::Restore`, `cli.rs`.

**Test:** `prune` and `newest_backup` with a mix of complete, `.partial` and `-incomplete`
folders. The dump-failure path needs a running MySQL: test it live (stop MySQL mid-backup, or
set a wrong password in a throwaway `dev-root`) and say what you saw.

### A4. The local CA can be made valid for a real top-level domain [confirmed]

**Wrong:** `ssl::zone_for` uses the fixed end of the host name template as the CA's allowed
zone. With the template `{name}.dev` the zone is `dev`: the CA, which the user is asked to
trust, can then sign for every `.dev` site on the internet. The template is never validated
(`core.rs` `prepare_ssl`, `gui/pages.rs` Settings "Host name"). A template with an uppercase
letter or a space fails `valid_host` for every folder, so every site disappears with no
message.

**Do:**
1. In `zone_for`, use the template suffix as a zone only when it has **at least two labels**
   (`dev.acme.com`). A one-label suffix that is not in `LOCAL_TLDS` falls through to the full
   host name (one zone per site).
2. In `ensure_ca_covers`, if the existing CA's zone list has a one-label zone that is not in
   `LOCAL_TLDS`, make the CA again without it (the log line that asks the user to trust it
   again already exists).
3. Add one place that returns the template in use: `App::hostname_template()` gives the
   setting if it is valid, else `{name}.test`. Valid means: lowercase, contains `{name}`
   exactly once, and `sites::host_for("a", template)` passes `sites::valid_host`. Use it in
   `sites::discover`, `prepare_ssl`, `configs::context`, and the two pages that read the
   setting directly.
4. The Settings field validates as the user types and blocks Save with a message (see 5.9).

**Test:** extend `local_ca_can_only_vouch_for_local_names`: template `{name}.dev` with site
`shop` gives zone `shop.dev`, never `dev`; `{name}.dev.acme.com` gives `dev.acme.com`; an old
CA with zone `dev` is remade. Template `{name}.Test` falls back to `.test`.

### A5. `state.json` can lose a write [confirmed]

**Wrong:** `State::procs` and `State::value` (`settings.rs`) call `store.load()` without the
`write` mutex. A GUI refresh that reloads the file between another thread's `put` and `save`
throws the pending change away; a started service is then not tracked. A corrupt
`tmp/state.json` stops the app from starting at all.

**Do:** take the `write` mutex in `procs` and `value` (they do not call each other or the
writers, so there is no re-entry; check again after your edit). In `State::open`, if the file
is not valid JSON, rename it to `state.json.bad`, start empty and log one line. Keep
`load()`, do not switch the readers to the timestamp-based `refresh()`: two quick writes can
share a timestamp.

Two processes (the window and `ds`) can still overwrite each other between read and write.
That is a known limit; leave it and say so in the report.

**Test:** a thread that calls `set_procs` in a loop while another calls `procs`/`value`; at
the end every record is present. A garbage `state.json` no longer fails `App::new`.

### A6. Network calls can hang forever [confirmed]

**Wrong:** `packages::client()` sets `.timeout(None)`. A stalled connection hangs whatever
called it: Start all (the cacert fetch in `App::prepare` runs under `op_lock`) or the ticker
thread (which stops PHP healing and the repaint watchdog).

**Do:** keep the client as it is (a whole-request timeout on the client would cut large
downloads). Put a per-request timeout on the request builder: 60 s for the small requests
(`http_get`, `http_json`, checksum lists), 30 minutes for `download`. If the reqwest version
in `Cargo.lock` has a blocking `read_timeout`, prefer that for `download`; check the docs for
the locked version, do not guess. `util::run_stream` (Composer, recipe commands) has no
timeout either: leave it, it is user-visible long work, but note it.

**Callers of `get`:** `http_get`, `download`. **Test:** not unit-testable without a server;
verify by reading, and live with an unreachable URL in a throwaway `usr/packages.json` entry.

### A7. The ticker does slow work on its own thread, without the lock [confirmed]

**Wrong:** `start_ticker` (`gui/mod.rs`) runs `database::auto_backup` and `updates::daily`
inline every 10 minutes. While they run (a download, a one-hour dump) the 2-second loop
stops: no PHP healing, no repaint watchdog. `daily`'s error is thrown away. `daily` writes
configs through `app.generate` with no lock (see A9).

**Do:** run the 10-minute maintenance on its own thread, guarded by an `AtomicBool` so two
never overlap. Log `daily`'s error. Do **not** hold `op_lock` across a backup or a download
(Start and Stop would freeze for an hour), and do not take it around `daily` at all:
`daily` can call `switch_version`, which takes the lock itself. The config write inside goes
through the locked `generate` from A9.

**Test:** live: force a long job (temporarily a `sleep` in a debug build, removed after) and
check healing still restarts a killed php-cgi within a few seconds.

### A8. `set_project` leaves services down and never starts the PHP pool [audit: confirm]

**Wrong (`core.rs`):** the loop stops running services whose version changes. If a database
answers "needs force" the function returns at once: services already stopped stay stopped and
the project is not changed. After the restarts it never calls `sync_php_pool`, so switching
to a project whose PHP is a non-thread-safe build under Apache leaves no php-cgi pool: every
page is a 503.

**Do:** on an error in the stop loop, start again (old versions, the state has not changed
yet) what was already stopped, then return the error. After the restart loop, if the web
server is running, call `sync_php_pool`, as `switch_version` does.

**Test:** extend `projects_choose_their_own_versions` as far as it goes without real
binaries; live-test TS to NTS and back with Laragon's PHP builds (CLAUDE.md "Testing").

### A9. Config changes written outside Reload are never applied [audit: confirm]

**Wrong:** `App::generate` is public, takes no lock, and writes config files. Callers:
`gui/mod.rs` (Quick add), `core.rs` `open_terminal`, `updates.rs` `daily`, `quickapp.rs`
`create`, `cli.rs` (two places), `database.rs` (three places), `services.rs` `MySql::prepare`
(this one runs with the lock held). After any of them, the running server still has the old
config, and a later Reload compares the files with themselves, sees no change and restarts
nothing. Example: install phpMyAdmin while Apache runs: `/phpmyadmin/` is a 404 until a
manual stop and start. Also `start_all`, `start_inner` and `restart` drop the "changed" set
that `prepare` returns.

**Do:**
1. Keep a set of service ids whose config changed but was not applied, in `tmp/state.json`
   (key `config_dirty`). Every path that generates configs adds the changed ids to it.
   `reload_inner` reloads `changed` plus that set, and removes an id once that service was
   reloaded or is not running. A service start removes its own id.
2. Split `generate`: a private version that assumes the lock is held, and the public one that
   takes `op_lock`. `MySql::prepare` must use the no-lock version (make it `pub(crate)`);
   every other caller above runs without the lock today and takes the public one. **Check
   each caller yourself** (2.4): one mistake here is a silent hang.
3. Quick add in the window calls `app.reload(log)` after the install instead of `generate`,
   so the running web server picks the new tool up.
4. `open_terminal` runs a full generate on the GUI thread: send `Action::Terminal` through
   `Jobs::spawn`.
5. `MySqlTools::recover` calls `svc().start` with no lock; use `app.start("mysql", log)`.

**Test:** `configs_render_and_are_stable` style: generate, change something that alters the
Apache config, generate again through the public call, and assert the dirty set names
`apache`. Live: the phpMyAdmin example.

### A10. Changing a port or the pool size while a service runs [audit: confirm]

**Wrong:** `MySql::clean_stop` reads the port from the regenerated `client.cnf`, so after a
port change in Settings the shutdown goes to the new port, fails, and a healthy MySQL ends at
"Force stop?". `Redis::clean_stop` has the same shape and Redis is then killed after 15 s.
`php_pool_ports` computes the ports from the current `php.children`, so after changing that
setting the configs list ports with no process behind them (or miss live ones); nothing
restarts the pool.

**Do:**
- MySQL and Redis: record the port in the process record at start (`annotate`, as `Php` does)
  and pass the recorded port explicitly on the shutdown command.
- PHP pool: while the pool runs, `php_pool_ports` returns the ports from the records. In
  `reload_inner`, when the pool is running and its size differs from `php_children`, restart
  the pool. Part C rebuilds the pools; keep this rule there ("a running pool's ports come
  from its records").

**Test:** unit test for `php_pool_ports` with records present. Live: change the MySQL port
while it runs, press Stop: it must stop cleanly.

### A11. Dotfiles on Apache are blocked by URL only [not live-tested]

**Wrong:** `httpd.conf.j2` blocks dotfiles with `RedirectMatch 404 "/\.(?!well-known)"`,
which looks at the URL. On a drive with 8.3 short names, `.env` is also `ENV~1` (seen on C:
on this PC; D: has short names turned off). With LAN access or Share on, `/ENV~1` may serve
the file. Rule 11 says dotfiles are never served.

**Do:** keep the redirect and add a block that works on the real file name:

```apache
<FilesMatch "^\.">
    Require all denied
</FilesMatch>
<DirectoryMatch "/\.(?!well-known)">
    Require all denied
</DirectoryMatch>
```

**Test:** the rendering test asserts the lines. **Live test is required** and must be on a
drive that has short names: put the test `www` on C: (set `www_dir` to a folder under
`%TEMP%`), create `.env`, find its short name with `cmd /c dir /x`, and request both
`/.env` and `/ENV~1` through Apache on the test port. Both must be refused, and
`/.well-known/x.txt` must still be served. If you cannot run this test, say so plainly: do
not claim the hole is closed.

### A12. One odd folder name stops Nginx for every site [audit: confirm]

**Wrong:** `nginx/sites.conf.j2` writes `root "{{ s.docroot }}";`. A project folder (or a
`www_dir`) with `$` in its name makes Nginx read a variable and refuse the whole config.
`clean_docroot` guards only the override, not the folder name.

**Do:** in `sites::discover`, leave out any site whose project path or web folder contains a
character that is unsafe in an Apache or Nginx quoted string (`"`, `$`, `;`, `{`, `}`,
control characters). Add `sites::skipped(app) -> Vec<(String, String)>` (folder, reason in
plain words) that also reports folders left out for an invalid host name. Show the list on
the Sites page (5.5) and in `ds sites`. Validate `www_dir` the same way when it is saved.

**Test:** a folder `pay$roll` is skipped with a reason; the other sites are still found.

### A13. The new MySQL root password is on a command line [confirmed]

**Wrong:** `MySqlTools::sql` passes the statement with `-e`, so `ALTER USER ... IDENTIFIED BY
'<new password>'` is visible in the process list (rule 13). `ds db password <new>` takes the
password as an argument. The window trims the typed password (`input_done` in `gui/mod.rs`),
so a password with a leading or trailing space is saved wrong.

**Do:** `sql` feeds the statement on stdin with `util::run_input`, which exists and is unused
today. `ds db password` and `ds db known-password` keep the argument form (other callers:
scripts) and, when the argument is left out, read one line from stdin. Do not trim password
input in the window; trim only the database name.

**Callers of `sql`:** `databases`, `create_database`, both password functions,
`remember_root_password`. All get the stdin path; behaviour is otherwise the same.

**Test:** live against a running MySQL in `dev-root`: change the password, check phpMyAdmin
or `ds db list` still works, check the process list during the change.

### A14. Small fixes, one pass

All [audit] unless marked. Confirm each in the source.

- `services.rs`, MySQL init failure: `&msg[msg.len().saturating_sub(3000)..]` can cut a
  non-ASCII character in half and panic, which poisons `op_lock`. Cut on a character
  boundary. **[confirmed]**
- `App::try_lock` treats a poisoned lock as busy forever (`try_lock().ok()`), so PHP healing
  stops for the rest of the session. Take the guard out of the poison error, as `lock` does.
  **[confirmed]**
- `Postgres::start`: a `postmaster.pid` that cannot be parsed becomes pid 0. Return an error.
- `updates::php_updates`: the auto-switch test uses the project-aware `app.active("php")`.
  With a project chosen it changes the **default** to a different series. Use
  `app.default_version("php")`, and never switch away from an external (Laragon) version.
- `hosts::block_is_safe` accepts any line that merely starts with the BEGIN or END marker.
  Accept only the exact END line and the exact BEGIN line devstack writes; refuse the staged
  file if it still contains a lone `\r`. `hosts::with_block`: a BEGIN with no END, followed
  later by a complete block, makes the pattern swallow the user's own lines in between. For
  an unterminated block, remove only the marker and the `127.0.0.1 <valid host>` lines that
  directly follow it. This is the elevated code path: add tests for each case and keep
  `hosts_block_is_idempotent_and_leaves_user_lines` and
  `elevated_hosts_helper_only_accepts_loopback_entries` green.
- `sites::discover`: a `usr/sites.json` that is not valid JSON silently drops every override.
  Report it through `sites::skipped` (A12) so the Sites page can say "usr/sites.json has an
  error on line N; overrides are ignored until it is fixed".
- `services.rs` `mysql_missing_runtime` and `gui/theme.rs` `install` read `SystemRoot` from
  the environment; use `winutil::system_dir()` and a Windows-folder helper in `winutil.rs`.
- `sites::host_for` and `hosts::with_block` compile a regex on every call; use `OnceLock` as
  `valid_host` does.
- Error texts still say "Preferences" and "Tools > Quick add" (`services.rs`
  `generic_start`, others). The pages are called Settings and Install now. Grep both words.
- `Jobs::spawn` has no panic guard: a panic in a job leaves the busy counter up and every
  button greyed out. Wrap the job in `catch_unwind`, decrement, and report an error.

### A15. Up to the Rust standard

Measured against Apollo's `rust-best-practices` (read from the web on 2026-12-14, not
installed).

- `winutil.rs` has **14 `unsafe` blocks and no `// SAFETY:` comment**. Add one to each that
  says why the call is sound (buffer sizes, handle validity, string termination).
- 31 `.unwrap()` / `.expect(` outside tests. Most are fixed regexes and are fine: give those
  an `expect("static regex")`-style message or leave them. Replace the ones on runtime data
  (`settings.rs` `put` and `set_procs`, `services.rs` `dd.parent().unwrap()`,
  `database.rs` `file_stem().unwrap()` and `file_name().unwrap()`, `core.rs`
  `svc.unwrap()`) with `?`, `let ... else` or `ok_or_else`.
- Add a `[lints]` table to `Cargo.toml` (at least `unsafe_op_in_unsafe_fn = "deny"` and
  clippy `all = "warn"`), fix what it reports.
- CI (`.github/workflows/build.yml`): add `--locked` to the three cargo commands.
- Dead code to remove once nothing uses it: `GuiApp::exiting` is set but `quit` never
  returns, the `quiet` flag of `Jobs::spawn` is always false.
- Tests named as sentences already; keep that.

Not in scope unless the user asks (listed so nobody thinks they were missed): the installer's
folder permissions and unsigned VC++ download, pinning CI actions to commit hashes, one root
password per MySQL series, re-initialising a half-made data folder, Apache testing the new
config before it stops, a cross-process lock for `state.json`. See section 9.

---

## 5. Part B: the new UI

### 5.1 Goal and limits

Make the mockup real in egui 0.31, in the existing three files (`theme.rs`, `mod.rs`,
`pages.rs`). No new crates (in particular no `egui_extras`). Fonts and icons stay the ones
Windows ships: Segoe UI, Segoe UI Semibold, Cascadia Mono or Consolas, Segoe Fluent Icons or
MDL2. Other systems keep the built-in fallback fonts and text-only buttons.

The design follows the "impeccable" design skill's rules for tool interfaces (read from the
web on 2026-12-14, not installed). The ones that matter here:

- One type family with fixed roles; monospace only for data (versions, ports, paths, logs).
- One primary (orange) action on screen at a time.
- Colour is never the only signal: every state also has words or an icon.
- Every state is designed: empty, loading, error, disabled-with-a-reason.
- Labels are a verb and an object ("Open www", "Move the data folder aside…"), sentence case.
- Persistent labels and inline validation on fields; an error says what is wrong and how to
  fix it.
- No cards inside cards; one surface level. No emoji. Motion 100-300 ms and only for state
  changes; none when Windows has animations off.
- Body text at least 4.5:1 against its background.

### 5.2 Where this file overrules the mockup

The mockup was drawn fast and has mistakes. Follow these, not the HTML:

1. **Green means running, nothing else** (rule 14). The mockup's green "In use" and
   "Trusted" tags and green check mark on extension chips are wrong. "In use", "Trusted",
   "Has versions" are neutral tags. Only "Running", lit status lights and "Shared" (a live
   tunnel) are green. An enabled extension chip keeps the orange check it has today.
2. **One primary per page.** On Sites the mockup shows three (New project, Open, Save).
   Rule: "New project" is the primary. "Open" in the detail pane is a normal button. While
   the save bar is showing, Save is the primary and "New project" is drawn as a normal
   button.
3. **Do not invent numbers.** "about 420 MB", "Last run today 09:40", "Updated 3 days ago",
   "No longer gets security fixes", the IP address in the LAN text: show such a thing only
   if the app really knows it (5.8 says which ones it can know). Otherwise leave it out.
4. **Rows the mockup forgot, keep them:** PHP page "Updates / Check now"; Settings "New
   project opens the browser", "Keep cacert.pem up to date"; Tools "Logs" and "devstack
   folder" among the folder buttons; the Sites footer line about `usr/sites.json`.
5. **Per-site PHP and Environment** (the two middle groups of the Sites detail, the second
   row under Apache on Overview, the version switch above the extensions, "php-cgi processes
   for a site's own PHP") belong to Part C. Until Part C is built, **leave them out
   entirely**: no disabled controls, no "coming soon".
6. The grey bar at the top of the mockup and the fake title bar are not part of the app.

### 5.3 The look (replaces rule 14's "black canvas" and "Bahnschrift"; update CLAUDE.md)

**Colours.** Rename the constants in `theme.rs` to say what they are for, in one mechanical
step (B0), then change the values:

| New name | Was | Value | Use |
|---|---|---|---|
| `CANVAS` | `BLACK` | `#121110` (18,17,16) | page background |
| `SURFACE` | `GRAPHITE` | `#1a1917` (26,25,23) | sidebar, sheets, fields |
| `RAISED` | `RAISED` | `#23211f` (35,33,31) | buttons, selected nav, save bar |
| `HOVER` | `HOVER` | `#2b2927` (43,41,39) | |
| `PRESSED` | `PRESSED` | `#34312e` (52,49,46) | |
| `LINE` | `STEEL` | `#2e2c29` (46,44,41) | hairlines |
| `LINE_STRONG` | `STEEL_HI` | `#4a4743` (74,71,67) | control borders |
| `TEXT` | `BONE` | `#efece8` (239,236,232) | |
| `TEXT_2` | `ASH` | `#b5b0a9` (181,176,169) | secondary text |
| `TEXT_3` | `SMOKE` | `#8c877f` (140,135,127) | hints, column heads |
| `SIGNAL`, `SIGNAL_HI`, `SIGNAL_DOWN` | same | unchanged | primary action, selection |
| `ON_SIGNAL` | same | `#1f0e02` (31,14,2) | text on orange |
| `LED_ON` | same | `#4ade80` | running |
| `LED_WARN` | same | `#f5c542` (245,197,66) | degraded, cautions |
| `LED_ERR` | same | `#f87171` | errors |
| `SIGNAL_WASH` | new | `#38281c` (56,40,28) | selected row (orange 13% on surface) |
| `ERR_WASH` | new | `#291b1a` (41,27,26) | error banner and row |

Contrast, computed for these values:

| Text on | canvas | surface | raised | hover | signal wash |
|---|---|---|---|---|---|
| `TEXT` | 16.0 | 14.9 | 13.6 | 12.3 | 12.0 |
| `TEXT_2` | 8.8 | 8.2 | 7.5 | 6.7 | 6.6 |
| `TEXT_3` | 5.3 | 4.9 | **4.5** | **4.1** | **4.0** |

So: **`TEXT_3` only on canvas and surface.** On raised, hover and selected rows use `TEXT_2`.
`ON_SIGNAL` on `SIGNAL` is 8.0. No hardcoded colours outside `theme.rs` (today there are
several in `pages.rs` and `theme.rs`, for example `Color32::from_rgb(20, 20, 23)`): replace
them with the constants.

**Type.** One family. Drop Bahnschrift: remove the `"display"` font and `theme::display()`,
and replace its nine call sites with the roles below (today there are 13 different inline
sizes; end with these six).

| Role | Font | Size |
|---|---|---|
| Page title | Segoe UI Semibold | 22 |
| Section heading, detail title | Semibold | 15 (detail title 18) |
| Body, buttons, nav | Segoe UI | 14 |
| Row title | Semibold | 14 |
| Small (descriptions, hints, tags) | Segoe UI | 12.5 (tags 12) |
| Data (versions, ports, paths, log) | Cascadia Mono, else Consolas | 12.5 |

**Spacing.** Multiples of 4: 4, 8, 12, 16, 20, 24, 32. Page padding 24. Control height 32,
small 28. Radius: sheets 10, controls 7, tags 5, chips 6.

**Widgets to add or change in `theme.rs`** (hand-painted, as today):

- `sheet()`: the one surface that groups rows (was `panel()`): `SURFACE`, 1 px `LINE`,
  radius 10, no inner margin; rows bring their own padding (11 x 16) and a hairline between.
  Never a sheet inside a sheet.
- `set_row` (was `setting_row`): min height 54; title, optional description, optional
  inline message (ok / warn / error) on the left; controls on the right.
- `light(ui, Light)`: 9 px dot with a 3 px soft halo; add `Light::Err` (red). Still the
  one bold element.
- `tag(ui, text, Tone)` replaces `pill`: height 20, radius 5, `RAISED` fill, no border;
  `Tone::Neutral` or `Tone::Run` (green text on a 10% green fill).
- `button`: add size (32 / 28), and `Kind::Danger` (red text, red border at 40%, clear fill,
  `ERR_WASH` on hover). Disabled buttons need a reason: every call that can be disabled takes
  hover text that says why.
- `toggle`: 36 x 20, same logic as now.
- `segmented`: selected segment `HOVER` fill with a `LINE_STRONG` inset border and semibold
  text; drop the orange underline.
- `tabs(ui, labels, selected)`: text tabs on a hairline, 2 px orange line under the selected
  one. Used by Settings only.
- `field` / `num_field` / `unit_field`: text input 32 high, `SURFACE` fill, `LINE_STRONG`
  border, red border when invalid; the number field keeps the typed text in a `String` so
  half-typed input is not overwritten each frame; the unit field is a number plus a small
  dropdown (MB / GB).
- `nav_item`: 34 high, radius 7, optional count on the right, icon orange when selected.
  `quick_item` for the sidebar foot: 30 high, 13 px text.
- `list_item`: restyle to match `nav_item`.
- `banner(ui, Tone::Err, title, detail, buttons)`: the problem banner.
- `empty_state(ui, title, text, buttons)`.
- `save_bar(ui, text, buttons)`: `RAISED`, top border `LINE_STRONG`.
- Focus ring on every control: 2 px `SIGNAL`, 2 px away (already there for most).
- Animation: only `toggle` animates. Respect "animations off" in Windows:
  `ctx.style().animation_time = 0` when the system says so (a `winutil` helper around
  `SPI_GETCLIENTAREAANIMATION`; elsewhere true).

### 5.4 Shell

**Data first (B1).** `GuiApp::refresh` runs on the GUI thread every 2 seconds and after every
job. It lists processes, walks `www`, and lists the version folders once per catalogue entry
(about 100 folder listings). Several pages also read the disk while drawing
(`s.stack()` per site per frame, `app.default_version` in the project editor,
`app.active("mysql")` and `laragon::owns` on Databases, `looks_like_laragon` on Settings).
That breaks rule 8 and the new pages need more cached state, not less.

- Put everything the pages draw from in one `struct Snapshot` (rows with uptime, sites with
  their stack and the skipped list, sharing, php info, catalogue, recipes, installed and
  default versions, project, mysql data folder and whether Laragon owns it, the few settings
  the pages show, last backup time).
- Build it on a background thread: every 2 seconds and right after every job. Send it with a
  new `Msg::Snapshot`; the GUI thread only swaps it in and calls `tray::set_running` (tray
  calls stay on the GUI thread).
- Pages read the snapshot only. After this step grep `pages.rs` for `self.app()` and
  `crate::` calls inside drawing code: what is left must be free of disk, process and
  registry work.
- Slow one-off facts (is the CA trusted, is devstack on PATH, who holds a port, the age of
  `cacert.pem`) come from a "probe" job that runs when the page that shows them opens and
  after an action that changes them. While it runs the page says "Checking…".
- Test this step alone before any visual change: window and tray behave as before, Exit
  works with services running, on a process that has run 10 minutes.

**Sidebar.** 212 px, `SURFACE`, hairline on the right. Logo and "devstack" (semibold 16),
version under it. Eight items in three groups: Overview, Sites (with the site count) |
PHP, Databases, Install | Tools, Logs, Settings. "New project" is no longer a sidebar item:
`Page::NewProject` stays in the enum (the tray and `--page=new` use it) but leaves
`Page::GROUPS`, and the sidebar highlights Sites while it is open. At the foot, under the
small label "Open": localhost, Terminal, Mail inbox, www folder (the six buttons from the old
Overview; "Database" moves to the Databases header, "devstack folder" to Tools). Remove the
"N services running" line and the "Folder:" link; the control strip and Tools replace them.

**Control strip** on every page: a 54 px bar above the page, drawn as an
`egui::TopBottomPanel::top` between the side panel and the central panel.

- Left: one small light per **installed** service, in start order, in a rounded box. Each
  has hover text "MySQL: running" and a click goes to Overview.
- Then a sentence in semibold, and detail in `TEXT_2` that is cut with "…" when it does not
  fit:
  - nothing installed: "Nothing installed yet"
  - a service failed to start: "MySQL couldn't start" + the reason in red
  - nothing running: "Everything is stopped"
  - else "3 running" + "MySQL, Mailpit, Apache · PHP 8.4.1"
- Right: Reload (quiet button, hover text "Regenerate configs and restart only what
  changed"), Stop all (only when something runs), and the primary: "Start all", or "Start the
  rest" when some are up. No primary when everything set to start is already running. While
  a job runs the buttons are disabled and a spinner shows.
- This primary is the one exception to "one primary per page": it sits outside the page.

**Start failures become state, not a dialog.** Today a failed Start all opens "Some services
didn't start … The Logs page has the details."

- Add `DsError::PortInUse { sid, port, owner }` (`error.rs`), returned by `generic_start` and
  `Postgres::start` with the same sentence as now (but "Settings", not "Preferences").
- Add `App::start_all_detailed` that returns, per failed service, its id, name and error.
  `start_all` stays as a thin wrapper that returns the names (callers: `gui/mod.rs`,
  `cli.rs` `ds start`).
- `Outcome::StartFailed` carries those. A single Start (`Action::ToggleService`) that fails
  reports the same way instead of the "That didn't work" dialog. A stop that needs force
  still returns the error that opens the force dialog.
- `GuiApp` keeps `problems: BTreeMap<service id, problem>`. An entry goes away when the
  service is seen running or a new start is tried.
- A non-empty `StartFailed` raises the window from the tray (it does not today) and opens
  Overview.

**Dialogs.** Keep the modal for confirmations, password input, the share QR code and the
setup check. Make `dialog` a queue: today one slot is overwritten, and a late "That didn't
work" can replace the force-stop question during Exit, which leaves Exit dead. Force-stop
questions go to the front of the queue.

### 5.5 Overview

- Header: "Overview", and on the right "Versions from" with the project dropdown that exists
  today ("Default versions", then each site; a site without versions reads "name (default
  versions)").
- **Problem banner** when `problems` is not empty: icon, "MySQL couldn't start: port 3306 is
  in use by mysqld.exe (PID 1234)", one line of advice, and buttons. For a port conflict:
  "Change the port" (goes to Settings, Ports tab) and "Try again". For anything else: "Open
  the log" and "Try again". One banner per failed service.
- **Services table** in one sheet. Columns at 22 / 20 / 16 / 19 / 11 / 12 % of the width,
  with a small `TEXT_3` header: Service, Version, Port, Status, In Start all, (action).
  - Only installed services get a row. Under the table one line: "Not installed: PostgreSQL,
    MongoDB, Memcached. Install…" (link to Install).
  - Service: light, name in semibold, and a small second line where it helps ("Web server",
    "Not the web server").
  - Version: a dropdown when more than one is installed, else the folder name in mono. When
    the chosen project sets it: plain text and the neutral tag "project" with the hover text
    used today.
  - Port: mono. "80 · 443"; a pool as "10987–10996".
  - Status: "Running" in green followed by "· 2 h 14 min" in `TEXT_3`; "Stopped";
    "Partly running" in yellow; "Couldn't start" in red with the row on `ERR_WASH`. The
    uptime comes from the start time already stored in the process record (`ProcRec.ctime`).
  - In Start all: the switch (hover text "Start MySQL with Start all").
  - Action: small Start / Stop button.
  - The web server that is not chosen: status "Stopped", no switch, action "Switch to it"
    (goes to Tools).
  - PHP is not a row of its own. It is an indented row under the chosen web server: "PHP
    8.4.1" with "Main, inside Apache" or "Main, pool of 10 php-cgi processes", its version
    folder, its ports when it is a pool, its status, "With Apache" in place of the switch,
    and "Change" (goes to the PHP page). With no web server chosen there is no PHP row.
- **Nothing installed:** in place of the table an empty state: "Nothing is installed yet",
  one sentence that devstack downloads what you pick into its own folder, and three buttons:
  "Install the usual set" (primary), "Choose myself" (Install page), "I already have Laragon"
  (Settings, Laragon tab). "Install the usual set" is a new feature: it installs PHP 8.4,
  Apache, MySQL 8.4, Mailpit, Composer and phpMyAdmin, the installer's Recommended set.
  **Reuse `setup` in `cli.rs`** (move its body into a function in `packages.rs` or `core.rs`
  that both call) and take the package ids from `assets/packages.json`; do not write a second
  copy of the logic. It runs as one keyed job with progress in Activity.
- **Activity:** heading with "All logs" on the right, then the last 6 log lines in mono,
  errors red, warnings yellow. Empty: "Starts, stops and installs show up here."

### 5.6 Sites and New project

This page manages its own scrolling, like Logs: it is not inside the page-level scroll area.

- Header: "Sites", "Every folder in www opens at https://name.test" (real scheme and
  template), a "Filter sites" field (190 px, matches folder name and host), "Open www",
  "New project".
- Left, 330 px: one sheet with a scrolling list. A row: a light (lit when the web server is
  up), the host in semibold, a second line with the stack and versions ("PHP · Node" or
  "Uses PHP 7.4.33, MySQL 5.7.44"), and tags on the right: "Has versions" (neutral),
  "Shared" (green, while a tunnel runs). The selected row sits on `SIGNAL_WASH`.
  - No sites: empty state "No projects in www yet" with "New project" and "Open www".
  - Filter matches nothing: "No site matches “x”".
  - Under the list, when `sites::skipped` (A12, A14) is not empty: a yellow line "2 folders
    are not served" that opens a list with the reason for each.
- Right: one sheet with the selected site (the first one by default).
  - Title row: host (18 semibold), tags (stack, "HTTPS", "App server on port 8001", aliases),
    and the web folder path in mono on the right (hover: full path).
  - Action row: Open, Folder, Terminal, Share (or "Stop sharing"). "Terminal" is new: a
    terminal in the project folder. Reuse `winutil::open_terminal` (it takes a folder) by
    adding `App::open_terminal_in(&Path)` and making `open_terminal` call it with `www`.
    When shared: "Shared at <link>" with a small Copy button.
  - Group "Web folder": the dropdown and "Choose…" from today's editor, the error line, and
    today's hint "No index file here, but there is one in <folder>. Serve that folder".
  - (Part C adds "PHP for this site" and "Environment" here.)
  - Group "Versions for this project": one dropdown per tool in `PROJECT_TOOLS`, as today
    ("Default (php-8.4.1)", installed versions, "(Laragon)" suffix, "Install" link when none
    is installed). Text: "Used when you switch to this project. Tools left on Default use the
    default version." Then either the neutral tag "In use now" or a button "Switch to this
    project" (today's "Use this project"; `Action::Project`).
  - Save bar at the bottom of the pane, **only when something changed**: "Not saved yet.
    Saving reloads Apache." (name the real web server), Discard, Save. Clicking another site
    while there are unsaved changes does not switch; the bar says "Save or discard the
    changes to erp first."
- Under the split: "Aliases, another host name and HTTPS per site are set in usr/sites.json.
  Edit it".
- `ProjectDraft` stays; it is built when a site is selected (that reads the disk once, on a
  click, which is acceptable) and replaced when the saved site changes.

**New project** opens from the Sites button, the tray and `--page=new`. "Back to sites" at
the top right.

- "Project name" label and field (360 px) with today's live message underneath (the rules,
  "already exists", or "Creates www/x and opens at https://x.test").
- "Starting point": one sheet of radio rows (not a grid of tiles): name in semibold, one line
  of description (today's `recipe_hint`), and a neutral tag "PHP" or "Python". The selected
  row sits on `SIGNAL_WASH`. Select by the recipe's **name**, not its position in the list:
  the list is rebuilt on refresh and an index can point at another recipe. The tray's
  `Action::QuickApp(index)` stays; turn it into the name when it arrives.
- "Create project" (primary). Next to it one line: what it will use ("Uses PHP 8.4.1 and
  Composer 2.8. A database named invoice_app is created.") or what is missing ("Needs PHP
  and Composer first. Install"). While creating: "Creating…", a spinner and the last log
  lines, as today.
- After a successful create: clear the name, go back to Sites with the new site selected.

### 5.7 PHP, Databases, Install

**PHP**
- Header: "PHP", a lead ("Active: php-8.4.1-ts" or "PHP is not installed yet"), "Install a
  version".
- Sheet: "Main version" (description: "Every site uses it. Thread-safe build: Apache loads it
  as a module." or "Runs as a pool of php-cgi processes."; dropdown, or text + "project" tag
  when a project sets it); "php.ini additions" + Edit; "Limits and timezone" with the real
  values as the description ("512 MB memory · 256 MB uploads · 300 s · UTC") + "Change in
  Settings"; "Updates" + "Check now".
- "Running now": one row today: light, "PHP 8.4.1", "Inside Apache" or "Pool of 10 php-cgi
  processes on ports 10987–10996", and for a pool a small "Restart" button
  (`App::restart("php")` exists; add `Action::Restart(String)`). Part C adds a row per extra
  version.
- "Extensions": a "Filter extensions" field, a count ("16 of 28 on. Changing one restarts
  Apache." or "…restarts the PHP pool."), then the chips, enabled ones first. Chip text in
  mono 12.5. Empty filter result: "No extension matches."

**Databases**
- Header: "Databases", a lead with the real state ("MySQL 8.4.7 is running on
  127.0.0.1:3306." / "MySQL is stopped. Start it to use the tools below."), "Open backups",
  "Browse the data".
- Not installed: today's message with the Install link.
- Sheet: Version (dropdown; "Each MySQL series keeps its own data folder."); Data folder
  (path in mono, "Laragon's folder, used in place" when it is, Open); Root password (Copy,
  Change…, Enter existing…); "Create a database" with an inline name field and a Create
  button in place of the dialog (allowed: letters, digits, underscore; say so under the field
  when the name is wrong; disabled with the reason "Start MySQL first" when stopped);
  my.ini additions + Edit.
- "Backups": "Automatic backups" with the real numbers and, when known, "Last backup: today
  09:41" (state key `last_backup`), a quiet "Change" (Settings, Backups tab) and a switch
  that sets `backup.enabled` at once; "Back up now".
- "If the database won't start": one row, "Recover": "Moves the data folder aside (nothing
  is deleted) and starts with an empty one. Restore your databases from a backup afterwards."
  with the danger button "Move the data folder aside…". The confirm dialog stays.

**Install**
- Header and the "Check for new versions" button as today.
- Left, 190 px: the tool list with the installed count. Fix the labels in
  `menu::tool_label`: HeidiSQL, VS Code, DBeaver, PocketBase, ngrok, and so on, instead of
  "Heidisql", "Vscode". `tool_label` is also used for the tray's Quick add submenus, which
  get the better names too; check `quick_add_menu_is_grouped_by_tool` still passes.
- Right, sheet "Installed": per version the folder name in mono, a second line ("Installed ·
  main version", "Installed", "Laragon's copy, used in place"), then the neutral tag "In use"
  or the button "Make it the main version" (was "Use this one"), and a folder button with
  hover text. Nothing installed: "Nothing installed yet."
- Sheet "Available": per catalogue entry the label, a second line that tells the truth about
  the download ("Checksum verified" when the source publishes one; "No published checksum;
  downloaded over HTTPS" when it does not), and Install, or "Installing…" with a spinner.
- Footer: "Your own entries go in usr/packages.json. Edit it".

### 5.8 Tools and Logs

**Tools**
- Sheet 1: "Web server" (Apache / Nginx / None; "Serves the sites in www. Switching while
  running takes a few seconds."); "HTTPS for all sites" (switch); "Local CA": state tag
  "Trusted" or "Not trusted yet" and the button "Trust" or "Remove trust" (`ssl::untrust`
  exists; add `Action::UntrustCa`); "Other devices on your network" (switch; when on, the
  description turns yellow: "On: anyone on your network can browse everything in www at this
  computer's name or IP address").
- "Command line": "PATH" with the state in the description ("Currently on your PATH." /
  "Not on your PATH.") and **one** button, "Add to PATH" or "Remove from PATH"; "Terminal".
- "Maintenance": "Check the setup" (+ "Last run 09:40: no problems" only from a run in this
  session); "CA bundle" (+ "Updated 3 days ago" from the file's date, via the probe job);
  "Config folders": Generated configs, Logs, Apache additions, Nginx additions, devstack
  folder.
- Whether the CA is trusted (`ssl::is_trusted` runs certutil) and whether devstack is on PATH
  (a new read-only helper in `winutil.rs`) come from the probe job (5.4), never from the
  draw code. `winutil::update_user_path` treats any registry read error as an empty PATH and
  would then write a PATH with only devstack's folders **[audit]**: make it stop with an
  error instead.

**Logs**
- Header: "Logs", lead, Copy, Clear, "Logs folder".
- A row of filters: "Everything / Problems only"; a source dropdown ("devstack activity",
  then the `.log` files in the logs folder); a "Find in log" field.
- "devstack activity" is today's in-memory list. A file source shows the last 500 lines of
  that file, read by a job when it is chosen and on a "Refresh" button; no live follow.
- Copy copies what is shown. Keep the row-virtualised scroll area.

### 5.9 Settings

Tabs: General, PHP, Ports, Backups and sharing, Laragon. The save bar shows only when
something changed: "2 changes not saved yet. Saving reloads the web server.", Discard,
"Save changes" (primary; disabled while any field is invalid, and the invalid field says
why). Saving uses A1's changed-keys path.

- **General:** Host name (mono field; under it, when invalid: "Has to contain {name} once and
  make a valid host name, like {name}.test", see A4); Projects folder (path, "Choose…",
  "Use default"); Editor; Terminal (segments "cmd", "PowerShell", "pwsh", "Windows Terminal"
  for the stored values `cmd`, `powershell`, `pwsh`, `wt`); the four switches. No LAN switch
  here (A1).
- **PHP:** "Memory limit", "Largest upload", "Largest form post" as a number and a unit
  (MB / GB), with the PHP setting name in mono underneath. They store `512M` / `1G` as today.
  If the stored value is not a plain number with M or G (`-1`, `128K`, bytes), show a plain
  text field for that row instead, so a hand-set value is never rewritten. "Largest form
  post" smaller than "Largest upload" is an error: "Has to be at least as large as the
  largest upload (256 MB)." "Time limit" (number, "seconds", "0 means no limit");
  "Timezone" (text); "Build for new installs" (segments "Thread-safe" / "Non-thread-safe"
  for `ts` / `nts`); "php-cgi processes for the main PHP" (4 to 64); the two update switches.
- **Ports:** plain number fields (no drag-to-change), with real names: HTTP, HTTPS, MySQL,
  PostgreSQL, MongoDB, Redis, Memcached, Mailpit (two fields: mail in, inbox page), php-cgi
  pool (two fields: first port, fallback). Unknown keys from `settings.json` come last under
  their raw name. Errors: not 1-65535; the same port twice. A yellow note when a port is
  taken right now by another program ("3306 is in use right now by mysqld.exe"), from the
  probe job, and not when the owner is devstack's own running service.
- **Backups and sharing:** the switch, "How often: every [8] hours", "How many to keep: [5]
  backups", "New project creates a database", "New project opens the browser", "Keep
  cacert.pem up to date", "ngrok authtoken" (password field with Show / Hide).
- **Laragon:** as today, in the new row style. The line "Don't run Laragon and devstack at
  the same time…" becomes a note row with a yellow light.

### 5.10 Wording

Sentence case everywhere. Buttons say what happens. Errors say what is wrong and what to do.
No raw ids as labels (`ts/nts`, `wt`, port keys, tool ids). After the pages are done, read
every string once more against these rules, and grep for "Preferences", "Quick add" and
"Use this one".

### 5.11 Checking the UI

For each page group: build, run with `--page=<name>` against a prepared `dev-root`, take a
screenshot, and compare with the mockup side by side. Check each state the page has:

- Overview: running, a port conflict (hold the port with a throwaway listener of your own,
  for example a one-line Python server on the test MySQL port; never by touching the user's
  services), everything stopped, nothing installed (a fresh empty root via `DEVSTACK_ROOT`).
- Sites: none, several, filtered to none, unsaved changes, a shared site (needs an ngrok
  token: skip and say so if there is none), a skipped folder.
- Settings: each tab, an invalid field, the save bar.
- At the minimum window size (940 x 620) and the default (1140 x 760): nothing clipped,
  nothing overlapping, long host names and paths cut with "…" and shown in full on hover.
- Keyboard: Tab reaches every control, the focus ring shows, Enter and Space work.
- The tray: left click shows the window, the right-click menu works while the window is
  hidden, Exit works with services running. Use the message-posting method in CLAUDE.md.

Show the user the before and after screenshots in the chat reply.

---

## 6. Part C: changes to the per-site PHP handoff

`HANDOFF-per-site-php.md` was checked against the code on 2026-12-14. Its code map (section
3) was right, with one slip (`page_tools` is at line 1005, not 1006). After Parts A and B the
line numbers there are all stale: find code by name. Build it as written, with these changes:

1. **Do Part A first.** A2 (session folders), A8 (`set_project`), A9 (config changes not
   applied) and A10 (ports of a running pool) are in the code that feature extends.
2. **The UI goes into the new pages**, not the old inline editor: "PHP for this site" and
   "Environment" are groups in the Sites detail pane (5.6), the extra pools are rows under
   the web server on Overview (5.5) and in "Running now" on the PHP page (5.7), the version
   switch sits above the extension chips, and "php-cgi processes for a site's own PHP" is a
   row on Settings, PHP. Take the wording from the handoff's section 4.9 and the layout from
   `mockups/ui-redesign.html`.
3. **`http://localhost/<site>/` ignores the pin.** Through the catch-all host a pinned site
   runs on the main PHP and without its environment values. Decide with the user (section 9):
   either give the catch-all host a per-folder rule for each pinned site, or say on the site's
   pane that the pin applies to `https://<site>.test` only.
4. **`.htaccess` lines `php_value` / `php_flag`** stop working for a site that moves to
   php-cgi, and are a 500 error when the main PHP has no Apache module. When a site gets its
   own PHP, look for those lines in its web folder's `.htaccess` (in the job, not while
   drawing) and warn on the site's pane: "These lines only work with PHP inside Apache: move
   them to a .user.ini file."
5. **Changing `php.children` must not move the extra pools.** A running pool's ports come
   from its records (A10); the planner hands out blocks from what is recorded, and a size
   change restarts that pool.
6. **Two Laravel apps on the main PHP inside Apache** can read each other's `.env` values
   under load on Windows (one process, `putenv` is process-wide). That is true today too.
   Say it in the "What is this?" text of Environment and in the README: run
   `php artisan config:cache`, or give one of them its own PHP.
7. **Xdebug is one switch for all versions** (`php.xdebug`). Either make it per version in
   the same step, or say on the chip that it applies to every version.
8. **A proxied site has no PHP.** For a site with `"proxy"`, ignore `"php"` and `"env"` and
   hide those groups.
9. **`toggle_extension` takes a version** in that design; its callers are `cli.rs` and the
   `Action::Ext` handler in `gui/mod.rs`. `Action::Ext` is serialized: add a new variant
   with the version instead of changing the old one.

---

## 7. Done means

For every phase:

- [ ] `cargo build`, `cargo clippy --all-targets -- -D warnings`, `cargo test` pass; the
      output is in the report.
- [ ] New tests exist for every fix that can be unit-tested; each live check in this file was
      run and its result written down, or reported as "not run" with the reason.
- [ ] Every changed shared function: its callers are listed with what changed for them.
- [ ] No disk, process, registry or network work in drawing code (grep after B1).
- [ ] No colour outside `theme.rs`; no emoji; no nested sheets; one primary per page.
- [ ] Screenshots of the real window for every page and state in 5.11, at both window sizes.
- [ ] Tray checked on a process that ran 10 minutes.
- [ ] `ds doctor` clean in the test root.
- [ ] Docs updated (section 8).
- [ ] The report says what was created, changed and deleted (files, `dev-root`, test data),
      and that nothing in `D:\devstack` or `D:\laragon` was written.

---

## 8. Docs to update when the code is done

`CLAUDE.md`:
- Rule 14: the new palette names, "one family" in place of Bahnschrift, the control strip,
  the tag and light rules from 5.2 and 5.3.
- Rule 6: the maintenance thread (A7) and the two `generate` variants (A9).
- Rule 11: dotfiles are blocked by file name as well as by URL (after A11 is live-tested).
- Rule 13: statements go to the MySQL client on stdin.
- Rule 15: `set_project` and the PHP pool.
- Rule 18: host name template validation and the CA zone rule (A4), the hosts marker rule
  (A14), `sites::skipped` (A12).
- The map: `Snapshot`, the probe job, the new widgets, `App::hostname_template`,
  `start_all_detailed`.
- "First tasks" step 6 says 63 catalogue entries; `assets/packages.json` has 65.

`README.md`: the CA claim, the list of downloads without a checksum (the real list is longer:
PHP 7.0-7.3, Apache, Nginx, MySQL 8.0 / 8.4 / 9.x, PostgreSQL, ngrok, VS Code, phpMyAdmin 6,
the WordPress zip, GitHub assets without a digest), and new screenshots.

These are documentation files. If the project gets a git repository with the user's
`claude_docs` branch convention, docs go there, not on the code branch: ask.

---

## 9. Questions for the user (ask before the phase that needs the answer)

1. **Before anything:** can the C++ build tools be installed on this PC (needs an admin), or
   should the work happen on the other PC?
2. **Before anything:** `git init` here? Which branch does this go to?
3. **Before Part C:** was per-site PHP already built on the other PC? If yes, the code here
   is behind and Parts A and B should start from that copy.
4. **Before B0:** the new look changes rule 14 (the canvas is no longer pure black, headings
   are no longer Bahnschrift). Confirm, or keep black and Bahnschrift and take only the
   layout.
5. **Part C, item 3:** `localhost/<site>/` for a pinned site: make it follow the pin, or
   just say so in the UI?
6. **Installer (not in scope yet):** `C:\devstack` is writable by every Windows account
   (measured on `D:\devstack`: "Authenticated Users: Modify"). Tighten the folder's
   permissions in the installer, or change the default folder to the user's profile?
7. **Not in scope yet, want them?** Pinning CI actions, checking the VC++ download's
   signature, one root password per MySQL series, removing the CA and the hosts block on
   uninstall.

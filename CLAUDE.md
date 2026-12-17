# CLAUDE.md

devstack is a personal, portable Laragon-style local dev environment for Windows, written in
Rust. Two executables: `devstack.exe` (tray icon + window, egui) and `ds.exe` (command line).
Everything they need (config templates, the Quick add catalogue, icons) is compiled in, so an
installation is just those two files; all runtime data is created next to them.

It is a port of a Python prototype whose behavior was tested against real Apache, Nginx,
php-cgi, MariaDB, Redis and Memcached. The Rust version passed the same live tests on Linux.

## Development changes

See [contributor notes](docs/contributing/README.md) for the current module map.
Projects is the default home page. Services was previously called Overview.
The following historical checks apply to earlier revisions.

## Status (2026-12-14)

The fixes, the new window and per-site PHP from `docs/contributing/HANDOFF-fixes-and-ui.md` and
`docs/contributing/HANDOFF-per-site-php.md` are built. `cargo clippy --all-targets -- -D warnings` is clean and
42 tests pass. Live-tested in dev-root with Laragon's binaries:
* per-site PHP on Apache (module and non-thread-safe main) and on Nginx;
* environment values and HTTPS reaching php-cgi;
* switching the main PHP;
* stop all;
* the dotfile short-name fix (ENV~1).

Also tested live on 2026-12-14:
* MySQL 8.4 in dev-root: a database name with a space, backups (and a failing one keeping the
  good backup), the root password change through stdin, and a clean stop after a port change;
* the window restarting a killed pool process within 2 s;
* Settings saving only what changed there, through real clicks in the off-screen harness
  (`examples/settings_check.rs`);
* the installer: a renamed test copy installed silently, ran and uninstalled.

The window was checked from off-screen renders (`examples/shots.rs`) and a real screenshot;
the tray (menu, show, Exit with services running) was driven by posted messages on a window
that had run 10 minutes.

**Second audit, 2026-12-15** (three independent read-only reviews of the new code), fixed
the same day; 46 tests pass:
* Reload with a pool running rewrote the web config without certificate paths and Apache
  stayed down (`restart_changed_pools` called `configs::generate` on bare sites). Anything
  that renders configs goes through `generate_with_sites`. Live-tested: a PHP limit change
  with HTTPS on and two pools running.
* Start on an already running service cleared its "config changed" mark without a reload
  (`start_or_apply` now applies it); a web server version switch left the pools stopped; a
  bigger main pool could run into a site's pool (`restart_main_pool_if_changed` plans the
  ports again); a restarted pool keeps its port block; failed switches start the service
  again.
* Backups: a run with no databases makes no folder (it used to prune real backups);
  restore feeds the dump to the client's stdin (`source "file"` never worked); `ds db
  restore` exists. Live-tested with MySQL 8.4.
* The CA: a template suffix is a zone only with three labels or more (`{name}.co.uk`), and
  .local/.lan/.home/.corp/.internal sites get a zone each; `rules` in devstack-ca.json makes
  an older, broader CA be made again.
* A site's own network port (`"port"` in usr/sites.json, Sites page, `ds site <name> port`).
* Idle CPU: the cost is drawing (about 25 ms of CPU a frame on this PC, mostly in the
  graphics driver), so frames are what to save. A routine snapshot no longer asks for a
  frame (`Jobs::snapshot(urgent)`); with Apache and two pools running the window uses 3-5%
  of a core shown and 1.2% in the tray (the build before: 9%). `DEVSTACK_FRAME_STATS=1` logs
  frames per 10 s and the time of the ticker and of a frame.
* Installer: the folder is made private to the installing account (icacls), the VC++
  runtime must carry Microsoft's signature, a silent install never waits for a key, a
  silent uninstall keeps the data. Inno's DelTree does not follow junctions (tested).

Still open from the audits: one root password for every MySQL series; a half-made data
folder is never re-initialised; Apache stops before its new config is tested; `www_dir` on a
missing drive blocks startup; uninstall leaves the CA trusted and the hosts block; CI
actions are pinned by tag, not by commit; no cross-process lock on tmp/state.json (ds and
the window); the PID-reuse check is skipped when a process's start time couldn't be read.

**Building on the user's PC** (no admin rights): Rust is in `%USERPROFILE%\.cargo\bin`, the
C++ tools are a portable copy in `D:\laragon\bin\msvc`. Neither is on PATH. Run cargo as
`cmd /c "call D:\laragon\bin\msvc\setup_x64.bat && "%USERPROFILE%\.cargo\bin\cargo.exe" build"`,
with `RC_PATH` set to `D:\laragon\bin\msvc\Windows Kits\10\bin\10.0.28000.0\x64\rc.exe` so the
icon and version info get embedded (build.rs reruns when it changes). Installer: Inno Setup is
per-user at `%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe`; run it on `installer\devstack.iss`
with `/DAppVersion=<version> /DSourceDir=..\target\release` after a release build.
**`D:\devstack` was installed with this installer (same AppId):** running a new setup exe
upgrades it in place and closes the running devstack. Test installers as a renamed copy
(another AppId and name), and leave out the uninstall's `autostart off` step: the Run entry
is shared by name.

## First tasks on Windows (do these in order)

Steps 1-3 are done (2026-11-09): it builds on Windows with no errors or clippy warnings,
`cargo test` passes, and `ds status` / `ds doctor` / `ds add composer phpmyadmin` work.
Laragon also uses ports 80, 443, 3306, 1025 and 8025; quit it before step 4.

Live-tested on Windows (2026-11-11) with Laragon's Apache 2.4.62, Nginx 1.27.3 and PHP 8.3.16
on ports 18080/18443 in dev-root: Apache with PHP as a module, Nginx with the php-cgi pool,
switching between them while running, HTTPS with the name-constrained CA (OpenSSL and
Schannel accept it), a project web folder, dotfile blocking, the host-name guard, stop.
Still untested: MySQL/MariaDB and the other databases actually starting, the UAC hosts
helper end to end, the installer. The tray was tested on 2026-11-12 by posting its messages
(see "The window and the tray"); real clicks and a database force-stop during Exit weren't.

1. Toolchain: `winget install Rustlang.Rustup` and the MSVC build tools
   (`winget install Microsoft.VisualStudio.2022.BuildTools --override "--wait --passive --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"`).
2. `cargo build`, then `cargo clippy --all-targets` (keep it warning-free).
3. `cargo test` must pass.
4. `cargo run --bin devstack` (data goes to `./dev-root`, see `.cargo/config.toml`) and walk
   through: Quick add PHP 8.4 + Apache + MySQL 8.4 + Mailpit + Composer + phpMyAdmin → Start All
   → UAC prompt for hosts → Tools > Trust the local CA → create `dev-root/www/test` →
   https://test.test works without a warning → New project > Laravel → Tools > Nginx → Stop all.
5. Check the Windows-only behaviors: tray icon (left click shows the window, right-click menu
   is current and works while the window is hidden), closing the window hides to the tray,
   single instance (second launch focuses the first), Tools > PATH add/remove, Run at startup,
   Terminal button, `bin/current/*` junctions, Share (needs an ngrok token).
6. `ds resolve` (hidden) looks up every Quick add entry without downloading and prints URL,
   folder and checksum type; all 63 resolved on 2026-11-09 (the catalogue has 65 now). Installed for real so far:
   composer, composer-lts, phpmyadmin, python-3.12, php-7.1. Still to try: the big ones
   (Apache, MySQL, MariaDB, PostgreSQL, MongoDB) and actually starting them.
   **MySQL entries are pinned versions** (`"urls"` = Downloads/ then archives/ on
   cdn.mysql.com): dev.mysql.com answers devstack's client with 403, so it can't be scraped.
   Bump the versions in `assets/packages.json` when MySQL releases.
7. `scripts\build-installer.ps1` → `dist\devstack-setup-<version>.exe`. Test it in Windows
   Sandbox: install to C:\devstack with the Recommended set, run, uninstall.
   Releases come from GitHub Actions (`.github/workflows/build.yml`): pushing the tag
   `v<version in Cargo.toml>` publishes the installer, a portable zip and SHA256SUMS.txt; a
   tag that doesn't match Cargo.toml fails the build.

## Map

| File | What it does |
|---|---|
| `src/core.rs` | `App`: start_all (`start_all_detailed` for the window) / stop_all / reload / switch_version / set_web_server / set_ssl / projects (`set_project`, `save_site`, project-aware `active`) / extra PHP pools (`start_pools`, `stop_unneeded_pools`, `restart_pool`) / configs not applied yet (`config_dirty` in state) / `hostname_template` / PATH / doctor. The CLI and GUI only call this. |
| `src/services.rs` | `Service` trait (default methods do port checks, spawn, health check, stop) + one struct per program: Apache, Nginx, Php (the main php-cgi pool), MySql, Postgres, Mongo, Redis, Memcached, Mailpit. Plus the extra PHP pools (`extra_pools`, `php_plan_pools`, `start_extra_pool`, `stop_extra_pool`, healing in `php_heal`). |
| `src/configs.rs` | Renders `assets/templates/*.j2` (minijinja) into `etc/` (php.ini into the PHP folder, one per extra pool version too). Returns which configs changed (`php:<version>` for a pool's php.ini). Sizes and the timezone are checked before they reach a template (`valid_size`). |
| `src/sites.rs` | Each folder in `www/` → a site (`{name}.test`; docroot = `public/` if present, else the folder, or `"docroot"` in `usr/sites.json`: a folder inside the project, validated by `clean_docroot`; `"proxy": <port>` forwards the site to an app server; `"versions"` makes it a project; `"php"` pins the site's own PHP; `"env"` holds values passed to its PHP, checked by `env_problem`). `discover_all` also returns the folders it skipped and why (`Skipped`). `template_problem` / `template_or_default` check the host name template. |
| `src/hosts.rs` | Owns one marked block in the hosts file; writes through a UAC helper only when it changed. |
| `src/laragon.rs` | Working with an existing Laragon in place: its www, its versions (`Version.external`), its data folders; detection; the database-upgrade guard. |
| `src/ssl.rs` | Local CA + per-site certs (rcgen), trust via `certutil -user`. The CA has X.509 name constraints (local zones + loopback only); `ensure_ca_covers` remakes it when a site needs a new zone. |
| `src/packages.rs` | Quick add: resolvers → download → checksum → extract to `bin/<tool>/<folder>/`. `discover` finds new series + Laravel majors (tmp/discovered.json). Sources: php (releases.json, archive folder for 7.0-7.3), mysql (walks cdn.mysql.com patches), python (official NuGet package, SHA-512), mariadb (REST API, SHA-256), node, composer (`lts` = 2.2), github, go, phpmyadmin, postgresql, mongodb, scrape, url (`urls` = mirrors). |
| `src/updates.rs` | Daily: newest PHP patch per installed series, cacert.pem refresh. |
| `src/database.rs` | MySQL tools (create db, root password, backups, recover/restore), PostgreSQL backup, scheduled backups. |
| `src/quickapp.rs` | Quick app recipes (built-in list merged with `usr/quickapps.json`): blank, zip, composer, command, python (.venv + pip + commands, proxy site on a free port 8001+, `run.bat`, dev server opened in a console). Composer 2.2 LTS is picked automatically for PHP < 7.2.5. Laravel majors come from Packagist (`laravel_recipes`). |
| `src/share.rs` | ngrok tunnel and its public URL. |
| `src/winutil.rs` | **All Win32 code**: UAC elevation, user PATH, autostart, junctions, show/hide window, single instance, terminals. |
| `src/procs.rs` | Detached spawning, PID + start-time tracking in `tmp/state.json`, port owners (netstat2/sysinfo). |
| `src/versions.rs` | `TOOLS`: tool → bin folder + executable(s). A version is any subfolder containing the exe. |
| `src/gui/mod.rs` | Window shell (sidebar, control strip, save bars, a queue of modal dialogs), background jobs (`Jobs::spawn` with a panic guard, `spawn_keyed` for "Installing…" state), `Snapshot` (everything the pages show, built on a background thread every 2 s and after each job), `Probe` (slow facts: CA trusted, on PATH, busy ports), start failures kept as `problems` for the Overview banner, the ticker (PHP pool healing; backups and update checks on a thread of their own). `devstack.exe --page=install:php` opens on a page. `render_pages` (feature `shots`) draws pages to PNG off-screen. |
| `src/gui/pages.rs` | The pages: Overview, Sites (list + detail pane, `SiteDraft`), New project, Install, PHP, Databases, Tools, Logs, Settings (`Prefs`: saves only the keys changed on the page). Draw from the `Snapshot` only, push `Action`s. |
| `src/gui/theme.rs` | The look: palette, Windows fonts (Segoe UI, Segoe UI Semibold, Cascadia Mono / Consolas) and Segoe Fluent Icons, hand-painted widgets (buttons, toggle, status light, tags, chips, segmented control, tabs, sheet rows, banner, empty state, cut-off data text). |
| `examples/shots.rs` | `cargo run --example shots --features shots -- <dir> [WxH] <page>...`: renders the real window's pages to PNG without a visible window (works on a locked PC). |
| `examples/settings_check.rs` | `cargo run --example settings_check --features shots -- <dir>`: clicks through Settings off-screen and checks that saving leaves settings changed elsewhere alone. The painted widgets carry accessibility labels (`widget_info`), so the harness (and screen readers) can find buttons by name. |
| `src/gui/menu.rs` | The tray's right-click menu model (`Node`s carrying `Action`s). `Action` is also what the window's pages emit. |
| `src/gui/tray.rs` | Tray icon (Windows only at runtime). The menu is built from the model when it's right-clicked and shown with `winutil::popup_menu`. |
| `examples/make_icons.rs` | Draws the logo (three rack units with status lights) and writes `assets/icon-*.rgba`, `devstack.ico`, `logo.png`. |
| `src/cli.rs` | `ds` commands, plus hidden `_elevated hosts <file>` and installer helper `setup`. |
| `installer/devstack.iss` | Inno Setup script: folder choice, component downloads (`ds setup`), PATH/autostart tasks, VC++ runtime, clean uninstall. |

## Rules

1. **Generated files are disposable.** Never hand-edit `etc/`. Customization goes in `usr/`
   (appended files, extra `*.conf`, template overrides in `usr/templates/`).
2. **No hardcoded absolute paths.** Everything derives from the root (folder of the exe, or
   `DEVSTACK_ROOT`). Config files use forward slashes (`util::fwd`).
3. **Databases are never killed silently.** MySQL/PostgreSQL stop with their shutdown command;
   on timeout `stop()` returns `DsError::NeedsForce` and the UI asks.
4. **The main process never runs elevated.** Admin work goes through `winutil::run_elevated`
   → `<exe> _elevated …`, doing one task.
5. **`util::run()` only for short commands.** Commands that leave background processes
   (pg_ctl start) use `run_logged()`, or inherited pipes make `run()` hang.
6. **Locking:** public `App` operations take `op_lock`; internal `*_inner` helpers assume it's
   held. `op_lock` is a plain Mutex, not re-entrant: before adding `self.lock()` anywhere,
   check that no caller already holds it. `App::generate` takes it; code that already holds
   it (a service's prepare) calls `generate_locked`. Configs written while a service runs
   are remembered in state (`config_dirty`) and applied by the next Reload. PHP healing
   uses `try_lock`; scheduled backups and update checks run on their own thread without the
   lock (a dump can take an hour; `daily` may call `switch_version`, which locks).
7. **Win32 code only in `winutil.rs`** (plus the HWND lookup in `gui/mod.rs` and creation flags
   in `procs.rs`/`util.rs`). Keep everything else cross-platform so it can be tested on Linux.
8. The GUI thread never blocks: slow work goes through `Jobs::spawn`.
9. Downloads with a published checksum are verified; mismatches are hard errors. Downloads
   are HTTPS only.
10. **Untrusted names are validated before they touch the disk or admin code.** Folder and
    file names from download sources go through `util::safe_file_name`; host names (from
    `www/` folders, the host name template, `usr/sites.json`) through `sites::valid_host`,
    because they end up in the hosts file. The elevated hosts helper only accepts
    `127.0.0.1 <host>` lines (`hosts::block_is_safe`) and ignores `DEVSTACK_HOSTS`.
11. **Local only by default.** Apache/Nginx listen on 127.0.0.1 unless `lan_access` is on
    (Tools page, `ds lan on`); every other service always binds 127.0.0.1. Dotfiles
    (`.env`, `.git`) are never served: Apache refuses them by URL and by file name, so a
    Windows short name (`ENV~1`) is refused too (live-tested 2026-12-14).
12. **A Quick add install never switches versions.** `packages::pin_version` saves the
    version that was active before (`versions.<tool>`); only `switch_version` changes it.
13. Secrets stay off command lines (ngrok gets `NGROK_AUTHTOKEN`, MySQL tools read
    `etc/mysql/client.cnf`, SQL goes to the mysql client on stdin, `ds db password` reads
    the password from stdin when it isn't given).
14. **The look (gui/theme.rs).** Warm near-black canvas (`CANVAS`), one surface level
    (`SURFACE`, never a sheet in a sheet), hairlines (`LINE`). One type family: Segoe UI,
    Semibold for titles, monospace only for data. Signal orange only for the one main action
    on screen and for selection; green only for "running" (and a live share). Tags are
    neutral otherwise. The status lights are the one bold element; colour is never the only
    signal. A control strip above every page (lights, one sentence, Reload / Stop all /
    Start all). No colours outside theme.rs; `TEXT_3` only on CANVAS and SURFACE (contrast).
    No nested popup menus in the window (pages instead); sentence-case copy; icons from
    Segoe Fluent Icons, never emoji. Disabled buttons say why on hover. Check changes with
    pictures of the real window (`examples/shots.rs`, or `--page=` and a screenshot).
15. **Projects.** A site with `"versions"` in usr/sites.json is a project. `App::active(tool)`
    = the chosen project's version, else the default (`versions.<tool>` in settings,
    `App::default_version`). The choice and its versions live in tmp/state.json
    (`"project"`). `set_project` restarts running services whose version changes, starts
    again what it stopped if a database refuses to stop, and syncs the PHP pool; while a
    project sets a tool, `switch_version` only changes the default. Quick add pins
    defaults, never project versions.
15b. **A PHP version per site.** `"php"` in usr/sites.json beats the project and the default.
    Every pinned version that isn't the main PHP runs as its own php-cgi pool
    (`php.site_children` processes, default 4) on a block of ports after the main pool
    (blocks in state `php_pools`, records under procs `php:<version>`, looked up as one key,
    never as a dotted path). A pool runs while the web server runs; Reload starts and stops
    pools as pins change and restarts a pool whose php.ini or size changed. Apache sends a
    pinned site to `balancer://php_<slug>/` from its vhost; Nginx to `upstream php_<slug>`.
    A pool starts its first process alone, then the rest, and retries a member that dies
    while starting once. `http://localhost/<site>/` uses the main PHP. Xdebug is one switch
    for every version.
15c. **A site's own network port.** `"port"` in usr/sites.json: the web server also listens
    on that port on every interface (whatever `lan_access` says: it is an explicit share of
    one site) and serves the site there, with its own PHP and values, so other devices reach
    it at `http://<this PC's IP>:<port>/`. Apache: `Listen <port>` and the site's vhost is
    `<VirtualHost *:80 *:<port>>`; Nginx: `listen <port> default_server` in the site's
    server. `sites::port_problem` refuses ports below 1024, devstack's own ports, a port
    another site has, and one a file in usr/apache already opens. The ports are part of the
    web server's `ports()`, so a taken one is reported like any port conflict.
16. **New versions appear by themselves.** `packages::discover` (daily, `ds discover`, Install
    page button) adds new series to tmp/discovered.json and Laravel majors from Packagist;
    `catalogue()`/`recipes()` merge them. Odd Node majors only while newest. MySQL LTS entries
    walk cdn.mysql.com for newer patches (`"type": "mysql"`); never scrape dev.mysql.com.
17. **Laragon's folders are read, never written.** Versions with `external: true` are used in
    place: php.ini goes to `etc/php/<version>/` (`configs::php_ini_dir`), phpMyAdmin is never
    taken from Laragon (devstack writes its config), Recover refuses Laragon's data folder,
    and only Laragon's own MySQL/MariaDB builds open its databases unless
    `laragon.allow_upgrade` is on (`laragon::check_data_version`). PHP auto-update ignores
    external versions. `laragon::owns` excludes devstack's own root (dev-root sits inside
    Laragon's www on this machine).
18. **Security invariants** (audit of 2026-11-11; keep them when changing these areas):
    * The elevated helper (`cli::run` → `hosts::apply_staged`) runs before `App::new`, reads
      one staged file, writes only the real hosts file, finds Windows' files with
      `winutil::system_dir()` (never env vars or PATH), and makes no backup itself.
    * The catch-all localhost vhost rejects any Host that isn't `localhost`, the computer's
      own name or an IP literal (DNS rebinding); phpMyAdmin and phpinfo are loopback-only.
    * `packages::client()` is `https_only` (no https→http redirects).
    * tmp/discovered.json is trusted only for the shapes `discover` writes
      (`trusted_discovered`, the filters in `discovered_laravel`).
    * Values that reach config templates are numbers (`configs::ports`), single lines
      (`one_line`), checked sizes (`valid_size`), validated names, or escaped (`| php` in
      PHP strings). A site's environment values pass `sites::env_problem` (no quotes,
      backslashes, `$`, `%` or line breaks; reserved names refused).
    * The host name template passes `sites::template_problem` (else `{name}.test` is used),
      and a one-label template suffix is never a CA zone (`ssl::zone_for`, `zone_allowed`):
      `{name}.dev` must not make the trusted CA valid for all of `.dev`.
    * Folders whose path holds `"`, `$`, `;`, `{` or `}` are not served (`sites::Skipped`).
    * The elevated hosts helper accepts only the exact BEGIN/END lines devstack writes and
      refuses a lone `\r`; an unterminated block loses only its own `127.0.0.1` lines.
    * `usr/sites.json` docroot must stay inside the project (`sites::clean_docroot`).
    * Spawned services don't inherit ds's own stdio (`winutil::keep_std_handles_private`).
    * Scripts are started as the script itself, never `cmd /k <path>` (an `&` in a path).
      The Windows Terminal option is the one exception: it has to go through wt.exe.

## Old versions

* PHP 7.0/7.1 need `extension=php_x.dll` (configs pass `php_ext_dll`); 7.0 gets
  `serialize_precision = 17`. mbstring is loaded before exif.
* MySQL 5.6 has no `--initialize`: the data folder is copied from the zip's `data/`. It links
  the Visual C++ 2010 runtime (`services::mysql_missing_runtime` checks before starting);
  5.7+ use the current runtime. Password changes fall back to `SET PASSWORD` on 5.6.
* Apache Lounge builds are now VS18 (Visual Studio 2026) and want a 14.50+ VC++ runtime;
  the installer and `ds doctor` check the version, not just presence.

## How PHP is wired (and why)

* Apache loads PHP as a module (`php8apache2_4.dll`, thread-safe builds; Quick add defaults to
  `ts`). Apache gets the PHP folder on PATH so extension DLLs load. php.ini changes restart Apache.
* Nginx uses the php-cgi pool: N processes from port 10987 (fallback 20987), healed every 2 s.
* NTS builds (no Apache module, e.g. most of Laragon's) with Apache: mod_proxy_fcgi to the
  php-cgi pool through `balancer://php`. Two Windows traps, both in httpd.conf.j2: the handler
  needs the trailing slash (`proxy:balancer://php/`, else AH01144 and a 500 on every page),
  and Apache sends `SCRIPT_FILENAME` as `/C:/path%20x/index.php`, which php-cgi can't open
  ("No input file specified"), so `ProxyFCGISetEnvIf` strips the slash and unescapes it.
  Live-tested 2026-11-11 with Laragon's PHP 8.4.1 NTS: Laravel/WordPress `.htaccess` rewrites,
  PATH_INFO, spaces in paths, aliases (dashboard, phpMyAdmin) all work.

## The window and the tray (why it's done this way)

eframe draws only when winit turns a WM_PAINT into RedrawRequested, and a window that
doesn't draw also never handles what's sent to it (Exit, Show). So:

* "Hide to the tray" parks the window as a minimized tool window at -32000 (no taskbar
  button, not in Alt+Tab, still drawing once a second), never SW_HIDE: a hidden window gets
  no WM_PAINT, eframe spins a CPU core and Exit with services running never happened
  (`winutil::hide_window` / `show_window`). `--hidden` parks on the second frame, because
  eframe shows the window after the first.
* The tray menu is a plain Win32 popup built at the right click (`winutil::popup_menu`,
  TPM_RETURNCMD, ids 1..n), never a tray-icon/muda menu. muda numbers every item it ever
  creates from one counter and the click comes back in WM_COMMAND, which carries 16 bits:
  rebuilt every 2 s, the ids passed 65535 after six minutes and every tray click was then
  dropped silently (v1.0.0; Exit "didn't work"). Dropping a muda menu inside its own click
  handler also panics ("RefCell already borrowed").
* Tray handlers run inside tray-icon's window procedure: never show the window there.
  `Jobs::show` queues `Msg::Show`; `tray::remove` hides the icon and forgets the objects
  (process::exit still runs TLS destructors).
* Test tray changes on a process that has run for 10 minutes, not only on a fresh one.
* winit can lose a redraw around the tray menu's modal loop (eframe then spins without
  drawing); the ticker invalidates the window when no frame ran for 3 s.
* Exit: nothing running → leave at once from the tray handler. Otherwise the tray menu and
  tooltip say "Stopping services, then closing…" and the window only comes up if a database
  needs a force stop.
* Testing without clicking: post the tray-icon callback message (6002 with WM_RBUTTONDOWN
  then WM_RBUTTONUP for the menu, or WM_LBUTTONUP to show) to the process's `tray_icon_app`
  window, then keys to the `#32768` menu window (Up + Enter = Exit; MN_GETHMENU reads the
  items). The menu opens at the real pointer with Exit under it, so a real click while a
  test runs chooses Exit.

## Adding things

* **A service:** implement `Service` in `services.rs`, add it to `services::all()`, add the
  tool to `versions::TOOLS`, defaults to `settings::defaults()` (services + ports).
* **A Quick add package:** `assets/packages.json` (built in) or `usr/packages.json` (local).
* **A Quick app recipe:** `assets/quickapps.json` / `usr/quickapps.json`.
* **A config template:** `assets/templates/<tool>/x.j2`, register it in `assets.rs` and
  `configs::outputs()`.

## Testing

* `cargo test` runs anywhere (hosts block, versions, sites, certs incl. `openssl verify`,
  config rendering, menu ids, catalogue regexes).
* The core runs on Linux (`util::exe()` strips `.exe`); it was live-tested by symlinking Linux
  binaries into a fake `bin/` tree. Use `DEVSTACK_ROOT` and `DEVSTACK_HOSTS` to point at a
  test folder and a fake hosts file.
* `ds doctor` after changes; failing services include their last log lines in the error.
* **Anything that runs `prepare` (start, reload, set_project, quick app) syncs the hosts
  file.** In tests use the `fake_hosts(&root)` helper in tests/basics.rs; when trying things
  against dev-root, set `DEVSTACK_HOSTS` to a fake file first, or Windows will ask for admin
  rights to edit the real one.
* Real servers without touching the machine: turn on `ds laragon on` in dev-root (Laragon's
  binaries), set test ports (18080/18443) and `www_dir` "" in dev-root/settings.json, keep
  `laragon.data` false, start single services (`ds start apache`), never plain `ds start`
  (that would open Laragon's databases).
* GUI changes: check with pictures of the real window: `cargo run --example shots --features
  shots -- <dir> [WxH] <page>...` (off-screen, also on a locked PC; render at 1140x760 and at
  the minimum 940x620), or `devstack.exe --page=<name>` and a screenshot.
* A dev-root that never touches Laragon's projects or databases: `laragon_dir` set,
  `laragon.versions` true, `laragon.data` false, `www_dir` "", test ports (18080/18443, php
  30987/31987 because an installed devstack may hold 10987). Don't use `ds laragon on` for
  this: it also switches on Laragon's www and databases.

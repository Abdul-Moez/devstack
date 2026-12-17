# Handoff: a PHP version per site, running side by side (devstack)

> **Status 2026-12-14: built** in `d:\laragon\www\devstack` together with
> `HANDOFF-fixes-and-ui.md` (the UI went into the new window, not the old inline editor).
> Decisions taken: a pin to a missing version warns and runs on the main PHP;
> `php.site_children` is 1-32 (default 4); `http://localhost/<site>/` stays on the main PHP
> (the Sites page says so); CLI is `ds site <name> php|env`; version not bumped (still 1.0.1).

Written 2026-12-10 on the user's first PC, for Claude Code on the user's other PC, which has
the Rust + MSVC toolchain. Everything below was discussed and decided in one session on
2026-12-10. **No Rust code has been written yet.** The design is settled and there is a
clickable HTML mockup of the UI.

Read this file top to bottom before you touch anything. Then read the repo's `CLAUDE.md`
(the project rules) and open `mockups/per-site-php.html` in a browser: it is the source of
truth for the UI.

---

## 0. Status in one paragraph

The user found a colleague's `.bat` script that runs Maktaba ERP on PHP 7.4 and two Laravel
apps on PHP 8.6 at the same time (PHP's built-in server, one per port). They asked whether
devstack can do the same. We designed **per-site PHP versions**: every site can pin its own
PHP, and each extra version runs as its own pool of `php-cgi` processes next to the main PHP,
with any number of versions at once. Sites can also get **environment values** (e.g.
`APP_ENV=maktaba`), with an in-app explanation. The UI mockup is done and tested. Building
didn't happen on the first PC because it has no Rust or MSVC (and the user has no admin
rights there), so the user moved to this PC. **Your job: build it, test it for real, build
the exe/installer.** Before starting, ask the user which branch it goes to (see §9 rule 13).

---

## 1. Files that come with this handoff

| File | What it is |
|---|---|
| `HANDOFF-per-site-php.md` | This file. |
| `mockups/per-site-php.html` | Self-contained mockup (CSS + JS + logo embedded, ~70 KB). Open it in any browser. It has a "Highlight what's new" switch (dashed outlines on everything new) and a Reset button. |
| `mockups/checks/*.js` | The Playwright scripts used to test the mockup (headless Edge). Paths inside point to the first PC (`D:/laragon/www/maktaba-e2e/node_modules/playwright`, `file:///D:/laragon/www/devstack/...`); adjust them before you run them. |

The repo snapshot these notes refer to: `d:\laragon\www\devstack` on the first PC,
`Cargo.toml` version **1.0.1**. That folder was **not a git repository**. The project is on
GitHub (`github.com/Abdul-Moez/devstack`, per an earlier session's notes; confirm with the
user). Line numbers below are from that snapshot. Re-check them in your checkout.

---

## 2. Background: the colleague's script and what it taught us

### 2.1 The script (verbatim; it has no secrets)

```bat
@echo off
rem Local Maktaba set: Maktaba ERP (old PHP 7.4) on :8081 + new POS (di-pos, PHP 8.6) on :8002
rem + Finance Shariah System (PHP 8.6) on :8003. ERP stays on PHP 7.4 - only POS and FSS run on PHP 8.6.
rem Each server gets its own minimised window - close that window to stop it. Already-running servers are left alone.
setlocal
set "PHP_ERP=D:\laragon\bin\php\php-7.4.19-Win32-vc15-x64\php.exe"
set "PHP_POS=D:\laragon\bin\php\php-8.6.0-Win32-vs18-x64\php.exe"
set "ERP=D:\xampp\htdocs\erp\erp-maliyat"
set "POS=D:\laragon\www\erp_upgrade_pos"
set "FSS=D:\laragon\www\finance-shariah-system"
rem router = what Apache + .htaccess do, plus the mcrypt polyfill; it also blocks Login/DbStrutreChanges so the shared DB is never changed
set "ROUTER=D:/laragon/www/erp_upgrade_pos/tools/demo/erp-local/router.php"

if not exist "%PHP_ERP%" echo [ERROR] PHP 7.4 not found: %PHP_ERP% & goto :end
if not exist "%PHP_POS%" echo [ERROR] PHP 8.6 not found: %PHP_POS% & goto :end
if not exist "%ROUTER%"  echo [ERROR] ERP router not found: %ROUTER% & goto :end

netstat -ano | findstr ":8081 " | findstr LISTENING >nul
if errorlevel 1 (
    start "Maktaba ERP 8081 - PHP 7.4" /min /D "%ERP%" "%PHP_ERP%" -d display_errors=1 -d log_errors=0 -d max_input_vars=100000 -d post_max_size=20M -S 0.0.0.0:8081 -t "%ERP%" "%ROUTER%"
    echo Maktaba ERP started  : http://127.0.0.1:8081  ^(PHP 7.4^)
) else (
    echo Maktaba ERP already running on :8081
)

netstat -ano | findstr ":8002 " | findstr LISTENING >nul
if errorlevel 1 (
    rem APP_ENV=maktaba makes Laravel read .env.maktaba instead of .env (falls back to .env if missing)
    set "APP_ENV=maktaba"
    start "Maktaba POS 8002 - PHP 8.6" /min /D "%POS%\public" "%PHP_POS%" -S 0.0.0.0:8002 -t . ..\vendor\laravel\framework\src\Illuminate\Foundation\resources\server.php
    echo Maktaba POS started  : http://127.0.0.1:8002  ^(PHP 8.6^)
) else (
    echo Maktaba POS already running on :8002
)

netstat -ano | findstr ":8003 " | findstr LISTENING >nul
if errorlevel 1 (
    rem clear the POS's APP_ENV=maktaba so FSS reads its own .env
    set "APP_ENV="
    start "Finance Shariah 8003 - PHP 8.6" /min /D "%FSS%\public" "%PHP_POS%" -S 0.0.0.0:8003 -t . ..\vendor\laravel\framework\src\Illuminate\Foundation\resources\server.php
    echo Finance Shariah started: http://127.0.0.1:8003  ^(PHP 8.6^)
) else (
    echo Finance Shariah already running on :8003
)

:end
endlocal
```

### 2.2 What it does

- Three separate `php.exe -S` processes (PHP's built-in web server, which is web server and PHP in one process). Each uses its own `php.exe`, so each gets its own version: 8081 ERP on 7.4.19, 8002 POS on 8.6.0, 8003 FSS on 8.6.0.
- `php -S` ignores `.htaccess`, so the ERP needs `router.php` for URL rewrites. The router also loads an **mcrypt polyfill** (PHP 7.2+ has no mcrypt) and **blocks `Login/DbStrutreChanges`** so the shared dev database's structure is never changed. The Laravel apps use Laravel's own `server.php` (what `php artisan serve` uses).
- `APP_ENV=maktaba` is set for the POS process and cleared for FSS, because both run PHP 8.6.
- It skips a port that is already listening; closing a window stops that server.

### 2.3 Why "you can't run two PHP versions at once" was half true

Windows runs any number of PHP processes of different versions. The limit is **one Apache with PHP loaded as a module** (mod_php: exactly one PHP per Apache process). That's how Laragon works, and how devstack works today. devstack also has a single global "active" PHP: either Apache's module or one php-cgi pool. Projects switch that version; they don't run side by side.

### 2.4 Problems with the script (told to the user)

- **One request at a time.** The built-in server is single-threaded on Windows (`PHP_CLI_SERVER_WORKERS` isn't supported on Windows). Pages that fire several AJAX calls queue them, and a page that requests its own URL hangs. The colleague even tried `# PHP_CLI_SERVER_WORKERS=4` in the POS `.env` (commented out).
- **Open to the LAN.** `0.0.0.0` plus `display_errors=1` (and `APP_DEBUG=true` in the POS) means anyone on the network can open the apps and see error details.
- **No HTTPS and no `.test` names.** That's why the ERP's `config.php` had to be patched to stop forcing `https://`.
- **Cookies are shared across ports** on 127.0.0.1. Not a problem here: the ERP uses `ci_session` and the POS uses `laravel_session`.
- **Written for another PC.** On the first PC, `D:\xampp\htdocs\erp\erp-maliyat`, `D:\laragon\www\erp_upgrade_pos`, `D:\laragon\www\finance-shariah-system` and the router don't exist. Both PHP builds do exist (`D:\laragon\bin\php\`).

### 2.5 Options we gave the user

1. **Works today, no code:** run `php -S 127.0.0.1:8002` yourself and add `{"pos": {"proxy": 8002}}` to `usr/sites.json`. devstack forwards `https://pos.test` there. It's still single-threaded.
2. **The proper feature (chosen):** per-site PHP via per-version php-cgi pools. The rest of this file is about option 2.

---

## 3. How devstack does PHP today (code map; line numbers from the 1.0.1 snapshot)

- `src/services.rs` **392–510**, the PHP pool:
  - `php_children` reads `php.children` (default 10, clamped 4..64).
  - `php_pool_ports` uses base = state `php_port_base`, else settings port `php` = 10987.
  - `php_plan_ports` falls back to `php_fallback` = 20987 if any port is busy (uses `listening()`).
  - `php_in_apache` is true when the web server is apache and `configs::php_apache_module` finds a module.
  - `php_command` returns `[php-cgi, -b, 127.0.0.1:<port>, -c, <php_ini_dir>/php.ini]`.
  - `php_heal` restarts dead members; the GUI ticker calls it every 2 s.
  - `impl Service for Php`:
    - `enabled` is true for nginx, and for apache only when there's no module.
    - `env` sets `PHP_FCGI_MAX_REQUESTS` (`php.max_requests`), `PHP_FCGI_CHILDREN=0`, `PHPRC=<php_ini_dir>` and `PHP_INI_SCAN_DIR=""`.
    - `prepare` creates `tmp/php/{sessions,uploads}`.
    - `commands` returns one command per port; `annotate` records ports.
    - Status shows "in Apache" when the module is used.
- `src/services.rs` **813** `all()`: services sorted by `order()`. MySQL 10, PostgreSQL 10, MongoDB 15, Redis 20, Memcached 20, Mailpit 30, PHP 80, Apache 90, Nginx 90.
- `src/core.rs`:
  - `PROJECT_TOOLS` (line 26) = php, mysql, postgresql, nodejs, python.
  - `active(tool)` (124) = the chosen project's version, else `versions.<tool>`, else the newest.
  - Also: `default_version` (136), `project` (143), `project_versions` (149).
  - Also: `generate` (201), `start_all` (223), `stop_all` (244), `start`/`stop`/`restart` (262–292), `reload` (301), `switch_version` (326), `set_project` (367, restarts services whose version changes, then `reload_inner`), `save_project_settings` (417), `save_project_versions` (429), `set_web_server` (438), `set_ssl` (459), `toggle_extension` (474).
  - `toggle_extension` stores enabled extensions in settings `php.extensions.<series>` and takes the version from `active("php")`.
- `src/configs.rs`:
  - `php_apache_module` (41), `php_ini_dir` (58: devstack's own versions write php.ini into the PHP folder; external/Laragon ones into `etc/php/<version>/`), `ports` (130), `one_line` (146).
  - `context` (172) builds the template context from the **active** PHP only: `php_ext_dll` (< 7.2), `php_modern_precision`, `php_ports`, `php_dir`, `php_ini_dir`, `php_extensions` and the module path/name. `sites` entries carry name/host/aliases/docroot/ssl/cert/key/proxy.
  - `outputs` (230) renders `php.ini` **only for the active PHP**. `generate` (258) marks apache changed when php changes and the module is in use.
  - `APACHE_MODULES` (line 29) already includes `proxy`, `proxy_balancer`, `proxy_fcgi`, `proxy_http`.
- `assets/templates/nginx/nginx.conf.j2` ~29–33: `upstream php { server 127.0.0.1:{{port}}; … }`.
- `assets/templates/nginx/sites.conf.j2`: macro `php_block(script)` → `include fastcgi_params; fastcgi_param SCRIPT_FILENAME …; fastcgi_pass php;`, used by the localhost server, `/__devstack/`, `/phpmyadmin/` and every site.
- `assets/templates/apache/httpd.conf.j2` 64–94:

  ```
  {% if php_apache_module %}  LoadModule …; PHPIniDir …; <FilesMatch "\.php$"> SetHandler application/x-httpd-php
  {% elif php_dir %}  <IfModule proxy_fcgi_module>
      ProxyFCGIBackendType GENERIC
      ProxyFCGISetEnvIf "reqenv('SCRIPT_FILENAME') =~ m#^/([A-Za-z]:/.*)$#" SCRIPT_FILENAME "%{unescape:$1}"
      <Proxy "balancer://php"> BalancerMember "fcgi://127.0.0.1:{{port}}" timeout=300 …
      <FilesMatch "\.php$"> <If "-f %{REQUEST_FILENAME}"> SetHandler "proxy:balancer://php/"
  ```

  The trailing slash in `balancer://php/` is required (AH01144 otherwise). The SetEnvIf is the Windows `/C:/…%20…` SCRIPT_FILENAME fix. Both are **only emitted for NTS builds** today.
- `assets/templates/apache/sites.conf.j2`: one `<VirtualHost>` per site per scheme; macro `site(s, scheme)` with `Directory … AllowOverride All … CGIPassAuth On` and an optional `ProxyPass` for `proxy`.
- `src/sites.rs`:
  - `Site` struct (path, docroot, docroot_rel, aliases, ssl, cert, key, proxy, versions).
  - `proxy_port` (47), `stack()` (62), `clean_docroot` (81), `parse_versions` (174).
  - The usr/sites.json writer (185+, keeps the rest of the file), `set_versions`, `set_docroot`, `valid_host`.
  - The docs at the top show the `usr/sites.json` shapes (`docroot`, `proxy`, `versions`).
- `src/cli.rs`: `Cmd` enum (24+). `ds project | use | set <name> <tool> <version|default> | root` (74–80, handler 255–300) is the pattern to copy for new site commands.
- `src/gui/pages.rs`:
  - `service_row` (53), `site_row` (149), `ProjectDraft` (244), `page_overview` (355), `page_sites` (483), `project_editor` (543), `page_php` (857), `page_tools` (1006).
  - Settings form PHP tab (1290–1308): memory_limit, upload_max_filesize, post_max_size, max_execution_time, date.timezone, "Build for new installs" ts/nts, **"php-cgi processes"** (`php.children`, 4..64, "Used with Nginx; each handles one request at a time"), auto update, auto switch.
- `src/gui/mod.rs`:
  - `Page::GROUPS` (270), sidebar 226 px (885).
  - `refresh()` builds `Row`s (564+); php ports are shown as `a–b`.
  - `push_log` format is `HH:MM:SS  line`. Window 1140×760, min 940×620 (1213).
- `src/gui/theme.rs`: the palette and hand-painted widgets. The mockup copies these values exactly:
  - Colours: BLACK, GRAPHITE 14,14,16, RAISED 24,24,27, HOVER, PRESSED, STEEL 38,38,43, STEEL_HI 60,60,67, BONE 237, ASH 161,161,170, SMOKE 130,130,140, SIGNAL 255,138,61, LED_ON 74,222,128, LED_WARN 250,204,21, LED_ERR 248,113,113.
  - Widgets: `button`, `toggle`, `led`, `pill`, `chip`, `list_item`, `nav_item`, `segmented`, `sides`, `page_header`, `section`, `panel`, `hairline`, `setting_row`, `cell`.
  - Rule 14 of CLAUDE.md applies: Signal orange only for the main action of a page and selection; green only for running; sentence case; Segoe Fluent icons; no nested popup menus; check with screenshots of the real window.

---

## 4. The design (decided)

### 4.1 Concept

- **Main PHP** works as today: the default version (`versions.php`), or the chosen project's. Apache module for TS builds, otherwise the main php-cgi pool.
- **New:** a site may pin its own PHP with key `"php"` in `usr/sites.json`. For every **distinct pinned version that differs from the main PHP**, devstack runs **one extra php-cgi pool**. Sites pinned to the same version share that pool. If a pin equals the main PHP, no extra pool is needed.
- **No limit** on the number of versions or sites. The user explicitly asked about 3+; the mockup was tested with 4 at once (8.6 main, 8.4, 8.3, 7.4).
- A site's own PHP **beats** the project and default versions. Switching the default or choosing a project never changes it. In the project editor, the PHP row then shows "Set above: this site always uses php-…". On save, a pinned site drops `versions.php`.
- Both mechanisms stay: "Use this project" (switches the main versions, as today) and "PHP for this site" (always side by side). We suggested dropping the project PHP dropdown; the user didn't ask for that, so keep both, as in the mockup.

### 4.2 usr/sites.json

```json
{
  "erp": { "php": "php-7.4.33-ts" },
  "pos": { "env": { "APP_ENV": "maktaba" } },
  "shop": { "versions": { "php": "php-8.3.29-ts", "mysql": "mysql-5.7.44" } }
}
```

- `php` must be an installed PHP version folder name (validate like `parse_versions`: plain folder names only). If it isn't installed: show a warning on the site and use the main PHP (log a WARNING). Decide the exact behaviour; it was not discussed.
- `env`: see 4.7.

### 4.3 Pools

- **Ports:** extra pools start right after the main pool's range: main base (`php_port_base`, 10987, fallback 20987) + `php.children` (default 10), so 10997 by default. Each version gets a block of `php.site_children` ports (new setting, default **4**). Use the lowest free block; check busy ports with `listening()` like `php_plan_ports`. **Keep a version's block stable while it runs:** store it in `tmp/state.json`, e.g. `"php_pools": {"php-7.4.33-ts": 10997}`, and free it when the pool stops. In the mockup this is `allocPools()`.
- **Each pool uses its own version's php.ini:** `configs::php_ini_dir(app, v)`, and env `PHPRC` per version. `php.ini` must therefore be **generated for every pool version**, not only the active one (`outputs()`/`context()` are active-only today). Per-version context values matter: `php_ext_dll` (< 7.2), `php_modern_precision`, extension lines from `php.extensions.<series>`.
- **Lifecycle:** a pool runs while the web server runs and at least one site uses that version. It starts with the web server and stops with it (Start all / Stop all / web server stop). It starts or stops when a pin changes, the main PHP changes (`switch_version`, `set_project`) or the web server changes (`set_web_server`). It restarts when its version's php.ini changes (extension toggle for that version) or the pool size changes.
- **Healing:** `php_heal` must cover every pool. Records per pool in state, e.g. procs key `php:<version>`. Logs per pool member, like today's `log_path(app, i, n)`.
- **Reuse** `php_command`, `php_ini_dir`, `full_env`, `spawn`, the heal loop and `listening()`; don't write parallel machinery (user rule 1, §9). Prefer a generalized pool (main pool = one instance) over a copy.
- **Memory**, measured on the first PC (idle, one `php-cgi -b`): PHP 7.4.19 ≈ **13.0 MB** working set (6.5 MB private); PHP 8.6.0 ≈ **26.6 MB** (15.0 MB private). With 4 processes per extra version that's roughly **50–110 MB per version** when idle, more under load. The user was told this.
- **Concurrency:** each pool handles `php.site_children` requests at once (4 by default, adjustable), compared with 1 for the script.

### 4.4 Nginx

- One `upstream php_<slug> { server 127.0.0.1:<port>; … }` per extra pool in `nginx.conf.j2`. Keep `upstream php` for the main pool.
- `php_block` gets the upstream name: a pinned site uses `fastcgi_pass php_<slug>;`, everything else keeps `php`.
- Per-site env: `fastcgi_param NAME "value";` in that site's PHP locations.
- Nginx's stock `fastcgi_params` passes `HTTPS` (`if_not_empty`); verify it live (the ERP's base_url depends on it).

### 4.5 Apache

- The main PHP stays the module (TS) or `balancer://php` (NTS).
- For each extra pool, a global `<Proxy "balancer://php_<slug>">` with `BalancerMember "fcgi://127.0.0.1:<port>" timeout=300` in `httpd.conf.j2`.
- In a pinned site's vhosts (http and https):

  ```
  <FilesMatch "\.php$">
      <If "-f %{REQUEST_FILENAME}">
          SetHandler "proxy:balancer://php_<slug>/"
      </If>
  </FilesMatch>
  ```

  Vhost sections are applied after the main server's, so this overrides the server-level mod_php handler for that site only. **Keep the trailing slash.**
- `ProxyFCGIBackendType GENERIC` and the `ProxyFCGISetEnvIf … SCRIPT_FILENAME` fix are currently only inside the NTS branch. They must be emitted **whenever any pool is used**, including when the main PHP is a module. Verify live that the server-level directives reach the vhosts.
- Per-site env: `SetEnv NAME "value"` inside the site's vhosts. mod_php shows it in `$_SERVER`/`getenv()`, and mod_proxy_fcgi passes it to php-cgi as a FastCGI param. Verify both live.
- Verify `$_SERVER['HTTPS'] === 'on'` reaches php-cgi through mod_proxy_fcgi on https vhosts.
- `.htaccess` keeps working (`AllowOverride All`), so the ERP needs no rewrite router.

### 4.6 PHP page, extensions, settings

- PHP page:
  - The "Version" row becomes **"Main version"**, with "Every site without its own PHP uses it." added to the description.
  - New section **"Running side by side"**: the main version (pill "Main", "Inside Apache · <sites>" or "<n> php-cgi processes, ports a–b · <sites>"), then each extra pool ("4 php-cgi processes, ports 10997–11000 · erp.test", Restart button).
- Extensions: a **segmented version switch** when more than one version is in use ("PHP 8.6.0 · main", "PHP 7.4.33"). `toggle_extension` must take the version as a parameter instead of using `active("php")`; per-series storage already exists. Toggling for a pool version restarts **only that pool** ("Only the PHP 7.4.33 pool restarts (erp.test).").
- Settings › PHP: new row after "php-cgi processes":
  - Title: **"php-cgi processes for a site's own PHP"**, description "For each extra version a site uses; each handles one request at a time", key `php.site_children`, default 4. The range wasn't discussed; something like 1–32.
  - The existing row's description changes to "For the main PHP with Nginx; each handles one request at a time".
  - Changing the value restarts the pools with new port blocks.

### 4.7 Environment values (the user said: keep them, with an explanation)

- Per-site `name = value` pairs (`"env"` in usr/sites.json), passed with every request of that site only (4.4 / 4.5).
- **Validation** (as in the mockup's `envError`; security rule 18: values reaching templates must be validated or single-line):
  - The name matches `^[A-Za-z_][A-Za-z0-9_]*$`.
  - Names devstack or the browser set are refused: `PHPRC`, `PHP_INI_SCAN_DIR`, `PHP_FCGI_CHILDREN`, `PHP_FCGI_MAX_REQUESTS`, `SCRIPT_FILENAME`, `SCRIPT_NAME`, `DOCUMENT_ROOT`, `REMOTE_ADDR`, `PATH` and anything starting with `HTTP_` (case-insensitive).
  - No duplicates.
  - Values are one line with no `"` and no `\`.
  - Error texts from the mockup:
    - "“X” can't be a name: use letters, digits and _, not starting with a digit."
    - "X is set by devstack or the browser, so a site can't change it."
    - "X is listed twice."
    - "The value of X can't hold quotes, backslashes or line breaks."
- **Explanation in the UI.** The user found "environment" confusing, so it must be explained in plain words. Section text and the "What is this?" box, verbatim from the mockup:
  - Section description: "Named values this site's code can read. Most sites don't need any." followed by the link **"What is this?"** (toggles to "Hide the explanation").
  - **What it does:** "Gives this site a few named values, like little notes, that its code can read. Only this site gets them, even when other sites run on the same PHP. Nothing in the project folder changes."
  - **Why it's here:** "Some apps change what they do based on such a note. The usual case is a Laravel project with two settings files: .env for normal work and, for example, .env.maktaba for another setup. The note APP_ENV tells Laravel which one to read, so you switch setups without editing any file. With one .env, leave this empty."
  - **How it works:** "Each time a page of this site loads, devstack hands these values to PHP along with the request. The code reads them with getenv('APP_ENV'). Saving reloads the web server; the next page load sees the change."
  - A small table: "You add here | Laravel reads": "(nothing) | .env", "APP_ENV = maktaba | .env.maktaba".
  - Footnote: ".env.example is only a template that comes with the code; Laravel never reads it."
  - Empty state: "None. Most sites don't need any."
- **Live hint under the values** (mockup `envHint`; only for projects that have `.env` files; devstack reads **file names only, never contents**; ignore `.env` and `.env.example`):
  - APP_ENV set and `.env.<value>` exists: "Laravel will read .env.maktaba instead of .env."
  - APP_ENV set, file missing (yellow): "This project has no .env.maktabaa, so Laravel will still read .env."
  - Not set, an extra `.env.X` exists: "This project also has .env.staging. To make Laravel read it instead of .env, add APP_ENV = staging." followed by a link **"Add it"** that adds the pair.
  - Laravel looks for these files in the **project root** (the folder with `artisan`), not in `public/`.
- The Sites list row shows "Environment: APP_ENV=maktaba · Laravel reads .env.maktaba", with the tooltip "Values this site's code can read. Change them in Settings."
- Laravel facts behind this (told to the user):
  - Laravel loads `.env.<APP_ENV>` instead of `.env` only if that file exists, and loads just one file.
  - A real environment variable beats the `APP_ENV` written inside `.env` (Dotenv is immutable). So with `APP_ENV=maktaba` and no `.env.maktaba`, Laravel reads `.env` but `app()->environment()` is "maktaba", not "local".
- An alternative we proposed and the user did **not** pick: a "Settings file: .env / .env.maktaba" dropdown instead of free name/value pairs. The "Add it" hint covers that case.

### 4.8 CLI (proposal; not discussed in detail with the user)

- `ds site php <name> <version|default>`
- `ds site env <name> NAME=value` and `ds site env <name> --unset NAME`
- `ds status` lists the extra pools (version, ports, sites, running).
- Or extend `ds project` (e.g. `ds project php <name> <version>`). Pick one and keep the help text in the style of the existing `ds project` doc comment.

### 4.9 UI, page by page (the mockup is the reference; exact copy)

- **Sites list row:**
  - A pill "PHP 7.4.33" (ASH) when pinned.
  - A line with a status light: "Own PHP 7.4.33 pool on ports 10997–11000". When the web server is stopped, add ", starts with the web server"; while starting, the light is yellow.
  - If the pin equals the main PHP: "PHP 8.6.0 is the main PHP right now, so it needs no pool of its own".
  - The env line (4.7). Existing elements stay ("Uses PHP 8.3.29, MySQL 5.7.44", Chosen project, buttons in the same right-to-left order).
- **Site settings editor** (`project_editor`), between "Web folder" and "Versions":
  - **"PHP for this site"**, description "Runs next to your other sites in its own php-cgi pool. Switching the default version or a project leaves it alone."
  - A combo with options "Follow the main PHP (php-8.6.0-ts)" plus every installed version.
  - The note under it:
    - "Shares the pool of 4 php-cgi processes (10997–11000, also used by x.test). It uses PHP 7.4.33's own php.ini and extensions: see the PHP page." (or "Starts a pool of …" when the pool doesn't exist yet)
    - "php-x is the main PHP right now, so no extra pool is needed. If the main PHP changes, this site keeps php-x."
  - Then the **"Environment"** section (4.7, with the "Add a value" button and rows: NAME input, "=", value input, remove ✕).
  - Then "Versions". Its PHP row shows "Set above: this site always uses php-…" when pinned.
- **Overview services table:**
  - The PHP row gets a second line "Main".
  - Under it, one row per extra pool:
    - Name "PHP 7.4.33" with a second line "Own pool".
    - Version cell: the version folder and a pill with the site names (tooltip "Sites that run on this version: erp.test").
    - Ports "10997–11000".
    - Status "Running" (green) / "Starting…" (yellow) / "Stopped".
    - Start all "Auto" (tooltip "Runs while the web server runs and a site uses this version").
    - A **Restart** button.
  - The header subtitle "Running: …" includes "PHP 7.4.33".
- **Activity log lines** (mockup wording):
  - "PHP 7.4.33: started 4 php-cgi processes for erp.test on ports 10997–11000"
  - "PHP 7.4.33: pool stopped, no site needs it now"
  - "PHP 7.4.33: will start with the web server, for erp.test"
  - "erp.test now runs on PHP 7.4.33", "erp.test follows the main PHP (8.6.0) again"
  - "erp.test keeps its own PHP" (after a main switch)
  - "pos.test: environment set (APP_ENV)", "Apache reloaded"
  - "PHP 7.4.33: pool restarted (4 processes)"
- The mockup's sidebar shows "version 1.1.0" as a suggestion; `Cargo.toml` is 1.0.1. Ask before bumping (the release tag must match Cargo.toml).

---

## 5. The real setup this is for (the user's colleague's Maktaba set)

- **Apps:**
  - **Maktaba ERP:** CodeIgniter 3 HMVC, needs PHP 7.4 plus mcrypt. On the colleague's PC it's at `D:\xampp\htdocs\erp\erp-maliyat`. Its `config.php` mentions `maktaba.dibaadm.com`.
  - **POS "di-pos":** Laravel, PHP 8.6, folder `erp_upgrade_pos`.
  - **Finance Shariah System:** Laravel, PHP 8.6.
  - The user's own repos on the first PC (`D:\laragon\www`): erp, erp-maliyat, erp-upgrade, point_of_sale, e-expense, docs/e2e folders, etc. `point_of_sale` and `erp-upgrade` have only `.env` and `.env.example`.
- **What the colleague's files showed.** The user pasted the POS `.env` and the ERP `config.php`.
  > **They contain real secrets** (a dev DB password, the POS single-sign-on secret, Laravel `APP_KEY`, the CodeIgniter encryption key). They are deliberately **not** copied here. Don't ask the user to paste them again unless needed, and never write them into files. The user was told not to forward them and that if the same SSO secret is used on stage or live, it should be changed there.

  Non-secret facts:
  - The POS has **one `.env`** with `APP_ENV=local`; no `.env.maktaba` was sent. Probably none exists (the script says "falls back to .env if missing"). **Open item: confirm with the colleague.** If none exists, no env value is needed for this setup.
  - The POS has **two databases**:
    - Its own: `DB_CONNECTION=core`, `CORE_DB_DRIVER=mariadb`. The `DB_*` lines are commented out, so host and name come from defaults in the POS's `config/database.php`, probably local.
    - The **legacy ERP DB**: `ERP_DB_*`, the shared Maktaba **dev** database `devmkter_` on `172.16.0.140` (MariaDB 10.11). `POS_ERP_WRITES=true` means the POS **writes into the shared dev ERP DB**.
  - **SSO link:**
    - ERP `config.php` has `new_pos_url = http://127.0.0.1:8002` and `new_pos_sso_secret` (= `POS_SSO_SECRET` in the POS `.env`); log in once in the ERP to get into the POS. Also `new_pos_shops = array()` (every shop).
    - The POS has `ERP_URL=http://127.0.0.1:8081` for its "Back to ERP" button.
  - POS `APP_URL=http://localhost:8000` is stale. Also `SESSION_DRIVER=database`, `CACHE_STORE=database`, `QUEUE_CONNECTION=database`, `MAIL_MAILER=log`, `POS_BOM_PARAM=0000020210`, `APP_DEBUG=true`, `# PHP_CLI_SERVER_WORKERS=4` (commented).
  - ERP `config.php`: `base_url` was patched to follow http/https (the original `"https://".$_SERVER['HTTP_HOST']` broke assets on http). Sessions are `files` in `application/cache/sessions/`, cookie `ci_session`. `error_reporting(1)`, `csrf_protection` false.
- **Moving this set to devstack (told to the user):**

  | File | Setting | Now (script) | With devstack |
  |---|---|---|---|
  | ERP `config.php` | `new_pos_url` | `http://127.0.0.1:8002` | `https://pos.test` |
  | POS `.env` | `ERP_URL` | `http://127.0.0.1:8081` | `https://erp.test` |
  | POS `.env` | `APP_URL` | `http://localhost:8000` | `https://pos.test` |
  | ERP `config.php` | `base_url` patch | needed | not needed with HTTPS (harmless to keep) |

  Site pins: erp → PHP 7.4, pos and finance-shariah → main 8.6. Still needs a home:
  - The **mcrypt polyfill** for the ERP on 7.4. Options: `auto_prepend_file` in a `.user.ini` in the ERP folder (php-cgi reads `.user.ini`), a per-version php.ini addition, or real mcrypt on PHP 7.1.
  - **Blocking `Login/DbStrutreChanges`.** Options: an Apache/Nginx rule in `usr/`, or local ERP code. Not decided.

---

## 6. Build environment

- First PC: no Rust, no MSVC/Windows SDK, standard (non-admin) Windows account. Inno Setup 6 is installed per user (`%LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe`); `scripts\build-installer.ps1` looks there too.
- What the build needs: Rust stable (MSVC target), **VS 2022 Build Tools with the C++ workload and Windows SDK** (`ring` compiles C via `cc`; `winresource` in `build.rs` needs `rc.exe` to embed the icon), and Inno Setup 6 for the installer.
- CI: `.github/workflows/build.yml` runs on `windows-latest` with `dtolnay/rust-toolchain@stable`, `cargo clippy --all-targets -- -D warnings`, Inno Setup via choco. Pushing tag `v<Cargo.toml version>` publishes the installer, a portable zip and SHA256SUMS.txt; a tag that doesn't match fails.
- Dev runs keep data in `./dev-root` (`.cargo/config.toml` sets `DEVSTACK_ROOT`).

---

## 7. Plan (ordered; time estimates given to the user: about one working day)

- [ ] **0. Before code:** ask the user which **branch** this goes to (and confirm the repo/folder). Optionally ask them to check with the colleague whether `.env.maktaba` exists.
- [ ] **1. Baseline (~1 h incl. toolchain):** `cargo build`, `cargo clippy --all-targets` (keep it warning-free; CI uses `-D warnings`), `cargo test`. All must pass before changes.
- [ ] **2. Data model:** `sites.rs`. Parse and validate `"php"` and `"env"`, add them to `Site`, add writers (copy the `set_versions` / `set_docroot` pattern). Unit tests for parsing and validation (bad names, reserved names, quotes/backslashes/newlines, unknown version).
- [ ] **3. Pools:** `services.rs` + state.
  - Generalize the pool: main plus one per extra version; port block allocation (stable, stored in state, busy-port check, fallback); spawn/stop/heal per pool; `php.site_children`.
  - php.ini generation per pool version (`configs::outputs`/`context` per version).
  - Tests: allocation, reuse after stop, conflicts.
- [ ] **4. Core wiring:** `core.rs`.
  - Pools start/stop/restart in `start_all`, `stop_all`, `start/stop` of the web server, `reload`, `switch_version`, `set_project`, `set_web_server`, `save_project_settings`.
  - `toggle_extension` takes a version.
  - Keep `op_lock` rules (CLAUDE.md rule 6) and rule 3 (databases are never killed silently; unaffected).
  - **List every caller you change** and keep their old behaviour (user rule 2).
- [ ] **5. Configs:** templates per §4.4/4.5 (upstreams/balancers per pool, per-site handler, `SetEnv`/`fastcgi_param`, ProxyFCGI fixes whenever pools exist). Rendering tests in `tests/` (there are config rendering tests already; extend them).
- [ ] **6. GUI:** `pages.rs` / `mod.rs` per the mockup (§4.9). Background work through `Jobs::spawn` (rule 8). Screenshots of the real window: `devstack.exe --page=sites|overview|php|settings` (rule 14).
- [ ] **7. CLI:** §4.8, plus `ds doctor` checks (pinned version missing; pool port busy).
- [ ] **8. Live test** (§8).
- [ ] **9. Docs:** update `CLAUDE.md` (map entries; new rule: per-site PHP and env, port layout, which templates; security notes for env values) and `README.md`.
- [ ] **10. Release build and installer:** `cargo build --release`, `scripts\build-installer.ps1` → `dist\devstack-setup-<version>.exe`. Installing into the user's running `D:\devstack` (first PC) needs that app closed first; ask before touching it.

Rough times told to the user: setup ~1 h, code 3–4 h, real testing 1–2 h, installer 15 min.

---

## 8. Live test plan (do it yourself, end to end)

Follow the repo's CLAUDE.md "Testing" section:
- Use `dev-root`, set `DEVSTACK_HOSTS` to a fake hosts file (otherwise Windows asks for admin rights), use test ports **18080/18443**, `www_dir` "" in dev-root/settings.json.
- If you use Laragon's binaries: `ds laragon on` with `laragon.data` false. Start single services (`ds start apache`), **never plain `ds start`** in that mode (it would open Laragon's databases).
- Check what holds 80/443 first (on the first PC an installed devstack at `D:\devstack` was running).

Checks:
1. Two or three test sites in `dev-root/www` (`a`, `b`, `c`) with an `index.php` printing `phpversion()`, `getenv('APP_ENV')`, `$_SERVER['APP_ENV'] ?? ''`, `$_SERVER['HTTPS'] ?? ''`. Pin `a` → 7.4, `b` → another version, leave `c` on main. Request all three over http and https at the same time: each must report its own version.
2. Apache with the main PHP as a **module (TS)**, then with an **NTS** main (balancer). Nginx too (switch the web server while running).
3. `.htaccess` rewrites (Laravel-style front controller), PATH_INFO, a path with spaces, dotfiles still blocked, phpMyAdmin/dashboard aliases still on the main PHP.
4. Env values: present only on the site that sets them; reserved/invalid names refused.
5. `set_project` and `switch_version`: pinned sites keep their version; a pin equal to main → its pool stops; different again → it starts.
6. Kill a pool member → healed within seconds. Extension toggle on a pool version restarts only that pool. Change `php.site_children` → pools restart with new port blocks.
7. Stop all → no php-cgi left. `ds doctor` clean. `cargo test` and clippy clean.
8. GUI screenshots of Sites (editor open), Overview, PHP, Settings › PHP; compare with the mockup.
9. Concurrency sanity: several parallel requests to a pinned site are served in parallel (up to the pool size).

---

## 9. The user: preferences and standing rules (from their global CLAUDE.md and this chat)

- They write informal English and asked for **easy words** when something is unfamiliar. Explain plainly, with concrete examples. "Environment" and the `.env` files confused them until explained as "a note that tells Laravel which settings file to read".
- **Never publish Artifacts or Claude Docs**; put write-ups in chat as markdown.
- **"Test" means run it yourself**, end to end, real app; report results.
- **Ask which branch** every new task goes to (rule 13); don't assume testing → master.
- **Reuse existing functions**, and **protect other callers**: grep callers before changing shared functions, keep old behaviour, and list the callers and impact in the reply.
- **No backslash code through the shell** (heredocs and `node -e` strip backslashes on their machine): write scripts to files, then run them.
- **Close test browsers automatically** after Playwright runs.
- Check commented-out code before claiming something is live.
- Never push or commit unless asked. For docs, their `claude_docs` branch workflow applies if they ask to push docs.
- Projects/DB rules (Maktaba/Maliyat repos) don't apply to devstack itself, but the dev DB `devmkter_` on 172.16.0.140 is the shared dev DB (free for testing per their rules; live/stage are read-only).

---

## 10. Open questions (not decided yet)

1. Target branch / where the code goes (ask first).
2. Does the colleague's POS have a `.env.maktaba`? (If not, no env value is needed for their setup.)
3. Where the ERP's mcrypt polyfill and the `Login/DbStrutreChanges` block live under devstack.
4. Behaviour when a pinned PHP version is missing or uninstalled (proposal: warning + fall back to main).
5. CLI command names (§4.8).
6. Range for `php.site_children` (proposal 1–32, default 4).
7. Version bump (the mockup shows 1.1.0; Cargo.toml is 1.0.1).

---

## 11. Timeline of the session (2026-12-10)

1. The user pasted the colleague's `.bat` and asked whether devstack can do the same. Claude read `services.rs`, `core.rs`, the Apache/Nginx templates and `sites.rs`. It explained why "two PHP versions" works (separate processes) and its catches, then offered option 1 (`proxy` + `php -S`, works today) and option 2 (per-site php-cgi pools, recommended).
2. The user asked for an HTML mockup of the look. Claude read `theme.rs`, `pages.rs` and `mod.rs`, embedded `assets/logo.png`, and wrote `mockups/per-site-php.html` (Overview, Sites with editor, PHP, Tools with the web server switch, Settings › PHP, Logs; placeholders for New project, Install and Databases). It was tested with Playwright in headless Edge. Fixes: a CSS class clash (`.side` was the sidebar class, renamed `.tagr`), a pill order inside a right-to-left row, and PHP 7.1's extension list (mcrypt, no sodium). The live devstack window was deliberately not screenshotted (it would have popped up the user's running app).
3. The user asked about 3+ projects and what "environment" means. Claude confirmed there's no limit (one pool per version), tested 4 versions at once in the mockup, measured php-cgi memory (§4.3), and explained environment values with the script's `APP_ENV` lines.
4. "The env path is still confusing": Claude explained `.env` files (settings files in the project) vs `APP_ENV` (the note choosing which file) and proposed a "Settings file" dropdown.
5. "Why 2 .envs?": no `.env.maktaba` found on the first PC; `.env.example` is only a template; one `.env` is enough. Claude suggested dropping the env feature.
6. The user decided to **keep env, with a small explanation** (what it does, why it's there, how it works). Claude added the "What is this?" box, the live hint with "Add it" and the Sites-row text, and tested them.
7. The user shared the colleague's POS `.env` and ERP `config.php`. Findings are in §5 (secrets withheld).
8. The user asked how long it takes and whether it can be built there. No Rust/MSVC and no admin rights, so the estimate was about one day, with options (IT install, portable MSVC, GitHub Actions).
9. The user chose to build on this PC and asked for this complete handoff.

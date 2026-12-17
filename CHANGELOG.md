# Changelog

## 1.2.0 · 2026-12-17

### Reliability

- Backup history tracks attempts and successes separately for each engine and data folder. Retention preserves unrelated, legacy and interrupted folders.
- New manifests record SQL checksums. Restore checks the selected inventory and database source again after confirmation.
- PostgreSQL restores an entire cluster in a staging folder and keeps the previous cluster. MySQL and MariaDB show affected databases before restoring.
- Coordinated configuration saves preserve invalid files, report stale edits and retain unsaved GUI changes. Service changes propagate errors and attempt rollback after a failed startup.
- Site links honor custom HTTP and HTTPS ports. Conflicting normalized hosts and aliases are reported.

### Projects and interface

- Open recent or pinned projects with a startup profile. Start individual services independently of Start all.
- Choose the starting page, system or manual theme, accent and density. Use Ctrl+K for commands.
- Grouped project recipes, clearer PHP scopes and site access controls, and previews of shared changes make configuration easier to review.

### Security and distribution

- Windows encrypts new local credential writes. Existing plaintext files can be upgraded with `ds secrets protect`. An encrypted transfer file supports moving between computers.
- Windows Credential Manager is optional. Generated credentials and private keys use restricted file permissions.
- PostgreSQL downloads check the publisher's SHA-256. Exact URL pins and optional checksum enforcement cover tool downloads and ZIP recipes.
- The installer supports portable extraction. Local builds produce a portable ZIP and SHA-256 checksums. Signing requires a separately supplied certificate.
- The project uses the MIT license. See [LICENSE](LICENSE).

### Upgrade notes

Stop services, close Devstack and back up the installation first. Keep the original account available until you have exported any encrypted credentials you need on another machine. Old SQL folders are available through explicit restore paths. See the [backup and recovery guide](README.md#backups-and-recovery).

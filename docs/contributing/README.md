# Contributing to Devstack

## Source layout

| Area | Start here |
|---|---|
| Service lifecycle | `src/core/lifecycle.rs`, `src/core/apply.rs`, `src/services/` |
| Shared version switching and rollback | `src/core/switching.rs`, `src/core/projects.rs` |
| Project profiles and startup | `src/core/launch.rs`, `src/gui/projects.rs` |
| Preferences and credentials | `src/core/preferences.rs`, `src/settings.rs`, `src/secrets.rs`, `src/winutil/` |
| Rendering and background work | `src/gui/shell.rs`, `src/gui/snapshot.rs`, `src/gui/jobs.rs`, `src/gui/pages/` |
| Backup inventory and restore checks | `src/database.rs`, `src/database/history.rs` |
| Download catalogue, HTTP and providers | `src/packages.rs` and `src/packages/` |

## Checks

The Windows workflow checks formatting with `cargo fmt --all -- --check`, runs
`cargo clippy --all-targets --locked -- -D warnings`, and runs the release test suite.
Use `cargo test --lib` for in-memory checks. The window tests use egui without a
visible window or installed servers. Integration tests create disposable data
under `target`. The service simulation compiles a helper with rustc and uses a
loopback listener.

## Historical design notes

The [first UI handoff](HANDOFF-fixes-and-ui.md) and [per-site PHP handoff](HANDOFF-per-site-php.md)
describe earlier versions. Their paths are relative to the project root.

//! Renders the window's pages to PNG files without showing a window (for reviewing the UI on a
//! locked or headless machine). Uses the devstack root from DEVSTACK_ROOT (dev-root under cargo).
//!
//! `cargo run --example shots --features shots -- <out dir> [WIDTHxHEIGHT] <page>...`
//! Pages as for `devstack.exe --page=`: overview, sites, new, php, databases, install, tools,
//! logs, settings, settings:php, ...

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: shots <out dir> [WIDTHxHEIGHT] <page>...");
        std::process::exit(2);
    }
    let out = std::path::PathBuf::from(args.remove(0));
    let mut size = (1140.0, 760.0);
    if let Some((w, h)) =
        args.first().and_then(|a| a.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
    {
        size = (w, h);
        args.remove(0);
    }
    if args.is_empty() {
        args = ["overview", "sites", "new", "php", "databases", "install", "tools", "logs", "settings"]
            .map(String::from)
            .to_vec();
    }
    match devstack::gui::render_pages(&out, &args, size) {
        Ok(files) => {
            for f in files {
                println!("{}", f.display());
            }
        }
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}

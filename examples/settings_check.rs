//! Clicks through Settings off-screen and reports whether saving left a setting changed
//! elsewhere alone. `cargo run --example settings_check --features shots -- <out dir> [x y]`
//! (x y = where the Time limit field is on Settings > PHP; default 983 443).

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = std::path::PathBuf::from(args.first().cloned().unwrap_or_else(|| ".".into()));
    let x = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(983.0);
    let y = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(443.0);
    match devstack::gui::check_settings_save(&out, (x, y)) {
        Ok(report) => println!("{report}"),
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}

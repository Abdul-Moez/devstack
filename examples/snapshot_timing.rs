//! How long the window's background snapshot takes, by part.
//! `cargo run --release --example snapshot_timing --features shots`

fn main() {
    match devstack::gui::time_snapshot() {
        Ok(parts) => {
            for (name, d) in parts {
                println!("{:>8.1} ms  {name}", d.as_secs_f64() * 1000.0);
            }
        }
        Err(e) => {
            eprintln!("Error: {e:#}");
            std::process::exit(1);
        }
    }
}

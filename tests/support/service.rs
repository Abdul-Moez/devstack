//! A local-only stand-in for the Nginx control program and MySQL client.
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::time::{Duration, Instant};

fn address() -> (&'static str, u16) {
    ("127.0.0.1", fs::read_to_string("port").unwrap().parse().unwrap())
}

fn main() {
    let exe = std::env::current_exe().unwrap();
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if exe.file_stem().unwrap() == "mysql" {
        assert_eq!(std::io::read_to_string(std::io::stdin()).unwrap().trim(), "SHOW DATABASES");
        println!("mysql\nsys");
    } else if args.iter().any(|a| a == "-t") {
        if Path::new("reject").exists() {
            eprintln!("simulated config rejection");
            std::process::exit(1);
        }
    } else if args.iter().any(|a| a == "quit") {
        TcpStream::connect(address()).unwrap().write_all(b"quit").unwrap();
    } else if !args.iter().any(|a| a == "reload") {
        if Path::new("exit-early").exists() {
            eprintln!("simulated startup failure");
            std::process::exit(1);
        }
        // Readiness probes connect and close without sending a command.
        // Use the existing loopback socket for shutdown so the stub never writes files.
        let listener = TcpListener::bind(address()).unwrap();
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
                    let mut command = [0; 4];
                    if stream.read_exact(&mut command).is_ok() && &command == b"quit" {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(e) => panic!("Test listener failed: {e}"),
            }
        }
    }
}

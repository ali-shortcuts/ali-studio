//! Companion endpoint binary (wave 6, lane E): serves the
//! authenticated companion channel standalone until the unified
//! binary's `serve` command embeds `companion_server` directly.
//!
//! Usage:
//!   companion-endpoint serve [--port=17321] [--data-dir=DIR]
//!   companion-endpoint pair rotate|revoke|status [--data-dir=DIR]
//!
//! The pairing code is printed ONCE when first created or rotated;
//! only its hash is stored. Enter it once in the extension popup.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use unified_website::companion_auth::CompanionAuth;
use unified_website::companion_server::{serve, CompanionState};
use unified_website::one_browser::COMPANION_PORT;

fn data_dir(args: &[String]) -> PathBuf {
    for arg in args {
        if let Some(v) = arg.strip_prefix("--data-dir=") {
            return PathBuf::from(v);
        }
    }
    std::env::var_os("UNIFIED_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".unified"))
}

fn print_code(code: &str) {
    println!("┌──────────────────────────────────────────────┐");
    println!("│ Companion pairing code │");
    println!("│   {code}   │");
    println!("└──────────────────────────────────────────────┘");
    println!("Enter this code once in the extension popup; it is shown only once.");
    println!("If lost: companion-endpoint pair rotate  (the old code is invalidated)");
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = data_dir(&args);
    match args.first().map(|s| s.as_str()) {
        Some("serve") => {
            let port = args
                .iter()
                .find_map(|a| a.strip_prefix("--port="))
                .and_then(|v| v.parse().ok())
                .unwrap_or(COMPANION_PORT);
            let (auth, new_code) = match CompanionAuth::load_or_create(&dir) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            };
            if let Some(code) = &new_code {
                print_code(code);
            } else if auth.is_revoked() {
                println!("Pairing is revoked; run `pair rotate` for a new code.");
            } else {
                println!("Already paired (code is not shown again; `pair rotate` issues a new one).");
            }
            let state = Arc::new(Mutex::new(CompanionState::new(auth)));
            if let Err(e) = serve(state, port, |bound| {
                println!("companion endpoint: http://127.0.0.1:{bound}/api/companion/ (authenticated)");
            }) {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        Some("pair") => match args.get(1).map(|s| s.as_str()) {
            Some("rotate") => {
                let (mut auth, _) = match CompanionAuth::load_or_create(&dir) {
                    Ok(v) => v,
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                };
                match auth.rotate() {
                    Ok(code) => print_code(&code),
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                }
            }
            Some("revoke") => match CompanionAuth::load(&dir) {
                Ok(Some(mut auth)) => match auth.revoke() {
                    Ok(()) => {
                        println!("Pairing revoked; no code is accepted until the next rotate.")
                    }
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                },
                Ok(None) => println!("Nothing to revoke (not paired yet)."),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            },
            Some("status") => match CompanionAuth::load(&dir) {
                Ok(Some(auth)) => {
                    println!("paired: {}", auth.is_paired());
                    println!("revoked: {}", auth.is_revoked());
                    println!(
                        "bound_extension: {}",
                        auth.bound_extension_id().unwrap_or("(none yet)")
                    );
                }
                Ok(None) => println!("paired: false (no pairing yet)"),
                Err(e) => {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
            },
            _ => {
                eprintln!("usage: companion-endpoint pair rotate|revoke|status [--data-dir=DIR]");
                std::process::exit(2);
            }
        },
        _ => {
            println!("usage:");
            println!("  companion-endpoint serve [--port={COMPANION_PORT}] [--data-dir=DIR]");
            println!("  companion-endpoint pair rotate|revoke|status [--data-dir=DIR]");
        }
    }
}

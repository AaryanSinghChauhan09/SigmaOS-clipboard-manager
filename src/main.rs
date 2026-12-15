#![forbid(unsafe_code)]
//! SigmaOS-clipboard-manager — system clipboard CLI.
//!
//! Commands:
//!   clipboard get                  Print clipboard text
//!   clipboard set TEXT             Copy TEXT to clipboard
//!   clipboard history [N]          Show last N history entries (default 10)
//!   clipboard clear                Clear clipboard history
//!   clipboard backend              Show detected backend
//!
//! `set` also records into history. Backend auto-detects Wayland
//! (wl-paste/wl-copy) or X11 (xclip/xsel); override binaries with
//! SIGMAOS_WL_PASTE/SIGMAOS_WL_COPY/SIGMAOS_XCLIP/SIGMAOS_XSEL.

use std::process::ExitCode;

use clipboard_manager::{Backend, BackendKind, History};

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sigmaos-clipboard-manager: {msg}");
    ExitCode::FAILURE
}

const USAGE: &str = "usage: sigmaos-clipboard-manager <command>\n\
         \n\
         commands:\n\
         \x20 get                  print clipboard contents\n\
         \x20 set TEXT             copy TEXT to clipboard (+ history)\n\
         \x20 history [N]          show last N entries (default 10)\n\
         \x20 clear                clear history\n\
         \x20 backend              show detected backend";

fn usage() -> ! {
    eprintln!("{USAGE}");
    std::process::exit(2);
}

fn help() -> ! {
    println!("{USAGE}");
    std::process::exit(0);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        help();
    }

    match args[0].as_str() {
        "backend" => match Backend::detect() {
            Ok(b) => {
                println!(
                    "{} (paste: {}, copy: {})",
                    match b.kind {
                        BackendKind::Wayland => "wayland",
                        BackendKind::X11 => "x11",
                    },
                    b.paste.display(),
                    b.copy.display()
                );
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "get" => match Backend::detect().and_then(|b| b.read()) {
            Ok(text) => {
                print!("{text}");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        "set" => {
            let text = args[1..].join(" ");
            if text.is_empty() {
                return fail("no text given");
            }
            let backend = match Backend::detect() {
                Ok(b) => b,
                Err(e) => return fail(e),
            };
            if let Err(e) = backend.write(&text) {
                return fail(e);
            }
            match History::new(100).and_then(|mut h| h.push(&text)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => fail(format_args!("copied, but history failed: {e}")),
            }
        }
        "history" => {
            let n = args
                .get(1)
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(10);
            match History::new(100) {
                Ok(h) => {
                    let items: Vec<&str> = h.entries().collect();
                    let start = items.len().saturating_sub(n);
                    for (i, item) in items[start..].iter().enumerate() {
                        println!("[{}] {}", start + i + 1, item.escape_default());
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        "clear" => match History::new(100).and_then(|mut h| h.clear()) {
            Ok(()) => {
                println!("history cleared");
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        _ => usage(),
    }
}

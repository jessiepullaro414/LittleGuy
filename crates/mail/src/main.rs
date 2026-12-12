//! `little-guy-mail.exe`: a read-only MCP server over stdio for the mail and
//! calendar in classic Outlook on this computer. Little Guy starts it when
//! "Read my Outlook mail and calendar" is on in Settings; any MCP client can
//! run it the same way.
//!
//! `little-guy-mail.exe --check` counts the mail folders, the last day's
//! inbox and today's calendar, to see that it can reach Outlook.

#[cfg(windows)]
fn main() {
    use littleguy_mail::{outlook::Outlook, server::Server, Mailbox, Query};
    use std::io::{BufRead, Write};
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};

    // Outlook's object model wants a single-threaded apartment.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };

    if std::env::args().any(|a| a == "--check") {
        let mut o = Outlook::new();
        match o.folders() {
            Ok(f) => println!("{} mail folders", f.len()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        let q = Query {
            folder: None,
            unread_only: false,
            days: 1,
            from: None,
            search: None,
            max: 5,
        };
        match o.list(&q) {
            Ok((name, mail)) => println!("{name}: {} in the last day", mail.len()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        let today = o.now().floor();
        match o.events(today, today + 1.0, 100) {
            Ok(e) => println!("Calendar: {} today", e.len()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }

    let mut server = Server::new(Outlook::new());
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        if let Some(answer) = server.handle(&line) {
            if writeln!(out, "{answer}").and_then(|_| out.flush()).is_err() {
                break;
            }
        }
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("little-guy-mail reads classic Outlook, which only runs on Windows.");
    std::process::exit(1);
}

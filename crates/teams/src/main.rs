//! `little-guy-teams.exe`: EXPERIMENTAL, use at your own risk. A read-only
//! MCP server over stdio for your Teams chats, through Microsoft Graph.
//! Little Guy starts it when "Read my Teams chats" is on in Settings, with
//! the app id and directory in `LG_TEAMS_CLIENT_ID` and `LG_TEAMS_TENANT`.
//!
//! `--sign-out` forgets the sign-in.

use littleguy_mcp::{CredentialManager, SecretVault};
use littleguy_teams::{auth, graph::Graph, server::Server};
use std::io::{BufRead, Write};
use std::sync::Arc;

/// Open the sign-in page in the browser. Only Microsoft's sign-in address
/// is ever passed here.
fn open(url: &str) {
    if !url.starts_with("https://login.microsoftonline.com/") {
        return;
    }
    #[cfg(windows)]
    unsafe {
        use windows::core::HSTRING;
        use windows::Win32::UI::Shell::ShellExecuteW;
        use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

fn main() {
    let vault: Arc<dyn SecretVault> = Arc::new(CredentialManager);
    if std::env::args().any(|a| a == "--sign-out") {
        auth::forget(vault.as_ref());
        println!("Signed out of Teams.");
        return;
    }
    let graph = match Graph::new(auth::Config::from_env(), vault, Arc::new(open)) {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let mut server = Server::new(graph, jiff::tz::TimeZone::system());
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

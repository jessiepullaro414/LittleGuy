//! Little Guy: a lightweight desktop companion for Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod attach;
mod backup;
mod calendar;
mod clip;
mod digest;
mod effects;
mod focus;
mod fun;
mod geometry;
mod hotkey;
mod local_tools;
mod mail;
mod mcp_glue;
mod monitor;
mod notes;
mod reach;
mod reach_tools;
mod remind;
mod render;
mod setup;
mod startup;
mod surface;
mod tray;
mod ui;
mod update;
mod watch;
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--read-file") {
        // A child reading one dropped file (see `attach::read_document`).
        std::process::exit(attach::read_file_child(args.get(i + 1)));
    }
    if let Some(i) = args.iter().position(|a| a == "--restore") {
        std::process::exit(restore(args.get(i + 1)));
    }
    if args.iter().any(|a| a == "--forget-credentials") {
        // Run by the uninstaller when the user chooses to delete their data.
        std::process::exit(match littleguy_core::credentials::delete_all() {
            Ok(_) => 0,
            Err(_) => 1,
        });
    }
    if let Some(i) = args.iter().position(|a| a == "--snapshot") {
        std::process::exit(snapshot(&args[i + 1..]));
    }
    if let Err(e) = app::run() {
        eprintln!("Little Guy failed to start: {e}");
        std::process::exit(1);
    }
}

/// `--snapshot <out.png> [--scale <n>]`: render the chat bubble and the
/// settings window offscreen to PNGs and exit (see `ui::snapshot`).
fn snapshot(rest: &[String]) -> i32 {
    let Some(out) = rest.first().filter(|a| !a.starts_with("--")) else {
        eprintln!("usage: little-guy --snapshot <out.png> [--scale <px per DIP>]");
        return 2;
    };
    let scale = rest
        .iter()
        .position(|a| a == "--scale")
        .and_then(|i| rest.get(i + 1))
        .and_then(|v| v.parse::<f32>().ok())
        .filter(|s| (0.5..=4.0).contains(s))
        .unwrap_or(1.5);
    match ui::snapshot::run(out, scale) {
        Ok(files) => {
            for f in files {
                println!("{f}");
            }
            0
        }
        Err(e) => {
            eprintln!("snapshot failed: {e}");
            1
        }
    }
}

/// `--restore <backup.db>`: replace the database with a backup (app closed).
fn restore(file: Option<&String>) -> i32 {
    let Some(file) = file else {
        eprintln!("usage: little-guy --restore <backup.db>");
        return 2;
    };
    if app::is_running() {
        eprintln!("Quit Little Guy first (right-click it, Exit), then restore.");
        return 1;
    }
    let Some(paths) = littleguy_core::AppPaths::from_env() else {
        eprintln!("LOCALAPPDATA is not set");
        return 1;
    };
    let t = backup::local_now();
    let stamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        t.year(),
        t.month(),
        t.day(),
        t.hour(),
        t.minute(),
        t.second()
    );
    match backup::restore(&paths, std::path::Path::new(file), &stamp) {
        Ok(msg) => {
            println!("{msg}");
            0
        }
        Err(e) => {
            eprintln!("Not restored: {e}");
            1
        }
    }
}

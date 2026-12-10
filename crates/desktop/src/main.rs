//! Little Guy: a lightweight desktop companion for Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod geometry;
mod local_tools;
mod monitor;
mod render;
mod surface;
mod tray;
mod ui;
mod win;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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

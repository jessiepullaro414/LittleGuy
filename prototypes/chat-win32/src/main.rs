//! Little Guy chat panel prototype: custom-drawn Win32 (Direct2D + DirectWrite)
//! speech bubble with a DWM-rounded popup, a layered tail window and a native
//! EDIT input. See `prototypes/README.md`.
//!
//! Flags:
//!   --bench <out.json>     the shared benchmark script, then exit
//!   --snapshot <out.png>   offscreen render to <out>-top/-bottom/-partial.png, no window
//!   --capture <out.png>    (debug) screen-grab the real window after streaming, then exit
//!   --theme light|dark     override AppsUseLightTheme
//!   --render sw|hw         Direct2D software rasteriser (default: less RAM, no GPU wake-ups) or hardware
//!   --scale <f>            snapshot pixels per DIP (default 1.5)

#![windows_subsystem = "windows"]

mod app;
// Shared with the other prototype: not ours to lint or reformat.
#[allow(clippy::write_with_newline)]
#[rustfmt::skip]
#[path = "../../common/bench.rs"]
mod bench;
mod gfx;
mod md;
mod snapshot;
mod tail;

fn main() {
    let b = bench::Bench::start();
    let mut opts = app::Opts {
        bench: None,
        snapshot: None,
        capture: None,
        dark: None,
        software: true,
        scale: 1.5,
    };
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--bench" => opts.bench = args.next(),
            "--snapshot" => opts.snapshot = args.next(),
            "--capture" => opts.capture = args.next(),
            "--theme" => opts.dark = args.next().map(|t| t == "dark"),
            "--render" => opts.software = args.next().as_deref() != Some("hw"),
            "--scale" => opts.scale = args.next().and_then(|s| s.parse().ok()).unwrap_or(1.5),
            _ => {}
        }
    }
    std::process::exit(app::run(b, opts));
}

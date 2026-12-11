//! `/watch`: tell me when it's done. Watches a running program (by name or
//! process id) until it exits, a log file until a line appears or it stops
//! growing, or a GitHub run until it finishes (`reach.rs`, as are the
//! downloads of `/get`, which are watches too), then the app says so in the chat, pops a tray notification and
//! the character reacts (notify when it went well, the error reaction when
//! it didn't).
//!
//! Nothing is started or run: a watch only looks at programs that are
//! already running and files that already exist (or appear). Each watch is
//! one thread that sleeps in `WaitForMultipleObjects` (programs) or wakes
//! every 2 s to read what was appended (files), and posts `msg` to the app
//! window when it ends. At most [`MAX_WATCHES`] at once.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, HANDLE, HWND, LPARAM, WAIT_TIMEOUT, WPARAM,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetExitCodeProcess, GetProcessTimes, OpenProcess, WaitForMultipleObjects,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

/// Most watches at once.
pub const MAX_WATCHES: usize = 8;
/// A program watch handles at most this many processes of the same name.
const MAX_PROCESSES: usize = 64;
/// A log without an `until` line is done once it has stopped growing this long.
const QUIET_FOR: Duration = Duration::from_secs(60);
/// File watches give up after a day.
const FILE_LIMIT: Duration = Duration::from_secs(24 * 3600);
const POLL: Duration = Duration::from_secs(2);
/// Lines of the log shown when a file watch ends.
const TAIL_LINES: usize = 6;

/// What `/watch ...` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    List,
    Stop(Option<u32>),
    Pid(u32),
    Program(String),
    File {
        path: PathBuf,
        until: Option<String>,
    },
    /// A GitHub Actions run.
    Run(crate::reach::RunWatch),
    /// `/get`.
    Get(crate::reach::Download),
}

/// Parse the text after `/watch`. `exists` says whether a path is a file
/// (injected for tests).
pub fn parse(rest: &str, exists: &dyn Fn(&Path) -> bool) -> Result<Request, String> {
    let rest = rest.trim();
    if rest.is_empty() || rest.eq_ignore_ascii_case("list") {
        return Ok(Request::List);
    }
    let mut words = rest.split_whitespace();
    let first = words.next().unwrap_or_default().to_ascii_lowercase();
    if first == "stop" {
        return match words.next() {
            None => Err("Stop which watch? Try `/watch stop 2` or `/watch stop all`.".into()),
            Some(w) if w.eq_ignore_ascii_case("all") => Ok(Request::Stop(None)),
            Some(w) => w
                .trim_start_matches('#')
                .parse::<u32>()
                .map(|n| Request::Stop(Some(n)))
                .map_err(|_| "Stop which watch? Try `/watch stop 2`.".into()),
        };
    }
    if first == "pid" {
        return match words.next().and_then(|w| w.parse::<u32>().ok()) {
            Some(p) if p > 0 => Ok(Request::Pid(p)),
            _ => Err("Which process id? Try `/watch pid 1234`.".into()),
        };
    }
    if let Some(gh) = crate::reach::about_github(rest) {
        return crate::reach::parse_run(gh).map(Request::Run);
    }
    // "<path> until <text>": split at the last " until " (paths may contain spaces).
    let lower = rest.to_ascii_lowercase();
    let (target, until) = match lower.rfind(" until ") {
        Some(i) => (rest[..i].trim(), Some(rest[i + 7..].trim().to_string())),
        None => (rest, None),
    };
    let target = target.trim_matches('"');
    let until = until.filter(|u| !u.is_empty());
    let looks_like_path = target.contains(['\\', '/', ':']) || exists(Path::new(target));
    if looks_like_path {
        let path = PathBuf::from(target);
        if !path.is_absolute() {
            return Err("Give the log file's full path, like `C:\\builds\\out.log`.".into());
        }
        return Ok(Request::File { path, until });
    }
    if until.is_some() {
        return Err(
            "`until` is for log files. For a program, `/watch <name>` waits until it exits.".into(),
        );
    }
    let ok = !target.is_empty()
        && target.len() <= 64
        && target
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-' | '_' | ' '));
    if !ok {
        return Err(
            "That doesn't look like a program name. Try `/watch cargo` or `/watch pid 1234`."
                .into(),
        );
    }
    Ok(Request::Program(target.to_string()))
}

/// How a watch ended.
#[derive(Debug, Clone)]
pub struct Done {
    pub n: u32,
    /// It went well: exit code 0, the `until` line appeared, or the log
    /// went quiet without an error line at the end.
    pub ok: bool,
    /// One plain sentence ("`cargo` exited with code 101 after 3 min.").
    pub summary: String,
    /// The last lines of the log (file watches).
    pub tail: Vec<String>,
}

struct Watch {
    n: u32,
    label: String,
    since: Instant,
    cancel: Arc<AtomicBool>,
}

pub struct Watcher {
    list: Vec<Watch>,
    next: u32,
    done: Arc<Mutex<Vec<Done>>>,
    hwnd: isize,
    msg: u32,
}

impl Watcher {
    /// Watches post `msg` to `hwnd` when they end.
    pub fn new(hwnd: HWND, msg: u32) -> Self {
        Watcher {
            list: Vec::new(),
            next: 1,
            done: Arc::new(Mutex::new(Vec::new())),
            hwnd: hwnd.0 as isize,
            msg,
        }
    }

    /// Run a `/watch` request; the reply text (Markdown) or an error.
    pub fn handle(&mut self, req: Request) -> Result<String, String> {
        match req {
            Request::List => Ok(self.listing()),
            Request::Stop(which) => self.stop(which),
            Request::Pid(pid) => {
                let procs = open_pid(pid)?;
                self.start_program(format!("process {pid}"), procs)
            }
            Request::Program(name) => {
                let procs = open_by_name(&name)?;
                let label = format!("`{}`", exe_name(&name));
                self.start_program(label, procs)
            }
            Request::File { path, until } => self.start_file(path, until),
            Request::Run(w) => {
                let repo = w
                    .repo
                    .clone()
                    .ok_or("Which repository? Try `/watch gh owner/repo`.")?;
                if !littleguy_reach::github::installed() {
                    return Err(littleguy_reach::github::MISSING.into());
                }
                let label = crate::mcp_glue::code(repo.as_str());
                let reply = format!(
                    "I'll tell you when the run on {label} finishes{}.",
                    match (&w.get, &w.to) {
                        (None, _) => String::new(),
                        (Some(_), None) => ", and get its files if it passes".into(),
                        (Some(_), Some(d)) => format!(
                            ", and get its files in {} if it passes",
                            crate::mcp_glue::code(&d.display().to_string())
                        ),
                    }
                );
                let n = self.start_task(format!("{label} on GitHub"), move |stop| {
                    crate::reach::run_watch(&repo, &w, stop)
                })?;
                Ok(format!("Watch {n}: {reply}"))
            }
            Request::Get(d) => {
                let end = d.url.find(['?', '#']).unwrap_or(d.url.len());
                let label = crate::mcp_glue::code(&d.url[..end]);
                let n = self.start_task(format!("getting {label}"), move |stop| {
                    crate::reach::run_download(&d, stop)
                })?;
                Ok(format!("Getting {label}. (`/watch stop {n}` stops it.)"))
            }
        }
    }

    /// Finished watches, removed from the list.
    pub fn take_done(&mut self) -> Vec<Done> {
        let done = std::mem::take(&mut *self.done.lock().unwrap_or_else(|e| e.into_inner()));
        self.list.retain(|w| !done.iter().any(|d| d.n == w.n));
        done
    }

    fn check_room(&self) -> Result<u32, String> {
        if self.list.len() >= MAX_WATCHES {
            return Err(format!(
                "I'm already watching {MAX_WATCHES} things. `/watch stop <n>` one first."
            ));
        }
        Ok(self.next)
    }

    fn listing(&self) -> String {
        if self.list.is_empty() {
            return "Nothing is being watched. `/watch cargo` tells you when a running `cargo` exits; `/watch C:\\path\\build.log until Finished` when that line shows up.".into();
        }
        let mut s = String::from("**Watching**\n");
        for w in &self.list {
            s.push_str(&format!(
                "\n- {}: {} (for {})",
                w.n,
                w.label,
                littleguy_work::fmt::duration(w.since.elapsed().as_millis() as i64)
            ));
        }
        s
    }

    fn stop(&mut self, which: Option<u32>) -> Result<String, String> {
        let before = self.list.len();
        self.list.retain(|w| {
            let hit = which.is_none_or(|n| n == w.n);
            if hit {
                w.cancel.store(true, Ordering::Relaxed);
            }
            !hit
        });
        match (which, before - self.list.len()) {
            (_, 0) => Err("There's no such watch. `/watch` lists them.".into()),
            (Some(n), _) => Ok(format!("Stopped watch {n}.")),
            (None, k) => Ok(format!(
                "Stopped {k} watch{}.",
                if k == 1 { "" } else { "es" }
            )),
        }
    }

    fn register(&mut self, label: String) -> (u32, Arc<AtomicBool>) {
        let n = self.next;
        self.next += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.list.push(Watch {
            n,
            label,
            since: Instant::now(),
            cancel: cancel.clone(),
        });
        (n, cancel)
    }

    fn poster(&self) -> (Arc<Mutex<Vec<Done>>>, isize, u32) {
        (self.done.clone(), self.hwnd, self.msg)
    }

    /// `work` on a thread of its own; its number.
    fn start_task(
        &mut self,
        label: String,
        work: impl FnOnce(littleguy_reach::Stop) -> crate::reach::Ending + Send + 'static,
    ) -> Result<u32, String> {
        self.check_room()?;
        let (n, cancel) = self.register(label);
        let (done, hwnd, msg) = self.poster();
        std::thread::spawn(move || {
            let ending = work(&|| cancel.load(Ordering::Relaxed));
            if let Some((ok, summary, tail)) = ending {
                post(
                    &done,
                    hwnd,
                    msg,
                    Done {
                        n,
                        ok,
                        summary,
                        tail,
                    },
                );
            }
        });
        Ok(n)
    }

    fn start_program(&mut self, label: String, procs: Procs) -> Result<String, String> {
        self.check_room()?;
        let count = procs.handles.len();
        let (n, cancel) = self.register(label.clone());
        let (done, hwnd, msg) = self.poster();
        std::thread::spawn(move || {
            let result = wait_programs(&procs, &cancel);
            if let Some((ok, summary)) =
                result.map(|code| describe_exit(&label, code, procs.started))
            {
                post(
                    &done,
                    hwnd,
                    msg,
                    Done {
                        n,
                        ok,
                        summary,
                        tail: Vec::new(),
                    },
                );
            }
        });
        let what = if count == 1 {
            String::new()
        } else {
            format!(" ({count} of them running)")
        };
        Ok(format!(
            "Watch {n}: I'll tell you when {}{what} exits.",
            self.list.last().map_or(String::new(), |w| w.label.clone())
        ))
    }

    fn start_file(&mut self, path: PathBuf, until: Option<String>) -> Result<String, String> {
        self.check_room()?;
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |f| f.to_string_lossy().into_owned(),
        );
        let label = format!("`{}`", name.replace('`', "'"));
        let (n, cancel) = self.register(label.clone());
        let (done, hwnd, msg) = self.poster();
        let reply = match &until {
            Some(u) => format!(
                "Watch {n}: I'll tell you when a line with \"{}\" shows up in {label}.",
                littleguy_work::fmt::md(u)
            ),
            None => format!("Watch {n}: I'll tell you when {label} stops growing for a minute."),
        };
        std::thread::spawn(move || {
            if let Some((ok, summary, tail)) = follow_file(&path, until.as_deref(), &label, &cancel)
            {
                post(
                    &done,
                    hwnd,
                    msg,
                    Done {
                        n,
                        ok,
                        summary,
                        tail,
                    },
                );
            }
        });
        Ok(reply)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        for w in &self.list {
            w.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn post(done: &Mutex<Vec<Done>>, hwnd: isize, msg: u32, d: Done) {
    done.lock().unwrap_or_else(|e| e.into_inner()).push(d);
    unsafe {
        let _ = PostMessageW(Some(HWND(hwnd as *mut _)), msg, WPARAM(0), LPARAM(0));
    }
}

/// "cargo" -> "cargo.exe".
fn exe_name(name: &str) -> String {
    let n = name.trim();
    if n.to_ascii_lowercase().ends_with(".exe") {
        n.to_string()
    } else {
        format!("{n}.exe")
    }
}

/// Open process handles, closed on drop.
struct Procs {
    handles: Vec<HANDLE>,
    /// The earliest start time among them.
    started: Option<std::time::SystemTime>,
}

// The handles are only waited on and queried, from one thread at a time.
unsafe impl Send for Procs {}

impl Drop for Procs {
    fn drop(&mut self) {
        for h in &self.handles {
            unsafe {
                let _ = CloseHandle(*h);
            }
        }
    }
}

fn open(pid: u32) -> Option<HANDLE> {
    unsafe {
        OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            false,
            pid,
        )
        .ok()
    }
}

fn start_time(h: HANDLE) -> Option<std::time::SystemTime> {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    unsafe { GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u).ok()? };
    // 100 ns ticks since 1601-01-01.
    let ticks = ((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64;
    let unix = ticks.checked_sub(116_444_736_000_000_000)? / 10;
    Some(std::time::UNIX_EPOCH + Duration::from_micros(unix))
}

fn procs(handles: Vec<HANDLE>) -> Procs {
    let started = handles.iter().filter_map(|h| start_time(*h)).min();
    Procs { handles, started }
}

fn open_pid(pid: u32) -> Result<Procs, String> {
    if pid == unsafe { GetCurrentProcessId() } {
        return Err("That's me. I'll keep running.".into());
    }
    let h = open(pid).ok_or_else(|| format!("I can't see a running process {pid}."))?;
    Ok(procs(vec![h]))
}

fn open_by_name(name: &str) -> Result<Procs, String> {
    let want = exe_name(name).to_lowercase();
    let me = unsafe { GetCurrentProcessId() };
    let mut handles = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
            .map_err(|e| format!("I couldn't list the running programs ({e})."))?;
        let mut e = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e
                .szExeFile
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(e.szExeFile.len());
            let exe = String::from_utf16_lossy(&e.szExeFile[..len]).to_lowercase();
            if exe == want && e.th32ProcessID != me && handles.len() < MAX_PROCESSES {
                if let Some(h) = open(e.th32ProcessID) {
                    handles.push(h);
                }
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    if handles.is_empty() {
        return Err(format!(
            "No `{}` is running right now. Start it first, then `/watch` it.",
            exe_name(name)
        ));
    }
    Ok(procs(handles))
}

/// Wait for every process to exit; the first non-zero exit code (or 0).
/// `None` if the watch was stopped.
fn wait_programs(p: &Procs, cancel: &AtomicBool) -> Option<u32> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let r = unsafe { WaitForMultipleObjects(&p.handles, true, POLL.as_millis() as u32) };
        if r != WAIT_TIMEOUT {
            break;
        }
    }
    let mut first_bad = 0;
    for h in &p.handles {
        let mut code = 0u32;
        if unsafe { GetExitCodeProcess(*h, &mut code) }.is_ok() && code != 0 && first_bad == 0 {
            first_bad = code;
        }
    }
    Some(first_bad)
}

fn describe_exit(label: &str, code: u32, started: Option<std::time::SystemTime>) -> (bool, String) {
    let took = started
        .and_then(|s| s.elapsed().ok())
        .map(|d| {
            format!(
                " after {}",
                littleguy_work::fmt::duration(d.as_millis() as i64)
            )
        })
        .unwrap_or_default();
    if code == 0 {
        (true, format!("{label} finished{took} (exit code 0)."))
    } else {
        // Exit codes like 0xC0000005 read better in hex.
        let shown = if code > 0xFFFF {
            format!("{code:#010X}")
        } else {
            code.to_string()
        };
        (false, format!("{label} exited with code {shown}{took}."))
    }
}

/// Follow `path` until `until` appears in a new line, or (without `until`)
/// until it has grown and then stayed the same for [`QUIET_FOR`]. `None` if
/// the watch was stopped.
fn follow_file(
    path: &Path,
    until: Option<&str>,
    label: &str,
    cancel: &AtomicBool,
) -> Option<(bool, String, Vec<String>)> {
    let started = Instant::now();
    let needle = until.map(str::to_lowercase);
    // Only what is written from now on counts.
    let mut offset = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut tail = Tail::default();
    let mut grew = false;
    let mut last_change = Instant::now();
    loop {
        std::thread::sleep(POLL);
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        if started.elapsed() > FILE_LIMIT {
            return Some((
                false,
                format!("I stopped watching {label} after a day."),
                tail.lines(),
            ));
        }
        let Ok(len) = std::fs::metadata(path).map(|m| m.len()) else {
            continue; // not there (yet)
        };
        if len < offset {
            offset = 0; // truncated or replaced: read it from the top
        }
        if len > offset {
            if let Ok(new) = read_from(path, offset, len) {
                offset = len;
                grew = true;
                last_change = Instant::now();
                for line in tail.push(&new) {
                    if let Some(n) = &needle {
                        if line.to_lowercase().contains(n.as_str()) {
                            let summary = format!(
                                "\"{}\" showed up in {label}.",
                                littleguy_work::fmt::md(until.unwrap_or_default())
                            );
                            return Some((true, summary, tail.lines()));
                        }
                    }
                }
            }
        } else if needle.is_none() && grew && last_change.elapsed() >= QUIET_FOR {
            let lines = tail.lines();
            let failed = lines.iter().any(|l| looks_failed(l));
            let summary = if failed {
                format!("{label} stopped growing, and the end looks like a failure.")
            } else {
                format!("{label} stopped growing; it looks done.")
            };
            return Some((!failed, summary, lines));
        }
    }
}

fn looks_failed(line: &str) -> bool {
    let l = line.to_ascii_lowercase();
    l.contains("error") || l.contains("failed") || l.contains("fatal") || l.contains("panicked")
}

/// Read `offset..len`, at most the last 256 KiB of it.
fn read_from(path: &Path, offset: u64, len: u64) -> std::io::Result<String> {
    const MAX: u64 = 256 * 1024;
    let from = offset.max(len.saturating_sub(MAX));
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(from))?;
    let mut buf = Vec::with_capacity((len - from) as usize);
    f.take(len - from).read_to_end(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// The last few complete lines, and the unfinished one.
#[derive(Default)]
struct Tail {
    lines: std::collections::VecDeque<String>,
    partial: String,
}

impl Tail {
    /// Add text; the complete new lines.
    fn push(&mut self, text: &str) -> Vec<String> {
        self.partial.push_str(text);
        let mut out = Vec::new();
        while let Some(i) = self.partial.find('\n') {
            let line: String = self.partial.drain(..=i).collect();
            let line = line.trim_end_matches(['\r', '\n']).to_string();
            if line.trim().is_empty() {
                continue;
            }
            self.lines.push_back(line.clone());
            if self.lines.len() > TAIL_LINES {
                self.lines.pop_front();
            }
            out.push(line);
        }
        if self.partial.len() > 8192 {
            // A huge line without a newline: keep only its end.
            let cut = self.partial.len() - 4096;
            let cut = (cut..self.partial.len())
                .find(|i| self.partial.is_char_boundary(*i))
                .unwrap_or(0);
            self.partial.drain(..cut);
        }
        out
    }

    fn lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self.lines.iter().cloned().collect();
        if !self.partial.trim().is_empty() {
            v.push(self.partial.trim_end().to_string());
            if v.len() > TAIL_LINES {
                v.remove(0);
            }
        }
        v.into_iter()
            .map(|l| {
                let l: String = l.chars().take(200).collect();
                l
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Request, String> {
        parse(s, &|_| false)
    }

    #[test]
    fn parses_requests() {
        assert_eq!(p(""), Ok(Request::List));
        assert_eq!(p("stop 2"), Ok(Request::Stop(Some(2))));
        assert_eq!(p("stop all"), Ok(Request::Stop(None)));
        assert!(p("stop").is_err());
        assert_eq!(p("pid 1234"), Ok(Request::Pid(1234)));
        assert!(p("pid x").is_err());
        assert_eq!(p("cargo"), Ok(Request::Program("cargo".into())));
        assert_eq!(
            p("kicad-cli.exe"),
            Ok(Request::Program("kicad-cli.exe".into()))
        );
        assert_eq!(
            p(r"C:\builds\out.log until Finished release"),
            Ok(Request::File {
                path: r"C:\builds\out.log".into(),
                until: Some("Finished release".into())
            })
        );
        assert_eq!(
            p(r#""C:\my builds\out.log""#),
            Ok(Request::File {
                path: r"C:\my builds\out.log".into(),
                until: None
            })
        );
        assert!(p(r"builds\out.log").is_err(), "relative path");
        assert!(p("cargo until done").is_err());
        assert!(p("rm -rf; x").is_err());
    }

    #[test]
    fn tail_keeps_the_last_lines() {
        let mut t = Tail::default();
        assert_eq!(t.push("a\nb\npart"), vec!["a", "b"]);
        assert_eq!(t.push("ial\n\r\n"), vec!["partial"]);
        for i in 0..10 {
            t.push(&format!("line {i}\n"));
        }
        let l = t.lines();
        assert_eq!(l.len(), TAIL_LINES);
        assert_eq!(l.last().unwrap(), "line 9");
    }

    #[test]
    fn exit_codes_read_well() {
        assert!(describe_exit("`cargo`", 0, None).0);
        let (ok, s) = describe_exit("`cargo`", 101, None);
        assert!(!ok && s.contains("code 101"));
        assert!(describe_exit("x", 0xC000_0005, None)
            .1
            .contains("0xC0000005"));
    }

    #[test]
    fn follows_a_growing_file_until_a_line() {
        let dir = std::env::temp_dir().join(format!("lg-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("build.log");
        std::fs::write(&path, "old line with Finished\n").unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (p2, c2) = (path.clone(), cancel.clone());
        let t = std::thread::spawn(move || follow_file(&p2, Some("finished"), "`build.log`", &c2));
        std::thread::sleep(Duration::from_millis(500));
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        use std::io::Write;
        writeln!(f, "Compiling x").unwrap();
        writeln!(f, "    Finished release in 3s").unwrap();
        drop(f);
        let (ok, summary, tail) = t.join().unwrap().unwrap();
        assert!(ok, "{summary}");
        assert_eq!(tail.last().unwrap(), "    Finished release in 3s");
        assert!(
            !tail.iter().any(|l| l.contains("old line")),
            "only new lines count"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn watches_a_real_program_until_it_exits() {
        let mut child = std::process::Command::new("cmd")
            .args(["/C", "ping -n 2 127.0.0.1 >nul & exit 3"])
            .spawn()
            .unwrap();
        let procs = open_pid(child.id());
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(3));
        // Opened before it exited: the handle still has its exit code.
        let procs = procs.expect("the process was running");
        assert_eq!(wait_programs(&procs, &AtomicBool::new(false)), Some(3));
    }
}

//! Files on this computer: what a path may be, and reading, listing and
//! writing.
//!
//! A path has to be a full path on a drive. It is resolved (links, `..`,
//! short names) before anything is decided about it, and the resolved path
//! is the one that is shown to the user and opened. Places that hold
//! passwords and keys are refused whatever the user allowed, as is writing
//! where Windows would run what was written.

use std::collections::VecDeque;
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, Instant};

/// Largest file read.
const MAX_READ: u64 = 20 * 1024 * 1024;
/// Most entries shown of a folder, and found by a search.
const MAX_LIST: usize = 200;
const MAX_FOUND: usize = 100;
/// How much a search looks through.
const MAX_DEPTH: usize = 8;
const MAX_VISIT: usize = 50_000;
const MAX_TIME: Duration = Duration::from_secs(5);

const NETWORK: &str = "Folders on other computers (\\\\server\\...) can't be used.";

/// A full path on a drive, as typed: `~` is the user's folder.
fn plain(text: &str) -> Result<PathBuf, String> {
    let mut t = text.trim().trim_matches('"').replace('/', "\\");
    if t == "~" || t.starts_with("~\\") {
        let home = std::env::var("USERPROFILE").map_err(|_| "I don't know your folder.")?;
        t = format!("{home}{}", &t[1..]);
    }
    if t.starts_with("\\\\") {
        return Err(NETWORK.into());
    }
    let b = t.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return Err(format!(
            "\"{t}\" isn't a full path. It should look like C:\\Users\\you\\Downloads\\file.txt."
        ));
    }
    if t[3..].contains(|c: char| c.is_control() || "<>:\"|?*".contains(c)) {
        return Err("That path has characters Windows doesn't allow.".into());
    }
    for part in t[3..].split('\\').filter(|p| !p.is_empty()) {
        if part == "." || part == ".." {
            continue;
        }
        if part.ends_with(['.', ' ']) || is_device(part) {
            return Err(format!("\"{part}\" isn't a name Windows allows."));
        }
    }
    Ok(PathBuf::from(t))
}

/// `CON`, `COM1.txt` and so on: devices whatever folder they seem to be in.
pub(crate) fn is_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or("").trim_end();
    let s = stem.to_ascii_uppercase();
    if matches!(
        s.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) {
        return true;
    }
    let rest = s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT"));
    rest.is_some_and(|r| {
        let mut c = r.chars();
        matches!(c.next(), Some('0'..='9' | '¹' | '²' | '³')) && c.next().is_none()
    })
}

/// Without `\\?\`, and only if it is on a drive.
fn on_a_drive(p: &Path) -> Result<PathBuf, String> {
    match p.components().next() {
        Some(Component::Prefix(x)) => match x.kind() {
            Prefix::Disk(_) => Ok(p.to_path_buf()),
            Prefix::VerbatimDisk(_) => {
                let t = p.to_string_lossy();
                Ok(PathBuf::from(t.trim_start_matches(r"\\?\")))
            }
            _ => Err(NETWORK.into()),
        },
        _ => Err("That isn't a full path.".into()),
    }
}

/// A file or folder that exists, with links and short names resolved.
pub fn existing(text: &str) -> Result<PathBuf, String> {
    let p = plain(text)?;
    match fs::canonicalize(&p) {
        Ok(c) => on_a_drive(&c),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("There's nothing at {}.", p.display()))
        }
        Err(e) => Err(format!("I can't open {}: {e}", p.display())),
    }
}

/// Where to write a file, in a folder that exists, and whether there is a
/// file there now.
pub fn target(text: &str) -> Result<(PathBuf, bool), String> {
    let p = plain(text)?;
    if text.trim_end_matches('"').ends_with(['\\', '/']) {
        return Err("That's a folder; give a file name too.".into());
    }
    if let Ok(meta) = fs::symlink_metadata(&p) {
        if meta.is_dir() {
            return Err("That's a folder; give a file name too.".into());
        }
        return Ok((existing(text)?, true));
    }
    let (Some(dir), Some(name)) = (p.parent(), p.file_name()) else {
        return Err("Give a file name.".into());
    };
    let dir = existing(&dir.to_string_lossy())
        .map_err(|_| format!("There's no folder {}.", dir.display()))?;
    Ok((dir.join(name), false))
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().to_lowercase().replace('/', "\\")
}

fn is_under(path: &Path, dir: &Path) -> bool {
    let (p, d) = (lower(path), lower(dir));
    Path::new(&p).starts_with(Path::new(&d))
}

/// Whether `path` (resolved) is in one of `folders`.
pub fn within(path: &Path, folders: &[PathBuf]) -> bool {
    folders
        .iter()
        .any(|f| existing(&f.to_string_lossy()).is_ok_and(|f| is_under(path, &f)))
}

/// Whether "always allow" may be offered for `folder`: not a whole drive,
/// nor the folder that holds the user's whole profile.
pub fn can_always(folder: &Path) -> bool {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from);
    folder.components().count() > 2 && !home.is_some_and(|h| is_under(&h, folder))
}

/// Folder names that hold passwords, keys or sign-ins.
const SECRET_DIRS: &[&str] = &[
    ".ssh",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".docker",
    ".password-store",
    ".claude",
    ".codex",
    ".gcloud",
    "gcloud",
];
/// The same, deeper in.
const SECRET_PLACES: &[&str] = &[
    r"\microsoft\credentials\",
    r"\microsoft\vault\",
    r"\microsoft\protect\",
    r"\microsoft\crypto\",
    r"\microsoft\systemcertificates\",
    r"\google\chrome\user data\",
    r"\microsoft\edge\user data\",
    r"\brave-browser\user data\",
    r"\mozilla\firefox\",
    r"\github cli\",
    r"\1password\",
    r"\bitwarden\",
    r"\windows\system32\config\",
    r"\.config\gh\",
];
const SECRET_FILES: &[&str] = &[
    ".git-credentials",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    "pgpass.conf",
    "credentials",
    "credentials.json",
    "credentials.toml",
    "secrets.json",
    "secrets.toml",
    "secrets.yaml",
    "secrets.yml",
    "ntuser.dat",
    ".env",
    "consolehost_history.txt",
];
const SECRET_STARTS: &[&str] = &["id_rsa", "id_ed25519", "id_ecdsa", "id_dsa", ".env."];
const SECRET_ENDS: &[&str] = &[
    "pem", "pfx", "p12", "key", "kdbx", "kdb", "jks", "keystore", "ppk", "ovpn", "rdp", "gpg",
    "asc",
];

/// Why `path` (resolved) is off limits, if it is. `own` is Little Guy's data
/// folder.
pub fn secret(path: &Path, own: &Path) -> Option<String> {
    let own = fs::canonicalize(own)
        .ok()
        .and_then(|p| on_a_drive(&p).ok())
        .unwrap_or_else(|| own.to_path_buf());
    if is_under(path, &own) {
        return Some("That's my own data; I can't open it that way.".into());
    }
    let low = lower(path);
    let full = format!("{low}\\");
    let name = low.rsplit('\\').next().unwrap_or("");
    let hit = low.split('\\').any(|c| SECRET_DIRS.contains(&c))
        || SECRET_PLACES.iter().any(|p| full.contains(p))
        || SECRET_FILES.contains(&name)
        || SECRET_STARTS.iter().any(|s| name.starts_with(s))
        || Path::new(name)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| SECRET_ENDS.contains(&e));
    hit.then(|| {
        "That may hold passwords or keys, so I never open it. Open it yourself if you need it."
            .into()
    })
}

/// What Windows runs when it is double-clicked.
const RUNS: &[&str] = &[
    "exe",
    "com",
    "scr",
    "pif",
    "bat",
    "cmd",
    "ps1",
    "psm1",
    "psd1",
    "vbs",
    "vbe",
    "jse",
    "wsf",
    "wsh",
    "hta",
    "msi",
    "msp",
    "cpl",
    "dll",
    "sys",
    "inf",
    "reg",
    "lnk",
    "url",
    "scf",
    "jar",
    "msc",
    "appref-ms",
    "settingcontent-ms",
    "library-ms",
];

/// Why a file can't be written at `path` (resolved), if it can't.
pub fn unwritable(path: &Path, own: &Path) -> Option<String> {
    if let Some(why) = secret(path, own) {
        return Some(why);
    }
    let low = lower(path);
    let ext = Path::new(&low).extension().and_then(|e| e.to_str());
    if ext.is_some_and(|e| RUNS.contains(&e)) {
        return Some(
            "I don't write programs or scripts that way. For a script, use the script tools: you approve those before they run."
                .into(),
        );
    }
    let set_up = [
        r"\windows\",
        r"\program files\",
        r"\program files (x86)\",
        r"\programdata\",
        r"\appdata\",
        r"\windowspowershell\",
        r"\documents\powershell\",
        r"\.git\",
        r"\.vscode\",
        r"\$recycle.bin\",
    ];
    set_up.iter().any(|p| low.contains(p)).then(|| {
        "That's where Windows or a program keeps its own files, so I don't write there.".into()
    })
}

/// A size as people say it.
pub fn size(bytes: u64) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        1_048_576..=1_073_741_823 => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.1} GB", bytes as f64 / 1_073_741_824.0),
    }
}

/// The names in a folder, folders first.
pub fn list(dir: &Path) -> Result<String, String> {
    let read = fs::read_dir(dir).map_err(|e| format!("I can't list {}: {e}", dir.display()))?;
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for e in read.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        match e.metadata() {
            Ok(m) if m.is_dir() => dirs.push(format!("{name}\\")),
            Ok(m) => files.push(format!("{name}  ({})", size(m.len()))),
            Err(_) => files.push(name),
        }
    }
    dirs.sort_by_key(|n| n.to_lowercase());
    files.sort_by_key(|n| n.to_lowercase());
    let total = dirs.len() + files.len();
    if total == 0 {
        return Ok("(empty)".into());
    }
    let mut out: Vec<String> = dirs.into_iter().chain(files).take(MAX_LIST).collect();
    if total > out.len() {
        out.push(format!("... and {} more", total - out.len()));
    }
    Ok(out.join("\n"))
}

/// Whether `name` fits `want`: part of it, or `*` for anything.
fn fits(name: &str, want: &str) -> bool {
    if !want.contains('*') {
        return name.contains(want);
    }
    let parts: Vec<&str> = want.split('*').collect();
    let mut rest = name;
    for (i, p) in parts.iter().enumerate() {
        if i == 0 {
            match rest.strip_prefix(p) {
                Some(r) => rest = r,
                None => return false,
            }
        } else if i == parts.len() - 1 {
            return rest.ends_with(p);
        } else {
            match rest.find(p) {
                Some(at) => rest = &rest[at + p.len()..],
                None => return false,
            }
        }
    }
    true
}

/// The files under `dir` whose name fits `want` (any case).
pub fn find(dir: &Path, want: &str, own: &Path, stop: crate::Stop) -> Result<String, String> {
    let want = want.trim().to_lowercase();
    let started = Instant::now();
    let mut todo = VecDeque::from([(dir.to_path_buf(), 0)]);
    let (mut found, mut seen, mut all) = (Vec::new(), 0, true);
    'look: while let Some((d, depth)) = todo.pop_front() {
        let Ok(read) = fs::read_dir(&d) else { continue };
        for e in read.flatten() {
            seen += 1;
            if stop() {
                return Err(crate::STOPPED.into());
            }
            if seen > MAX_VISIT || started.elapsed() > MAX_TIME || found.len() >= MAX_FOUND {
                all = false;
                break 'look;
            }
            // Of the entry itself: a link leads elsewhere, so it isn't followed.
            let Ok(kind) = e.file_type() else { continue };
            let path = e.path();
            if kind.is_symlink() || secret(&path, own).is_some() {
                continue;
            }
            if kind.is_dir() {
                if depth < MAX_DEPTH {
                    todo.push_back((path, depth + 1));
                }
            } else if fits(&e.file_name().to_string_lossy().to_lowercase(), &want) {
                let rel = path.strip_prefix(dir).unwrap_or(&path);
                let len = e.metadata().map_or(0, |m| m.len());
                found.push(format!("{}  ({})", rel.display(), size(len)));
            }
        }
    }
    let mut out = match found.is_empty() {
        true => "(nothing found)".to_string(),
        false => found.join("\n"),
    };
    if !all {
        out.push_str("\n(I stopped looking there; there may be more.)");
    }
    Ok(out)
}

pub(crate) fn decode(b: &[u8]) -> Option<String> {
    let wide = |b: &[u8], f: fn([u8; 2]) -> u16| {
        let w: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| f(*c)).collect();
        String::from_utf16_lossy(&w)
    };
    match b {
        [0xFF, 0xFE, rest @ ..] => Some(wide(rest, u16::from_le_bytes)),
        [0xFE, 0xFF, rest @ ..] => Some(wide(rest, u16::from_be_bytes)),
        [0xEF, 0xBB, 0xBF, rest @ ..] => Some(String::from_utf8_lossy(rest).into_owned()),
        _ if b.iter().take(8192).any(|c| *c == 0) => None,
        _ => Some(String::from_utf8_lossy(b).into_owned()),
    }
}

/// The text of `path` from line `start` (from 1), about `max` bytes of it.
pub fn read(path: &Path, start: usize, max: usize) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|e| format!("I can't open {}: {e}", path.display()))?;
    if meta.is_dir() {
        return Err("That's a folder; list it instead.".into());
    }
    if meta.len() > MAX_READ {
        return Err(format!(
            "That file is too big to read ({}).",
            size(meta.len())
        ));
    }
    let bytes = fs::read(path).map_err(|e| format!("I can't read {}: {e}", path.display()))?;
    let Some(text) = decode(&bytes) else {
        return Err(format!("That isn't a text file ({}).", size(meta.len())));
    };
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok("(empty)".into());
    }
    let first = start.max(1);
    if first > lines.len() {
        return Err(format!("The file has only {} lines.", lines.len()));
    }
    let mut out = String::new();
    let mut last = first - 1;
    for l in &lines[first - 1..] {
        if out.len() + l.len() > max {
            break;
        }
        out.push_str(l);
        out.push('\n');
        last += 1;
    }
    if last < first {
        // One enormous line: its start.
        let mut end = max.min(lines[last].len());
        while !lines[last].is_char_boundary(end) {
            end -= 1;
        }
        out = format!("{}\n(that line goes on)\n", &lines[last][..end]);
        last += 1;
    }
    if first > 1 || last < lines.len() {
        out = format!("Lines {first} to {last} of {}:\n{out}", lines.len());
    }
    Ok(out)
}

/// Write `text` at `path` (from [`target`]). Without `replace`, a file that
/// is there already stays as it is.
pub fn write(path: &Path, text: &str, replace: bool) -> Result<(), String> {
    let err = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::AlreadyExists => "There's already a file with that name.".to_string(),
        _ => format!("I can't write {}: {e}", path.display()),
    };
    let mut made = None;
    let tmp = if replace {
        // Whole or not at all.
        let t = path.with_file_name(format!(
            "{}.{}.tmp",
            path.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id()
        ));
        made = Some(t.clone());
        t
    } else {
        path.to_path_buf()
    };
    let done = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
        .and_then(|()| match &made {
            Some(t) => fs::rename(t, path),
            None => Ok(()),
        });
    if let (Err(_), Some(t)) = (&done, &made) {
        let _ = fs::remove_file(t);
    }
    done.map_err(err)
}

/// `name` in `dir`, or `name (2)` and so on if that is taken.
pub fn free_name(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy();
    let ext = p
        .extension()
        .map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
    let mut at = dir.join(name);
    let mut n = 2;
    while fs::symlink_metadata(&at).is_ok() {
        at = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    at
}

/// Tell Windows this file came from the internet, as a browser does, so it
/// is careful with it.
pub fn mark_downloaded(path: &Path) {
    let mut p = path.as_os_str().to_owned();
    p.push(":Zone.Identifier");
    let _ = fs::write(PathBuf::from(p), "[ZoneTransfer]\r\nZoneId=3\r\n");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lg-reach-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        existing(&d.to_string_lossy()).unwrap()
    }

    #[test]
    fn only_full_paths_on_a_drive() {
        for bad in [
            "notes.txt",
            r"\Windows",
            r"C:notes.txt",
            r"\\server\share\a.txt",
            "//server/share/a.txt",
            r"\\?\C:\a.txt",
            r"\\.\PhysicalDrive0",
            r"C:\a.txt:stream",
            r"C:\a?.txt",
            r"C:\con",
            r"C:\x\COM1.txt",
            r"C:\x\nul .txt",
            r"C:\x\a. \b",
            r"C:\x\trailing.",
        ] {
            assert!(plain(bad).is_err(), "{bad}");
        }
        assert_eq!(plain(r#" "C:/a b/c.txt" "#), Ok(r"C:\a b\c.txt".into()));
        assert!(plain(r"C:\common\console.txt").is_ok());
        assert!(plain("~/Downloads").unwrap().is_absolute());
    }

    #[test]
    fn secrets_are_off_limits() {
        let own = Path::new(r"C:\Users\x\AppData\Local\LittleGuy");
        for p in [
            r"C:\Users\x\.ssh\config",
            r"C:\Users\x\.SSH",
            r"D:\app\.env",
            r"D:\app\.env.local",
            r"D:\keys\server.PEM",
            r"C:\Users\x\id_ed25519.pub",
            r"C:\Users\x\AppData\Local\LittleGuy\littleguy.db",
            r"c:\users\x\appdata\local\littleguy",
            r"C:\Users\x\AppData\Local\Google\Chrome\User Data\Default\Cookies",
            r"C:\Users\x\AppData\Roaming\GitHub CLI\hosts.yml",
            r"C:\Windows\System32\config\SAM",
        ] {
            assert!(secret(Path::new(p), own).is_some(), "{p}");
        }
        for p in [
            r"C:\Users\x\Downloads\a.txt",
            r"D:\code\environment.rs",
            r"C:\Users\x\AppData\Local\LittleGuyOther\a.txt",
        ] {
            assert!(secret(Path::new(p), own).is_none(), "{p}");
        }
    }

    #[test]
    fn nothing_that_runs_is_written() {
        let own = Path::new(r"C:\nowhere");
        for p in [
            r"D:\a.bat",
            r"D:\a.PS1",
            r"C:\Windows\a.txt",
            r"C:\Users\x\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Startup\a.txt",
            r"D:\repo\.git\hooks\pre-commit",
            r"C:\Users\x\Documents\WindowsPowerShell\a.txt",
            r"C:\Users\x\.ssh\authorized_keys",
        ] {
            assert!(unwritable(Path::new(p), own).is_some(), "{p}");
        }
        assert!(unwritable(Path::new(r"D:\notes\a.md"), own).is_none());
    }

    #[test]
    fn folders_hold_what_is_in_them() {
        let d = dir("within");
        fs::create_dir_all(d.join("in")).unwrap();
        fs::write(d.join("in/a.txt"), "x").unwrap();
        fs::create_dir_all(d.join("inside")).unwrap();
        let allow = [d.join("IN")];
        let at = |s: &str| existing(&d.join(s).to_string_lossy()).unwrap();
        assert!(within(&at("in/a.txt"), &allow));
        assert!(
            !within(&at("inside"), &allow),
            "a name that starts the same"
        );
        assert!(!within(&at(r"in\..\inside"), &allow));
        assert!(!within(&at("in"), &[]));
        assert!(!can_always(Path::new(r"C:\")));
        assert!(!can_always(Path::new(r"C:\Users")));
        let home = std::env::var("USERPROFILE").unwrap();
        assert!(!can_always(Path::new(&home)));
        assert!(can_always(&Path::new(&home).join("Downloads")));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn a_link_is_where_it_leads() {
        let d = dir("link");
        fs::create_dir_all(d.join("safe")).unwrap();
        fs::create_dir_all(d.join("other/.ssh")).unwrap();
        fs::write(d.join("other/.ssh/key.txt"), "x").unwrap();
        // A junction needs no rights.
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(d.join("safe").join("door"))
            .arg(d.join("other"))
            .output()
            .unwrap();
        assert!(made.status.success());
        let p = existing(&d.join("safe/door/.ssh/key.txt").to_string_lossy()).unwrap();
        assert!(p.ends_with("other/.ssh/key.txt"), "{}", p.display());
        assert!(secret(&p, Path::new(r"C:\nowhere")).is_some());
        assert!(!within(&p, &[d.join("safe")]));
        let (t, there) = target(&d.join("safe/door/new.txt").to_string_lossy()).unwrap();
        assert!(!there && !within(&t, &[d.join("safe")]));
        let all = find(&d.join("safe"), "txt", Path::new(r"C:\nowhere"), &|| false).unwrap();
        assert_eq!(all, "(nothing found)");
        let _ = fs::remove_dir(d.join("safe").join("door"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn lists_finds_and_reads() {
        let d = dir("read");
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::write(d.join("b.txt"), "one\r\ntwo\r\nthree\r\n").unwrap();
        fs::write(d.join("sub/Build.LOG"), "x".repeat(2048)).unwrap();
        fs::write(d.join("sub/.env"), "secret").unwrap();
        fs::write(d.join("pic.bin"), [1, 0, 2]).unwrap();
        fs::write(d.join("wide.txt"), [0xFF, 0xFE, b'h', 0, b'i', 0]).unwrap();
        let own = Path::new(r"C:\nowhere");
        assert_eq!(
            list(&d).unwrap(),
            "sub\\\nb.txt  (17 B)\npic.bin  (3 B)\nwide.txt  (6 B)"
        );
        let f = |w| find(&d, w, own, &|| false).unwrap();
        assert_eq!(f("*.log"), "sub\\Build.LOG  (2.0 KB)");
        assert_eq!(f("build"), "sub\\Build.LOG  (2.0 KB)");
        assert_eq!(f("env"), "(nothing found)");
        assert!(find(&d, "x", own, &|| true).is_err());
        let r = |n: &str, s, m| read(&d.join(n), s, m);
        assert_eq!(r("b.txt", 1, 999).unwrap(), "one\ntwo\nthree\n");
        assert_eq!(r("b.txt", 2, 4).unwrap(), "Lines 2 to 2 of 3:\ntwo\n");
        assert!(r("b.txt", 9, 4).is_err());
        assert_eq!(r("wide.txt", 1, 99).unwrap(), "hi\n");
        assert!(r("pic.bin", 1, 99).unwrap_err().contains("text file"));
        assert!(r("sub/Build.LOG", 1, 100).unwrap().starts_with("xxx"));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn writes_and_replaces() {
        let d = dir("write");
        let name = d.join("a.txt").to_string_lossy().into_owned();
        let (p, there) = target(&name).unwrap();
        assert!(!there);
        write(&p, "one", false).unwrap();
        let (p, there) = target(&name).unwrap();
        assert!(there);
        assert!(write(&p, "two", false).unwrap_err().contains("already"));
        assert_eq!(fs::read_to_string(&p).unwrap(), "one");
        write(&p, "two", true).unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 1);
        assert!(target(&d.join("no/a.txt").to_string_lossy()).is_err());
        assert!(target(&d.to_string_lossy()).is_err());
        assert_eq!(free_name(&d, "a.txt"), d.join("a (2).txt"));
        assert_eq!(free_name(&d, "b.txt"), d.join("b.txt"));
        mark_downloaded(&p);
        assert_eq!(fs::read_to_string(&p).unwrap(), "two");
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn names_fit() {
        assert!(fits("a-build.zip", "*.zip"));
        assert!(fits("a-build.zip", "a*build*"));
        assert!(!fits("a-build.zip", "b*.zip"));
        assert!(!fits("a.zip.txt", "*.zip"));
        assert!(fits("anything", "*"));
    }
}

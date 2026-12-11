//! `/get`, `/watch gh` and `/reach`: files from the web and from GitHub
//! Actions, and what the model may reach by itself (docs/reach.md).
//!
//! The commands are the user's own, so they ask nothing; what the model asks
//! for goes through `reach_tools`.

use crate::mcp_glue::code;
use littleguy_core::config::{is_site, ReachSection};
use littleguy_reach::github::{self, Link, Repo, Which};
use littleguy_reach::web::{self, WebError};
use littleguy_reach::{files, Stop};
use littleguy_work::fmt::md;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How often a GitHub run is looked at.
const POLL: Duration = Duration::from_secs(15);
/// How often whether to stop is.
const NAP: Duration = Duration::from_millis(250);
/// A run that takes longer is given up on, and so is GitHub when it has not
/// answered for this many looks.
const LIMIT: Duration = Duration::from_secs(24 * 3600);
const MISSES: u32 = 20;
/// Files named when some were saved.
const NAMED: usize = 8;

/// What to get when a run has passed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Get {
    /// All the files (artifacts) it left.
    All,
    /// The one with this name.
    Named(String),
    /// What is at this address.
    Url(String),
}

/// `/watch gh ...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunWatch {
    /// None: the last one watched.
    pub repo: Option<Repo>,
    pub which: Which,
    pub get: Option<Get>,
    /// None: Downloads.
    pub to: Option<PathBuf>,
}

/// `/get ...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Download {
    pub url: String,
    pub to: Option<PathBuf>,
}

/// How a watch or a download ended: well or not, in a sentence, and the
/// files it saved. None if it was stopped.
pub type Ending = Option<(bool, String, Vec<String>)>;

const HOW_WATCH: &str = "Try `/watch gh owner/repo`, or `/watch gh owner/repo then get files`.";

/// What follows `/watch` if it is about GitHub: `gh ...`, or a run's address.
pub fn about_github(rest: &str) -> Option<&str> {
    let (first, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    match first.to_ascii_lowercase().as_str() {
        "gh" | "gha" | "github" => Some(after.trim()),
        w if w.starts_with("https://") => Some(rest),
        _ => None,
    }
}

/// Split at the last `word` (lower case, with its spaces), any case.
fn split_at<'a>(text: &'a str, word: &str) -> (&'a str, Option<&'a str>) {
    match text.to_ascii_lowercase().rfind(word) {
        Some(i) => (text[..i].trim(), Some(text[i + word.len()..].trim())),
        None => (text.trim(), None),
    }
}

/// `... to <folder>` at the end, if that is a folder.
fn split_folder(text: &str) -> Result<(&str, Option<PathBuf>), String> {
    let (before, to) = split_at(text, " to ");
    let Some(to) = to else {
        return Ok((before, None));
    };
    let dir = files::existing(to)?;
    if !dir.is_dir() {
        return Err(format!("{} isn't a folder.", code(to)));
    }
    Ok((before, Some(dir)))
}

pub fn parse_run(rest: &str) -> Result<RunWatch, String> {
    let (left, then) = match rest.to_ascii_lowercase().find(" then ") {
        Some(i) => (rest[..i].trim(), Some(rest[i + 6..].trim())),
        None => (rest.trim(), None),
    };
    let (left, then) = match left.strip_prefix("then ") {
        // `/watch gh then get files`: the last repository again.
        Some(t) if then.is_none() => ("", Some(t)),
        _ => (left, then),
    };
    let mut w = RunWatch {
        repo: None,
        which: Which::Latest(None),
        get: None,
        to: None,
    };
    let mut words = left.split_whitespace();
    if let Some(first) = words.next() {
        match github::parse_link(first) {
            Some(Link::Run { repo, id }) => {
                w.repo = Some(repo);
                w.which = Which::Run(id);
            }
            _ => {
                let page = first.strip_prefix("https://").unwrap_or(first);
                let page = page.trim_end_matches('/').trim_end_matches("/actions");
                w.repo = Some(Repo::parse(page).ok_or_else(|| {
                    format!("{} isn't a GitHub repository. {HOW_WATCH}", code(first))
                })?);
            }
        }
    }
    if let Some(n) = words.next() {
        w.which = match n.trim_start_matches('#').parse() {
            Ok(id) => Which::Run(id),
            Err(_) => Which::Latest(Some(n.to_string())),
        };
    }
    if words.next().is_some() {
        return Err(format!("I didn't follow that. {HOW_WATCH}"));
    }
    if let Some(then) = then {
        let (what, to) = split_folder(then)?;
        let (verb, what) = what.split_once(char::is_whitespace).unwrap_or((what, ""));
        let verbs = ["get", "curl", "download", "save", "fetch", "grab"];
        if !verbs.contains(&verb.to_ascii_lowercase().as_str()) {
            return Err(format!(
                "After `then` I can get the run's files. {HOW_WATCH}"
            ));
        }
        w.get = Some(what_to_get(what)?);
        w.to = to;
    }
    Ok(w)
}

/// `files`, an artifact's name or a file's address.
pub fn what_to_get(what: &str) -> Result<Get, String> {
    let what = what.trim();
    let low = what.to_ascii_lowercase();
    let all = low.split_whitespace().all(|w| {
        matches!(
            w,
            "the" | "its" | "all" | "any" | "file" | "files" | "artifact" | "artifacts" | "it"
        )
    });
    Ok(if all {
        Get::All
    } else if low.contains("://") {
        Get::Url(web::check(what)?.into())
    } else {
        Get::Named(what.to_string())
    })
}

pub fn parse_get(rest: &str) -> Result<Download, String> {
    if rest.is_empty() {
        return Err(
            "Get what? `/get https://example.com/file.zip` saves it in Downloads, and a GitHub run's address gets the files it left."
                .into(),
        );
    }
    let (url, to) = split_folder(rest)?;
    Ok(Download {
        url: web::check(url)?.into(),
        to,
    })
}

/// The user's Downloads folder.
pub fn downloads() -> Result<PathBuf, String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    let found = unsafe {
        SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None)
            .ok()
            .and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as _));
                s
            })
    };
    found
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .ok_or_else(|| "I can't find your Downloads folder.".to_string())
}

fn folder(to: &Option<PathBuf>) -> Result<PathBuf, String> {
    match to {
        Some(d) => Ok(d.clone()),
        None => downloads(),
    }
}

/// What was saved, in words, and the files' names.
fn saved(s: &github::Saved) -> (String, Vec<String>) {
    let text = format!(
        "Saved {} ({}) in {}.",
        match s.files.len() {
            1 => "1 file".to_string(),
            n => format!("{n} files"),
        },
        files::size(s.bytes),
        code(&s.folder.display().to_string())
    );
    let mut names: Vec<String> = s.files.iter().take(NAMED).cloned().collect();
    if s.files.len() > names.len() {
        names.push(format!("... and {} more", s.files.len() - names.len()));
    }
    (text, names)
}

/// Save what is at `url`: a GitHub run's files, or a file.
pub fn get(url: &str, folder: &Path, stop: Stop) -> Result<(String, Vec<String>), String> {
    let link = github::parse_link(url);
    if let Some(l @ (Link::Run { .. } | Link::Artifact { .. })) = &link {
        return github::save_link(l, folder, stop).map(|s| saved(&s));
    }
    match web::download(&web::check(url)?, folder, stop) {
        Ok(s) => Ok((
            format!(
                "Saved {} ({}).",
                code(&s.path.display().to_string()),
                files::size(s.bytes)
            ),
            Vec::new(),
        )),
        // A private release: `gh` is signed in.
        Err(WebError::Status(401 | 403 | 404)) if link.is_some() && github::installed() => {
            let l = link.as_ref().expect("checked");
            github::save_link(l, folder, stop).map(|s| saved(&s))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// The work of `/get`.
pub fn run_download(d: &Download, stop: Stop) -> Ending {
    let got = folder(&d.to).and_then(|f| get(&d.url, &f, stop));
    match got {
        _ if stop() => None,
        Ok((text, names)) => Some((true, text, names)),
        Err(e) => Some((false, format!("I couldn't get that. {e}"), Vec::new())),
    }
}

/// Sleep, unless told to stop.
fn wait(time: Duration, stop: Stop) -> bool {
    let until = Instant::now() + time;
    while Instant::now() < until {
        if stop() {
            return false;
        }
        std::thread::sleep(NAP);
    }
    true
}

/// The work of `/watch gh`.
pub fn run_watch(repo: &Repo, w: &RunWatch, stop: Stop) -> Ending {
    let sorry = |e: String| Some((false, e, Vec::new()));
    let started = Instant::now();
    let mut run = match github::find(repo, &w.which, stop) {
        _ if stop() => return None,
        Ok(r) => r,
        Err(e) => return sorry(e),
    };
    let waited = !run.finished();
    let mut misses = 0;
    while !run.finished() {
        if !wait(POLL, stop) {
            return None;
        }
        if started.elapsed() > LIMIT {
            return sorry(format!(
                "I stopped waiting for {} after a day.",
                code(repo.as_str())
            ));
        }
        match github::status(repo, run.id, stop) {
            Ok(r) => (run, misses) = (r, 0),
            Err(_) if misses < MISSES => misses += 1,
            Err(e) => return sorry(e),
        }
    }
    let name = match run.workflow.is_empty() {
        true => "The run".to_string(),
        false => code(&run.workflow),
    };
    let what = format!("{name} on {} ({})", code(repo.as_str()), md(&run.title));
    if !run.passed() {
        let how = match run.conclusion.as_str() {
            "failure" => "failed".to_string(),
            "cancelled" => "was cancelled".into(),
            "timed_out" => "timed out".into(),
            c => format!("ended as {}", code(c)),
        };
        let not = if w.get.is_some() {
            " so I got no files"
        } else {
            ""
        };
        let comma = if not.is_empty() { "" } else { "," };
        return sorry(format!("{what} {how}{comma}{not}. {}", run.url));
    }
    let had = if waited {
        "passed"
    } else {
        "had already passed"
    };
    let Some(get_what) = &w.get else {
        return Some((true, format!("{what} {had}. {}", run.url), Vec::new()));
    };
    let got = folder(&w.to).and_then(|f| match get_what {
        Get::All => github::save_run(repo, run.id, None, &f, stop).map(|s| saved(&s)),
        Get::Named(n) => github::save_run(repo, run.id, Some(n), &f, stop).map(|s| saved(&s)),
        Get::Url(u) => get(u, &f, stop),
    });
    match got {
        _ if stop() => None,
        Ok((text, names)) => Some((true, format!("{what} {had}. {text}"), names)),
        Err(e) => sorry(format!(
            "{what} {had}, but I couldn't get its files. {e} {}",
            run.url
        )),
    }
}

/// `/reach ...`
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Show,
    Web(bool),
    Files(bool),
    Allow(Place),
    Forget(String),
}

/// Somewhere the model may reach without asking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    Site(String),
    Folder(PathBuf),
}

/// `own`: Little Guy's data.
pub fn parse(rest: &str, own: &Path) -> Result<Request, String> {
    let (first, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let after = after.trim();
    let on = match after.to_ascii_lowercase().as_str() {
        "on" => Some(true),
        "off" => Some(false),
        _ => None,
    };
    match (first.to_ascii_lowercase().as_str(), on) {
        ("", _) => Ok(Request::Show),
        ("web", Some(on)) => Ok(Request::Web(on)),
        ("files", Some(on)) => Ok(Request::Files(on)),
        ("allow", None) if !after.is_empty() => place(after, own).map(Request::Allow),
        ("forget", None) if !after.is_empty() => Ok(Request::Forget(after.to_string())),
        _ => Err("Try `/reach`, `/reach web off`, `/reach files off`, `/reach allow github.com` or `/reach forget github.com`.".into()),
    }
}

fn place(text: &str, own: &Path) -> Result<Place, String> {
    let low = text.to_ascii_lowercase();
    let site = low.strip_prefix("https://").unwrap_or(&low);
    let site = site.split('/').next().unwrap_or(site);
    if is_site(site) && !text.contains('\\') {
        return Ok(Place::Site(site.to_string()));
    }
    let dir = files::existing(text)?;
    if !dir.is_dir() {
        return Err("That's a file; give its folder.".into());
    }
    if let Some(why) = files::secret(&dir, own) {
        return Err(why);
    }
    if !files::can_always(&dir) {
        return Err("That's too much to open up: pick a folder inside it.".into());
    }
    Ok(Place::Folder(dir))
}

/// Allow `p` in `r`.
pub fn allow(r: &mut ReachSection, p: &Place) {
    match p {
        Place::Site(s) if !r.sites.contains(s) => r.sites.push(s.clone()),
        Place::Folder(f) if !r.folders.contains(f) => r.folders.push(f.clone()),
        _ => {}
    }
}

/// Stop allowing what `text` names; whether it was allowed.
pub fn forget(r: &mut ReachSection, text: &str) -> bool {
    let before = r.sites.len() + r.folders.len();
    let bare = text.trim().trim_matches('"');
    r.sites.retain(|s| !s.eq_ignore_ascii_case(bare));
    let same = |f: &Path| {
        let (a, b) = (f.display().to_string(), bare.replace('/', "\\"));
        a.trim_end_matches('\\').to_lowercase() == b.trim_end_matches('\\').to_lowercase()
    };
    r.folders.retain(|f| !same(f));
    r.sites.len() + r.folders.len() < before
}

/// `/reach`: how things are.
pub fn show(r: &ReachSection) -> String {
    let list = |v: Vec<String>| match v.is_empty() {
        true => "nothing yet".to_string(),
        false => v.iter().map(|s| code(s)).collect::<Vec<_>>().join(", "),
    };
    let web = match r.web {
        false => "off. `/reach web on` turns it on.".to_string(),
        true => format!(
            "on. Opens without asking: {}. I ask before opening any other site.",
            list(r.sites.clone())
        ),
    };
    let files = match r.files {
        false => "off. `/reach files on` turns it on.".to_string(),
        true => format!(
            "on. Read without asking: {}. I ask before opening anything else.",
            list(r.folders.iter().map(|f| f.display().to_string()).collect())
        ),
    };
    format!(
        "**What the model can reach**\n\n- **Web:** {web}\n- **Files:** {files}\n- Saving or changing a file always asks first, and I never open places that hold passwords or keys.\n\n`/reach web off` · `/reach files off` · `/reach allow github.com` · `/reach allow C:\\work` · `/reach forget github.com`"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> RunWatch {
        parse_run(about_github(text).unwrap()).unwrap()
    }

    #[test]
    fn runs_to_watch() {
        assert_eq!(about_github("cargo"), None);
        assert_eq!(about_github("ghost.exe"), None);
        let w = run("gh cli/cli");
        assert_eq!(w.repo.as_ref().unwrap().as_str(), "cli/cli");
        assert_eq!((w.which, w.get), (Which::Latest(None), None));
        assert_eq!(run("GHA cli/cli 12").which, Which::Run(12));
        assert_eq!(
            run("gh cli/cli release.yml").which,
            Which::Latest(Some("release.yml".into()))
        );
        let w = run("https://github.com/cli/cli/actions/runs/12 then curl the files");
        assert_eq!((w.which, w.get), (Which::Run(12), Some(Get::All)));
        let w = run("https://github.com/cli/cli/actions");
        assert_eq!(w.repo.unwrap().as_str(), "cli/cli");
        let w = run("gh cli/cli then get My App");
        assert_eq!(w.get, Some(Get::Named("My App".into())));
        assert_eq!(run("gh cli/cli THEN download").get, Some(Get::All));
        let w = run("gh then get files");
        assert_eq!((w.repo, w.get), (None, Some(Get::All)));
        assert_eq!(run("gh").repo, None);
        let w = run("gh cli/cli 12 then curl https://example.com/a.zip");
        assert_eq!(w.get, Some(Get::Url("https://example.com/a.zip".into())));
        let tmp = std::env::temp_dir();
        let w = run(&format!("gh cli/cli then get files to {}", tmp.display()));
        assert!(w.to.unwrap().is_dir());
        for bad in [
            "gh nonsense",
            "gh a/b c d",
            "gh a/b then dance",
            "gh a/b then get http://example.com/a",
            r"gh a/b then get files to C:\no\such\folder",
            "gh -R/x",
        ] {
            assert!(parse_run(about_github(bad).unwrap()).is_err(), "{bad}");
        }
    }

    #[test]
    fn things_to_get() {
        let d = parse_get("https://example.com/a b.zip").unwrap();
        assert_eq!(d.url, "https://example.com/a%20b.zip");
        assert_eq!(d.to, None);
        let tmp = std::env::temp_dir();
        let d = parse_get(&format!("https://example.com/a to {}", tmp.display())).unwrap();
        assert!(d.url.ends_with("/a") && d.to.unwrap().is_dir());
        assert!(parse_get("").is_err());
        assert!(parse_get("file:///C:/a").is_err());
        assert!(downloads().unwrap().is_dir());
    }

    #[test]
    fn reach_requests() {
        let own = Path::new(r"C:\nowhere");
        let p = |s: &str| parse(s, own);
        assert_eq!(p(""), Ok(Request::Show));
        assert_eq!(p("web off"), Ok(Request::Web(false)));
        assert_eq!(p("FILES on"), Ok(Request::Files(true)));
        for s in ["allow GitHub.com", "allow https://github.com/a/b"] {
            assert_eq!(
                p(s),
                Ok(Request::Allow(Place::Site("github.com".into()))),
                "{s}"
            );
        }
        let tmp = files::existing(&std::env::temp_dir().to_string_lossy()).unwrap();
        assert_eq!(
            p(&format!("allow {}", tmp.display())),
            Ok(Request::Allow(Place::Folder(tmp.clone())))
        );
        for bad in [r"allow C:\", "allow", "web", "allow everything", "x"] {
            assert!(p(bad).is_err(), "{bad}");
        }
        assert!(parse(&format!("allow {}", tmp.display()), &tmp).is_err());

        let mut r = ReachSection::default();
        allow(&mut r, &Place::Site("github.com".into()));
        allow(&mut r, &Place::Site("github.com".into()));
        allow(&mut r, &Place::Folder(tmp.clone()));
        assert_eq!((r.sites.len(), r.folders.len()), (1, 1));
        let s = show(&r);
        assert!(s.contains("`github.com`") && s.contains("Read without asking: `"));
        assert!(forget(&mut r, "GitHub.com"));
        let typed = format!("{}\\", tmp.display()).to_uppercase();
        assert!(forget(&mut r, &typed));
        assert!(!forget(&mut r, "github.com"));
        assert_eq!(r, ReachSection::default());
    }

    /// Real runs: `LG_GH="owner/repo workflow.yml then get files to C:\dir"`
    /// (several with `;`). What each came to is printed.
    #[test]
    #[ignore = "talks to GitHub"]
    fn live_watch() {
        let Ok(all) = std::env::var("LG_GH") else {
            return;
        };
        for one in all.split(';') {
            let w = parse_run(one.trim()).unwrap();
            let t = Instant::now();
            let end = run_watch(w.repo.as_ref().unwrap(), &w, &|| false);
            println!("{one}\n  -> {end:?}\n  after {:?}", t.elapsed());
        }
    }

    #[test]
    #[ignore = "talks to the web"]
    fn live_get() {
        let Ok(all) = std::env::var("LG_GET") else {
            return;
        };
        for one in all.split(';') {
            let d = parse_get(one.trim()).unwrap();
            println!("{one}\n  -> {:?}", run_download(&d, &|| false));
        }
    }
}

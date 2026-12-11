//! GitHub Actions runs and the files they leave, through GitHub's own `gh`
//! program. It is signed in already (or not: then it says how), so no token
//! passes through Little Guy.

use crate::files;
use serde_json::Value;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// For a question; a download may take longer.
const ASK: Duration = Duration::from_secs(45);
const SAVE: Duration = Duration::from_secs(2 * 3600);
/// Most files marked and counted after a download.
const MAX_FILES: usize = 20_000;
const FIELDS: &str = "databaseId,status,conclusion,displayTitle,workflowName,url";

pub const MISSING: &str = "That needs GitHub's `gh` program, and it isn't installed. Install it with `winget install GitHub.cli`, then run `gh auth login` once.";

/// `owner/repo`, or `host/owner/repo` for a company's own GitHub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repo(String);

impl Repo {
    pub fn parse(text: &str) -> Option<Repo> {
        let parts: Vec<&str> = text.split('/').collect();
        let word = |p: &&str| {
            !p.is_empty()
                && p.len() <= 100
                && !p.starts_with(['-', '.'])
                && p.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        };
        let ok = match parts.len() {
            2 => true,
            3 => parts[0].contains('.'),
            _ => false,
        };
        let name = text.strip_prefix("github.com/").unwrap_or(text);
        (ok && parts.iter().all(word)).then(|| Repo(name.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The site it is on.
    pub fn host(&self) -> &str {
        match self.0.split('/').collect::<Vec<_>>().as_slice() {
            [host, _, _] => host,
            _ => "github.com",
        }
    }

    /// `owner/repo`.
    fn path(&self) -> String {
        let parts: Vec<&str> = self.0.split('/').collect();
        parts[parts.len() - 2..].join("/")
    }

    /// Only the repository's name.
    pub fn name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }
}

/// A GitHub page that says which files are meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Run {
        repo: Repo,
        id: u64,
    },
    Artifact {
        repo: Repo,
        id: u64,
    },
    Release {
        repo: Repo,
        tag: String,
        file: String,
    },
}

/// What `url` is, if it is a page like that.
pub fn parse_link(url: &str) -> Option<Link> {
    let u = crate::web::check(url).ok()?;
    let host = crate::web::site(&u);
    let seg: Vec<String> = u
        .path_segments()?
        .filter(|s| !s.is_empty())
        .map(|s| {
            percent_encoding::percent_decode_str(s)
                .decode_utf8_lossy()
                .into_owned()
        })
        .collect();
    let seg: Vec<&str> = seg.iter().map(String::as_str).collect();
    let repo = |o: &str, r: &str| Repo::parse(&format!("{host}/{o}/{r}"));
    match seg.as_slice() {
        [o, r, "actions", "runs", id, rest @ ..] => {
            let repo = repo(o, r)?;
            if let ["artifacts", a] = rest {
                return Some(Link::Artifact {
                    repo,
                    id: a.parse().ok()?,
                });
            }
            Some(Link::Run {
                repo,
                id: id.parse().ok()?,
            })
        }
        [o, r, "releases", "download", tag, file] if !tag.starts_with('-') => Some(Link::Release {
            repo: repo(o, r)?,
            tag: tag.to_string(),
            file: file.to_string(),
        }),
        _ => None,
    }
}

/// Which run of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Which {
    /// One that is going, or else the last one; of this workflow, if given.
    Latest(Option<String>),
    Run(u64),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub id: u64,
    /// `queued`, `in_progress`, `completed`...
    pub status: String,
    /// Once it has completed: `success`, `failure`, `cancelled`...
    pub conclusion: String,
    pub title: String,
    pub workflow: String,
    pub url: String,
}

impl Run {
    fn parse(v: &Value) -> Option<Run> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Some(Run {
            id: v["databaseId"].as_u64()?,
            status: s("status"),
            conclusion: s("conclusion"),
            title: s("displayTitle"),
            workflow: s("workflowName"),
            url: s("url"),
        })
    }

    pub fn finished(&self) -> bool {
        self.status == "completed"
    }

    pub fn passed(&self) -> bool {
        self.finished() && self.conclusion == "success"
    }
}

/// Whether `gh` is installed.
pub fn installed() -> bool {
    std::env::var_os("PATH").is_some_and(|p| {
        std::env::split_paths(&p).any(|d| d.is_absolute() && d.join("gh.exe").is_file())
    })
}

/// Run `gh`; what it printed.
fn gh(args: &[OsString], limit: Duration, stop: crate::Stop) -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    let mut c = Command::new("gh");
    c.args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        // Its own choice of repository or site would win over ours.
        .env_remove("GH_REPO")
        .env_remove("GH_HOST")
        .env_remove("GH_DEBUG")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    let mut child = c.spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => MISSING.to_string(),
        _ => format!("I couldn't start gh: {e}"),
    })?;
    fn drain(p: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
        std::thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut p) = p {
                let _ = p.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    }
    let out = drain(child.stdout.take());
    let err = drain(child.stderr.take());
    let started = Instant::now();
    let ended = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Ok(s.success()),
            Ok(None) if stop() => break Err(crate::STOPPED.to_string()),
            Ok(None) if started.elapsed() > limit => {
                break Err("GitHub took too long to answer.".to_string())
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => break Err(format!("gh: {e}")),
        }
    };
    if ended.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    match ended? {
        true => Ok(out),
        false => Err(complaint(&err)),
    }
}

/// What `gh` complained about, in a line.
fn complaint(err: &str) -> String {
    let l = err.to_lowercase();
    if l.contains("gh auth login") || l.contains("http 401") {
        return "GitHub's `gh` program isn't signed in. Run `gh auth login` once.".into();
    }
    if l.contains("no valid artifacts") || l.contains("no artifact matches") {
        return "That run has no files to download (its workflow has to upload them as artifacts), or none with that name.".into();
    }
    if l.contains("http 404") || l.contains("could not resolve to a repository") {
        return "GitHub can't find that, or `gh` isn't allowed to see it.".into();
    }
    if l.contains("http 410") || l.contains("expired") {
        return "Those files have expired; GitHub only keeps them for a while.".into();
    }
    let line = err.lines().map(str::trim).find(|l| !l.is_empty());
    let line: String = line.unwrap_or("it failed").chars().take(200).collect();
    format!("GitHub: {line}")
}

fn args(list: &[&str]) -> Vec<OsString> {
    list.iter().map(OsString::from).collect()
}

fn json(text: &str) -> Result<Value, String> {
    serde_json::from_str(text).map_err(|_| "GitHub's answer didn't make sense.".to_string())
}

/// The last runs of `repo`, newest first.
pub fn runs(repo: &Repo, workflow: Option<&str>, stop: crate::Stop) -> Result<Vec<Run>, String> {
    let mut a = args(&["run", "list", "-R", repo.as_str(), "-L", "10"]);
    a.extend(args(&["--json", FIELDS]));
    if let Some(w) = workflow {
        // One argument, so a name can't pass for an option.
        a.push(format!("--workflow={w}").into());
    }
    let v = json(&gh(&a, ASK, stop)?)?;
    let list = v.as_array().map(|l| l.iter().filter_map(Run::parse));
    Ok(list.into_iter().flatten().collect())
}

/// How run `id` is doing.
pub fn status(repo: &Repo, id: u64, stop: crate::Stop) -> Result<Run, String> {
    let id = id.to_string();
    let a = args(&["run", "view", &id, "-R", repo.as_str(), "--json", FIELDS]);
    Run::parse(&json(&gh(&a, ASK, stop)?)?)
        .ok_or_else(|| "GitHub's answer didn't make sense.".to_string())
}

pub fn find(repo: &Repo, which: &Which, stop: crate::Stop) -> Result<Run, String> {
    match which {
        Which::Run(id) => status(repo, *id, stop),
        Which::Latest(w) => {
            let all = runs(repo, w.as_deref(), stop)?;
            let going = all.iter().find(|r| !r.finished());
            going
                .or(all.first())
                .cloned()
                .ok_or_else(|| format!("{} has no runs yet.", repo.as_str()))
        }
    }
}

/// Files saved in a new folder.
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    pub folder: PathBuf,
    /// Their names within it.
    pub files: Vec<String>,
    pub bytes: u64,
}

/// Save the files run `id` left (or those called `name`, where `*` is
/// anything) in a new folder in `downloads`.
pub fn save_run(
    repo: &Repo,
    id: u64,
    name: Option<&str>,
    downloads: &Path,
    stop: crate::Stop,
) -> Result<Saved, String> {
    let run = id.to_string();
    let into = format!("{}-run-{run}", repo.name());
    save(downloads, &into, |dir| {
        let mut a = args(&["run", "download", &run, "-R", repo.as_str(), "--dir"]);
        a.push(dir.into());
        if let Some(n) = name {
            let flag = if n.contains('*') { "pattern" } else { "name" };
            a.push(format!("--{flag}={n}").into());
        }
        gh(&a, SAVE, stop).map(|_| ())
    })
}

/// Save what `link` is about in a new folder in `downloads`.
pub fn save_link(link: &Link, downloads: &Path, stop: crate::Stop) -> Result<Saved, String> {
    match link {
        Link::Run { repo, id } => save_run(repo, *id, None, downloads, stop),
        Link::Artifact { repo, id } => {
            let path = format!("repos/{}/actions/artifacts/{id}", repo.path());
            let a = args(&["api", "--hostname", repo.host(), &path]);
            let v = json(&gh(&a, ASK, stop)?)?;
            match (v["workflow_run"]["id"].as_u64(), v["name"].as_str()) {
                (Some(run), Some(name)) => save_run(repo, run, Some(name), downloads, stop),
                _ => Err("GitHub's answer didn't make sense.".into()),
            }
        }
        Link::Release { repo, tag, file } => {
            let into = format!("{}-{tag}", repo.name());
            save(downloads, &into, |dir| {
                let mut a = args(&["release", "download", tag, "-R", repo.as_str()]);
                a.push(format!("--pattern={file}").into());
                a.push("--dir".into());
                a.push(dir.into());
                gh(&a, SAVE, stop).map(|_| ())
            })
        }
    }
}

fn save(
    downloads: &Path,
    into: &str,
    get: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Saved, String> {
    let name = crate::web::file_name(into).unwrap_or_else(|| "github".into());
    let folder = files::free_name(downloads, &name);
    std::fs::create_dir(&folder)
        .map_err(|e| format!("I can't save in {}: {e}", downloads.display()))?;
    if let Err(e) = get(&folder) {
        // Half of the files would look like all of them. The folder was made
        // above, so it holds nothing else.
        let _ = std::fs::remove_dir_all(&folder);
        return Err(e);
    }
    let mut saved = Saved {
        folder: folder.clone(),
        files: Vec::new(),
        bytes: 0,
    };
    let mut todo = vec![folder.clone()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let Ok(kind) = e.file_type() else { continue };
            let path = e.path();
            if kind.is_dir() {
                todo.push(path);
            } else if kind.is_file() && saved.files.len() < MAX_FILES {
                files::mark_downloaded(&path);
                saved.bytes += e.metadata().map_or(0, |m| m.len());
                let rel = path.strip_prefix(&folder).unwrap_or(&path);
                saved.files.push(rel.display().to_string());
            }
        }
    }
    saved.files.sort();
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories() {
        let p = |s| Repo::parse(s).map(|r| r.0);
        assert_eq!(p("cli/cli").as_deref(), Some("cli/cli"));
        assert_eq!(p("github.com/cli/cli").as_deref(), Some("cli/cli"));
        let own = Repo::parse("git.example.invalid/team/app.js").unwrap();
        assert_eq!(own.host(), "git.example.invalid");
        assert_eq!((own.path().as_str(), own.name()), ("team/app.js", "app.js"));
        assert_eq!(Repo::parse("a/b").unwrap().host(), "github.com");
        for bad in ["cli", "a/b/c", "-R/x", "a/../b", "a b/c", "a/b;c", "a/", ""] {
            assert_eq!(p(bad), None, "{bad}");
        }
    }

    #[test]
    fn links() {
        let repo = Repo::parse("o/r").unwrap();
        let l = |s: &str| parse_link(&format!("https://github.com/o/r/{s}"));
        let run = Some(Link::Run {
            repo: repo.clone(),
            id: 12,
        });
        assert_eq!(l("actions/runs/12"), run);
        assert_eq!(l("actions/runs/12/job/99?pr=3"), run);
        assert_eq!(
            l("actions/runs/12/artifacts/34"),
            Some(Link::Artifact {
                repo: repo.clone(),
                id: 34
            })
        );
        assert_eq!(
            l("releases/download/v1.0/a%20b.zip"),
            Some(Link::Release {
                repo,
                tag: "v1.0".into(),
                file: "a b.zip".into()
            })
        );
        assert_eq!(l("actions"), None);
        assert_eq!(l("actions/runs/x"), None);
        assert_eq!(parse_link("http://github.com/o/r/actions/runs/1"), None);
        let own = parse_link("https://git.example.invalid/o/r/actions/runs/1");
        assert!(
            matches!(own, Some(Link::Run { repo, .. }) if repo.host() == "git.example.invalid")
        );
    }

    #[test]
    fn complaints_read_well() {
        let c = complaint;
        assert!(
            c("To get started with GitHub CLI, please run:  gh auth login").contains("signed in")
        );
        assert!(c("no valid artifacts found to download").contains("no files"));
        assert!(c("HTTP 404: Not Found").contains("can't find"));
        assert_eq!(c("\n  odd thing \nmore"), "GitHub: odd thing");
    }

    #[test]
    fn a_failed_download_leaves_nothing() {
        let d = std::env::temp_dir().join(format!("lg-gh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let put = |dir: &Path| {
            std::fs::create_dir_all(dir.join("art")).unwrap();
            std::fs::write(dir.join("art/a.txt"), "abc").unwrap();
            Ok(())
        };
        let r = save(&d, "app-run-1", |dir| put(dir).and(Err("no".into())));
        assert_eq!(r, Err("no".to_string()));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0);
        for name in ["app-run-1", "app-run-1 (2)"] {
            let s = save(&d, "app-run-1", put).unwrap();
            assert_eq!((s.folder, s.bytes), (d.join(name), 3));
            assert_eq!(s.files, ["art\\a.txt"]);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}

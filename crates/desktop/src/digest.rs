//! Today's git commits for `/digest`, from the folders in `[digest]`: each
//! folder is a repository or holds repositories one level down. `git log`
//! runs read-only in each (no window, pager and fsmonitor off), all at once,
//! and anything still running after a few seconds is stopped.

use littleguy_work::digest::RepoLog;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Most repositories read for one digest.
pub const MAX_REPOS: usize = 40;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const LIMIT: Duration = Duration::from_secs(8);

fn is_repo(p: &Path) -> bool {
    p.join(".git").exists()
}

/// The repositories in `folders`: each folder itself, or its direct
/// subfolders that are repositories. Sorted by name within a folder.
pub fn find_repos(folders: &[PathBuf]) -> (Vec<PathBuf>, Vec<RepoLog>) {
    let mut repos = Vec::new();
    let mut problems = Vec::new();
    for f in folders {
        if is_repo(f) {
            repos.push(f.clone());
            continue;
        }
        match std::fs::read_dir(f) {
            Ok(rd) => {
                let mut found: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir() && is_repo(p))
                    .collect();
                found.sort();
                repos.extend(found);
            }
            Err(e) => problems.push(RepoLog {
                name: f.display().to_string(),
                error: Some(e.kind().to_string()),
                ..Default::default()
            }),
        }
    }
    // A repository, and the folder it is in, may both be listed.
    let mut seen = std::collections::HashSet::new();
    repos.retain(|r| seen.insert(r.canonicalize().unwrap_or_else(|_| r.clone())));
    repos.truncate(MAX_REPOS);
    (repos, problems)
}

fn git() -> Command {
    let mut c = Command::new("git");
    c.args([
        "--no-pager",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "log.showSignature=false",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .creation_flags(CREATE_NO_WINDOW);
    c
}

/// The user's git email (`git config --global user.email`), to list only
/// their own commits.
fn my_email() -> Option<String> {
    let out = git()
        .args(["config", "--global", "user.email"])
        .output()
        .ok()?;
    let e = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!e.is_empty()).then_some(e)
}

fn name_of(p: &Path) -> String {
    p.file_name().map_or_else(
        || p.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Today's commits (since `since`, an ISO time) in the repositories in
/// `folders`, and the folders that could not be read.
pub fn today(folders: &[PathBuf], since: &str) -> Vec<RepoLog> {
    let (repos, mut out) = find_repos(folders);
    if repos.is_empty() {
        return out;
    }
    let author = my_email();
    let mut children: Vec<(PathBuf, Option<Child>)> = repos
        .into_iter()
        .map(|r| {
            let mut c = git();
            c.arg("-C").arg(&r).args([
                "log",
                "--all",
                "--no-merges",
                "--max-count=50",
                // The time it was written stays the same in a rebase.
                "--format=%at%x09%s",
            ]);
            c.arg(format!("--since={since}"));
            if let Some(a) = &author {
                c.arg(format!("--author={a}"));
            }
            let child = c.spawn().ok();
            (r, child)
        })
        .collect();
    let deadline = Instant::now() + LIMIT;
    // The output is small (50 short lines at most), so it fits the pipe
    // while we wait.
    for (repo, child) in &mut children {
        let name = name_of(repo);
        let Some(mut ch) = child.take() else {
            out.push(RepoLog {
                name,
                error: Some("git isn't installed or can't start".into()),
                ..Default::default()
            });
            continue;
        };
        loop {
            match ch.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(15))
                }
                _ => {
                    let _ = ch.kill();
                    break;
                }
            }
        }
        match ch.wait_with_output() {
            Ok(o) if o.status.success() => {
                let (ids, commits) = String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .filter_map(|l| l.trim().split_once('\t'))
                    .map(|(at, subject)| (commit_id(&name, at), subject.to_string()))
                    .unzip();
                out.push(RepoLog {
                    name,
                    commits,
                    ids,
                    error: None,
                });
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr);
                let line = err.lines().next().unwrap_or("git log failed").trim();
                // "does not have any commits yet" is not a problem.
                let error = (!line.contains("does not have any commits")).then(|| {
                    line.trim_start_matches("fatal: ")
                        .chars()
                        .take(120)
                        .collect()
                });
                out.push(RepoLog {
                    name,
                    error,
                    ..Default::default()
                });
            }
            Err(e) => out.push(RepoLog {
                name,
                error: Some(e.to_string()),
                ..Default::default()
            }),
        }
    }
    out
}

/// A commit's id for its XP: a hash, so the rewards tables hold no names.
fn commit_id(repo: &str, written: &str) -> String {
    let h = format!("{repo}\n{written}")
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    format!("{h:016x}")
}

/// What `/digest ...` asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Show,
    Save,
    Folders,
    Add(PathBuf),
    Remove(PathBuf),
}

pub fn parse(rest: &str) -> Result<Request, String> {
    let rest = rest.trim();
    let (verb, arg) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim().trim_matches('"')),
        None => (rest, ""),
    };
    let path = |a: &str| -> Result<PathBuf, String> {
        let p = PathBuf::from(a);
        if a.is_empty() || !p.is_absolute() {
            Err("Give the folder's full path, like `/digest add C:\\code`.".into())
        } else {
            Ok(p)
        }
    };
    match verb.to_ascii_lowercase().as_str() {
        "" | "today" | "show" => Ok(Request::Show),
        "save" => Ok(Request::Save),
        "folders" | "list" => Ok(Request::Folders),
        "add" => path(arg).map(Request::Add),
        "remove" | "rm" => path(arg).map(Request::Remove),
        _ => Err("Try `/digest`, `/digest save`, `/digest folders`, `/digest add <folder>` or `/digest remove <folder>`.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse(""), Ok(Request::Show));
        assert_eq!(parse("save"), Ok(Request::Save));
        assert_eq!(
            parse(r#"add "C:\my code""#),
            Ok(Request::Add(r"C:\my code".into()))
        );
        assert_eq!(
            parse(r"remove C:\code"),
            Ok(Request::Remove(r"C:\code".into()))
        );
        assert!(parse("add code").is_err());
        assert!(parse("bogus").is_err());
    }

    #[test]
    fn reads_todays_commits_from_a_real_repo() {
        let root = std::env::temp_dir().join(format!("lg-digest-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("tool");
        std::fs::create_dir_all(&repo).unwrap();
        let run = |args: &[&str]| git().arg("-C").arg(&repo).args(args).output();
        if run(&["init", "-q"]).is_err() {
            return; // no git on this machine
        }
        // Commit as the user git reports, so the author filter keeps it.
        let email = my_email().unwrap_or_else(|| "someone@example.com".into());
        let out = run(&[
            "-c",
            "user.name=Test",
            "-c",
            &format!("user.email={email}"),
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "Hello from the digest test",
        ])
        .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let logs = today(std::slice::from_ref(&root), "midnight");
        assert_eq!(logs.len(), 1, "{logs:?}");
        assert_eq!(logs[0].name, "tool");
        assert_eq!(
            logs[0].commits,
            vec!["Hello from the digest test".to_string()]
        );
        assert_eq!(logs[0].ids.len(), 1);
        assert_eq!(logs, today(std::slice::from_ref(&root), "midnight"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_repos_one_level_down() {
        let root = std::env::temp_dir().join(format!("lg-digest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["b-repo/.git", "a-repo/.git", "plain/sub"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let (repos, problems) = find_repos(&[root.clone(), root.join("missing")]);
        assert_eq!(repos, vec![root.join("a-repo"), root.join("b-repo")]);
        assert_eq!(problems.len(), 1);
        // Listed itself, and in its folder.
        let (repos, _) = find_repos(&[root.join("b-repo"), root.clone()]);
        assert_eq!(repos, vec![root.join("b-repo"), root.join("a-repo")]);
        let (repos, _) = find_repos(&[root.join("a-repo")]);
        assert_eq!(repos, vec![root.join("a-repo")]);
        let _ = std::fs::remove_dir_all(&root);
    }
}

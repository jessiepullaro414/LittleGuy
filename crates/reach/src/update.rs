//! Little Guy's own updates, from the GitHub Releases of its repository.
//!
//! [`latest`] reads the newest release (drafts and pre-releases are never
//! offered), [`download`] saves its installer and checks it against the
//! SHA-256 that GitHub lists for it. A release without that digest, or an
//! installer from anywhere but the repository's own release downloads, is
//! refused: nothing is run that wasn't checked.

use crate::web;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use url::Url;

/// The repository whose releases are Little Guy's.
pub const REPO: &str = "jessiepullaro414/LittleGuy";
/// What the installer's file name starts and ends with.
const PREFIX: &str = "LittleGuy-Setup-";
const SUFFIX: &str = ".exe";
/// An installer is a few MB; anything this big isn't ours.
const MAX_SIZE: u64 = 256 * 1024 * 1024;

/// A version as `major.minor.patch`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version(pub u64, pub u64, pub u64);

impl Version {
    /// `1.2.3` or `v1.2.3`. A pre-release (`1.2.3-beta`) or anything else is
    /// not a version here.
    pub fn parse(text: &str) -> Option<Version> {
        let t = text.trim();
        let t = t.strip_prefix(['v', 'V']).unwrap_or(t);
        let mut parts = t.split('.');
        let mut num = || -> Option<u64> {
            let p = parts.next()?;
            if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            p.parse().ok()
        };
        let v = Version(num()?, num()?, num()?);
        parts.next().is_none().then_some(v)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0, self.1, self.2)
    }
}

/// A release that has an installer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    /// The installer's file name.
    pub name: String,
    pub url: String,
    pub size: u64,
    /// Lowercase hex SHA-256 of the installer.
    pub sha256: String,
    /// The release's page, for what's new.
    pub page: String,
}

/// The API's answer for a release, as far as it matters here.
pub fn parse_release(json: &str, repo: &str) -> Result<Release, String> {
    let bad = |why: &str| Err(format!("The release information {why}."));
    let v: serde_json::Value = match serde_json::from_str(json) {
        Ok(v) => v,
        Err(_) => return bad("isn't readable"),
    };
    if v["draft"].as_bool() == Some(true) || v["prerelease"].as_bool() == Some(true) {
        return bad("is for a test version");
    }
    let tag = v["tag_name"].as_str().unwrap_or_default();
    let Some(version) = Version::parse(tag) else {
        return bad("has no version number");
    };
    let page = v["html_url"].as_str().unwrap_or_default().to_string();
    let want = format!("{PREFIX}{version}{SUFFIX}");
    let assets = v["assets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(a) = assets.iter().find(|a| a["name"].as_str() == Some(&want)) else {
        return bad(&format!("has no {want}"));
    };
    let url = a["browser_download_url"].as_str().unwrap_or_default();
    let ours = format!("https://github.com/{repo}/releases/download/");
    if !url.starts_with(&ours) {
        return bad("points somewhere other than the release itself");
    }
    let size = a["size"].as_u64().unwrap_or(0);
    if size == 0 || size > MAX_SIZE {
        return bad("gives the installer a size that can't be right");
    }
    let digest = a["digest"].as_str().unwrap_or_default();
    let sha256 = digest.strip_prefix("sha256:").unwrap_or_default();
    let hex = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex {
        return bad("doesn't say what the installer should be (no SHA-256), so I won't use it");
    }
    Ok(Release {
        version,
        name: want,
        url: url.to_string(),
        size,
        sha256: sha256.to_ascii_lowercase(),
        page,
    })
}

/// The newest release of `repo`.
pub fn latest(repo: &str, stop: crate::Stop) -> Result<Release, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    latest_at(&url, repo, stop, false)
}

fn latest_at(url: &str, repo: &str, stop: crate::Stop, testing: bool) -> Result<Release, String> {
    let url = Url::parse(url).map_err(|e| e.to_string())?;
    match web::fetch_with(&url, stop, testing) {
        Ok(page) => parse_release(&page.text, repo),
        Err(web::WebError::Status(404)) => Err("There are no releases yet.".into()),
        Err(web::WebError::Status(403 | 429)) => {
            Err("GitHub says to slow down. I'll look again later.".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Lowercase hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let mut s = String::with_capacity(64);
    for b in h.finalize().iter() {
        let _ = write!(s, "{b:02x}");
    }
    Ok(s)
}

/// Save `release`'s installer in `dir` and check it. Returns where it is.
/// A file that doesn't match is deleted.
pub fn download(release: &Release, dir: &Path, stop: crate::Stop) -> Result<PathBuf, String> {
    download_with(release, dir, stop, false)
}

fn download_with(
    release: &Release,
    dir: &Path,
    stop: crate::Stop,
    testing: bool,
) -> Result<PathBuf, String> {
    let url = Url::parse(&release.url).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| format!("I can't make {}: {e}", dir.display()))?;
    let at = dir.join(&release.name);
    // Already here and whole: from a try that was stopped before it ran.
    if sha256_file(&at).is_ok_and(|h| h == release.sha256) {
        return Ok(at);
    }
    let _ = std::fs::remove_file(&at);
    let saved = web::download_with(&url, dir, stop, testing).map_err(|e| e.to_string())?;
    let checked = (|| {
        if saved.bytes != release.size {
            return Err("The installer came down the wrong size, so I deleted it.".to_string());
        }
        let got = sha256_file(&saved.path).map_err(|e| e.to_string())?;
        if got != release.sha256 {
            return Err(
                "The installer isn't the one the release lists (its SHA-256 differs), so I deleted it."
                    .into(),
            );
        }
        std::fs::rename(&saved.path, &at).map_err(|e| e.to_string())?;
        // Checked against the release, so Windows needn't ask about it again.
        let mut zone = at.as_os_str().to_owned();
        zone.push(":Zone.Identifier");
        let _ = std::fs::remove_file(PathBuf::from(zone));
        Ok(at.clone())
    })();
    if checked.is_err() {
        let _ = std::fs::remove_file(&saved.path);
    }
    checked
}

/// Installers left from earlier updates, other than `keep`.
pub fn clean(dir: &Path, keep: Option<&Path>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        let ours = name.starts_with(PREFIX) || name.starts_with("download-");
        if ours && Some(p.as_path()) != keep {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn release_json(tag: &str, name: &str, url: &str, size: usize, digest: &str) -> String {
        serde_json::json!({
            "tag_name": tag,
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/o/r/releases/tag/v0.2.0",
            "assets": [
                {"name": "notes.txt", "browser_download_url": "https://github.com/o/r/releases/download/v0.2.0/notes.txt", "size": 3, "digest": null},
                {"name": name, "browser_download_url": url, "size": size, "digest": digest}
            ]
        })
        .to_string()
    }

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .fold(String::new(), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
    }

    #[test]
    fn versions() {
        assert_eq!(Version::parse("v0.2.10"), Some(Version(0, 2, 10)));
        assert_eq!(Version::parse("1.0.0"), Some(Version(1, 0, 0)));
        assert!(Version::parse("0.2.10") > Version::parse("0.2.9"));
        assert!(Version::parse("1.0.0") > Version::parse("0.99.99"));
        for no in [
            "",
            "v",
            "1.2",
            "1.2.3.4",
            "1.2.3-beta",
            "1.x.3",
            "-1.2.3",
            "1..3",
        ] {
            assert_eq!(Version::parse(no), None, "{no}");
        }
        assert_eq!(Version(0, 2, 0).to_string(), "0.2.0");
    }

    #[test]
    fn reads_a_release() {
        let url = "https://github.com/o/r/releases/download/v0.2.0/LittleGuy-Setup-0.2.0.exe";
        let d = format!("sha256:{}", "AB".repeat(32));
        let r = parse_release(
            &release_json("v0.2.0", "LittleGuy-Setup-0.2.0.exe", url, 10, &d),
            "o/r",
        )
        .unwrap();
        assert_eq!(r.version, Version(0, 2, 0));
        assert_eq!(r.sha256, "ab".repeat(32));
        assert_eq!(r.url, url);
        // Not from the release's own downloads.
        let away = "https://example.com/LittleGuy-Setup-0.2.0.exe";
        let j = release_json("v0.2.0", "LittleGuy-Setup-0.2.0.exe", away, 10, &d);
        assert!(parse_release(&j, "o/r").is_err());
        // Another repository's.
        let j = release_json("v0.2.0", "LittleGuy-Setup-0.2.0.exe", url, 10, &d);
        assert!(parse_release(&j, "o/other").is_err());
        // No digest, a bad one, no size, a name that doesn't match the tag.
        for (name, size, digest) in [
            ("LittleGuy-Setup-0.2.0.exe", 10, ""),
            ("LittleGuy-Setup-0.2.0.exe", 10, "sha256:xyz"),
            ("LittleGuy-Setup-0.2.0.exe", 0, d.as_str()),
            ("LittleGuy-Setup-0.1.0.exe", 10, d.as_str()),
        ] {
            let j = release_json("v0.2.0", name, url, size, digest);
            assert!(parse_release(&j, "o/r").is_err(), "{name} {size} {digest}");
        }
        let mut pre: serde_json::Value = serde_json::from_str(&release_json(
            "v0.2.0",
            "LittleGuy-Setup-0.2.0.exe",
            url,
            10,
            &d,
        ))
        .unwrap();
        pre["prerelease"] = true.into();
        assert!(parse_release(&pre.to_string(), "o/r").is_err());
        assert!(parse_release("not json", "o/r").is_err());
    }

    fn serve(body: &'static [u8]) -> String {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                let (status, body): (&str, &[u8]) = match path.as_str() {
                    "/setup.exe" => ("200 OK", body),
                    _ => ("404 Not Found", b""),
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                let _ = s.write_all(body);
            }
        });
        at
    }

    #[test]
    fn downloads_and_checks() {
        const BODY: &[u8] = b"pretend installer";
        let at = serve(BODY);
        let dir = std::env::temp_dir().join(format!("lg-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let good = Release {
            version: Version(0, 2, 0),
            name: "LittleGuy-Setup-0.2.0.exe".into(),
            url: format!("{at}/setup.exe"),
            size: BODY.len() as u64,
            sha256: hex(BODY),
            page: String::new(),
        };
        let got = download_with(&good, &dir, &|| false, true).unwrap();
        assert_eq!(got, dir.join("LittleGuy-Setup-0.2.0.exe"));
        assert_eq!(std::fs::read(&got).unwrap(), BODY);
        // Again: it's already here.
        assert_eq!(download_with(&good, &dir, &|| false, true).unwrap(), got);

        let wrong = Release {
            sha256: "0".repeat(64),
            ..good.clone()
        };
        std::fs::remove_file(&got).unwrap();
        let e = download_with(&wrong, &dir, &|| false, true).unwrap_err();
        assert!(e.contains("SHA-256"), "{e}");
        let short = Release {
            size: 3,
            ..good.clone()
        };
        assert!(download_with(&short, &dir, &|| false, true).is_err());
        // Nothing unchecked is left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);

        let missing = Release {
            url: format!("{at}/gone.exe"),
            ..good.clone()
        };
        assert!(download_with(&missing, &dir, &|| false, true).is_err());

        download_with(&good, &dir, &|| false, true).unwrap();
        std::fs::write(dir.join("LittleGuy-Setup-0.1.0.exe"), b"old").unwrap();
        std::fs::write(dir.join("keep.txt"), b"theirs").unwrap();
        clean(&dir, Some(&got));
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["LittleGuy-Setup-0.2.0.exe", "keep.txt"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn asks_for_the_latest() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        let url = "https://github.com/o/r/releases/download/v0.3.1/LittleGuy-Setup-0.3.1.exe";
        let json = release_json(
            "v0.3.1",
            "LittleGuy-Setup-0.3.1.exe",
            url,
            5,
            &format!("sha256:{}", "1".repeat(64)),
        );
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let mut b = [0u8; 4096];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let (status, body) = match head.split(' ').nth(1) {
                    Some("/latest") => ("200 OK", json.clone()),
                    _ => ("404 Not Found", String::new()),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        let r = latest_at(&format!("{at}/latest"), "o/r", &|| false, true).unwrap();
        assert_eq!(r.version, Version(0, 3, 1));
        let e = latest_at(&format!("{at}/none"), "o/r", &|| false, true).unwrap_err();
        assert_eq!(e, "There are no releases yet.");
    }
}

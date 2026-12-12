//! Updates (docs/updates.md): once a day, a look at the project's newest
//! GitHub release; `/update` or the tray menu installs it. The installer is
//! checked against the SHA-256 the release lists before it is run, and it is
//! run only after this copy has closed.

use littleguy_core::AppPaths;
use littleguy_reach::update::{self, Release, Version};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

/// When it was last looked for (ms), the version last said to be out, and
/// the one the user skipped.
pub const CHECKED: &str = "update_checked";
pub const TOLD: &str = "update_told";
pub const SKIP: &str = "update_skip";
/// How long between looks.
pub const EVERY: Duration = Duration::from_secs(20 * 60 * 60);

/// The installer to run once the app has closed.
static PENDING: Mutex<Option<PathBuf>> = Mutex::new(None);

/// This build's version.
pub fn current() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version(0, 0, 0))
}

/// Where installers are saved.
pub fn dir(paths: &AppPaths) -> PathBuf {
    paths.root.join("updates")
}

/// What `/update` asks.
#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    Check,
    Install,
    Skip,
    On,
    Off,
}

pub fn parse(rest: &str) -> Result<Ask, String> {
    Ok(match rest.trim().to_ascii_lowercase().as_str() {
        "" | "check" => Ask::Check,
        "install" | "now" => Ask::Install,
        "skip" => Ask::Skip,
        "on" => Ask::On,
        "off" => Ask::Off,
        _ => {
            return Err(
                "Try `/update` (look now), `/update install`, `/update skip`, or `/update on` and `/update off`."
                    .into(),
            )
        }
    })
}

/// What the update thread did.
pub enum Done {
    /// The newest release, looked for because `asked` (or once a day), and
    /// whether to install it once found.
    Checked {
        found: Result<Release, String>,
        asked: bool,
        install: bool,
    },
    Downloaded(Result<(Release, PathBuf), String>),
}

/// Look for the newest release.
pub fn check() -> Result<Release, String> {
    update::latest(update::REPO, &|| false)
}

/// Save `r`'s installer and check it.
pub fn fetch(r: &Release, paths: &AppPaths) -> Result<PathBuf, String> {
    let dir = dir(paths);
    let got = update::download(r, &dir, &|| false)?;
    update::clean(&dir, Some(&got));
    Ok(got)
}

/// Installers from earlier updates, once they have done their work.
pub fn tidy(paths: &AppPaths) {
    update::clean(&dir(paths), None);
}

/// What is said when `r` is out.
pub fn out(r: &Release) -> String {
    let mut s = format!(
        "**Little Guy {} is out** (you have {}). `/update install` installs it, and I'll be back in a moment.",
        r.version,
        current()
    );
    if r.page.starts_with("https://github.com/") {
        s.push_str(&format!(" [What's new]({})", r.page));
    }
    s.push_str(" · `/update skip` skips this one.");
    s
}

/// Run `installer` once the app has closed (see [`launch_pending`]).
pub fn install_after_exit(installer: &Path) {
    *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(installer.to_path_buf());
}

/// The installer to run, if one is waiting.
pub fn take_pending() -> Option<PathBuf> {
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// Start `installer` quietly. It shows its progress, replaces this copy and
/// starts the new one. Call it only once this copy has let go of its
/// single-instance mutex.
pub fn launch(installer: &Path) {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let file = HSTRING::from(installer.as_os_str());
    let args = HSTRING::from("/SILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS");
    let r = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(file.as_ptr()),
            PCWSTR(args.as_ptr()),
            None,
            SW_SHOWNORMAL,
        )
    };
    if (r.0 as isize) <= 32 {
        tracing::warn!(code = r.0 as isize, "could not start the installer");
    } else {
        tracing::info!(file = %installer.display(), "installer started");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks() {
        assert_eq!(parse("").unwrap(), Ask::Check);
        assert_eq!(parse(" Install ").unwrap(), Ask::Install);
        assert_eq!(parse("skip").unwrap(), Ask::Skip);
        assert_eq!(parse("off").unwrap(), Ask::Off);
        assert!(parse("please").is_err());
    }

    #[test]
    fn says_what_is_out() {
        let r = Release {
            version: Version(9, 0, 0),
            name: "LittleGuy-Setup-9.0.0.exe".into(),
            url: String::new(),
            size: 1,
            sha256: String::new(),
            page: "https://github.com/o/r/releases/tag/v9.0.0".into(),
        };
        let s = out(&r);
        assert!(s.contains("9.0.0") && s.contains("What's new"), "{s}");
        let elsewhere = Release {
            page: "https://example.com".into(),
            ..r
        };
        assert!(!out(&elsewhere).contains("What's new"));
        assert!(current() >= Version(0, 1, 0));
    }

    #[test]
    fn waits_for_exit() {
        assert_eq!(take_pending(), None);
        install_after_exit(Path::new("C:\\x\\setup.exe"));
        assert_eq!(take_pending(), Some(PathBuf::from("C:\\x\\setup.exe")));
        assert_eq!(take_pending(), None);
    }
}

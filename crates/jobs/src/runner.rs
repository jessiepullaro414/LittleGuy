//! Running an approved script: PowerShell or Python, in a Windows Job
//! Object, with a controlled working directory and environment, capped
//! output, a time limit and cancellation.
//!
//! This is NOT a sandbox. A script runs as the user, with the user's
//! files, network and credentials, and can do anything the user can,
//! including going around every check the app makes on its own tools.
//! That is why the runner only accepts an [`ApprovedScript`]: the user
//! reviewed and approved that exact body. What the runner does guarantee:
//!
//! - explicit program path and argument array, never a shell string;
//! - the working directory is inside one of the caller's approved
//!   directories (after resolving links);
//! - the environment is cleared and only allowlisted variables are copied
//!   (so secrets in the app's environment, or an inherited
//!   `PSExecutionPolicyPreference`, do not leak in);
//! - `CREATE_NO_WINDOW`, created suspended and put in a Job Object with
//!   `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` before it runs a single
//!   instruction, so the whole process tree ends on timeout, cancel, when
//!   the script exits, or when the [`RunningScript`] is dropped;
//! - never elevated: no `runas`, and a refusal if the app itself runs
//!   elevated (the script would inherit it);
//! - PowerShell's execution policy is respected (`-ExecutionPolicy` is never
//!   passed); a block is reported in [`ScriptOutput::blocked_by_policy`];
//! - stdout and stderr are each capped (64 KiB by default) and decoded as
//!   UTF-8, lossily.

use crate::scripts::ApprovedScript;
use littleguy_store::ScriptLanguage;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Default cap on each of stdout and stderr.
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 64 * 1024;
/// Default time limit.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(60);

/// Environment variables copied into a script's environment by default.
/// Everything else (tokens, keys, proxies, PowerShell overrides) is left
/// out.
pub const DEFAULT_ENV_ALLOWLIST: &[&str] = &[
    "SystemRoot",
    "windir",
    "SystemDrive",
    "ComSpec",
    "PATH",
    "PATHEXT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "APPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "OS",
];

/// A cancellation flag shared between the UI and the thread waiting on a
/// script. Cheap to clone.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    /// A token that is not cancelled.
    pub fn new() -> Self {
        Self::default()
    }

    /// Ask the run to stop; its process tree is killed within ~50 ms.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    /// Was [`CancelToken::cancel`] called?
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// How to run a script.
#[derive(Debug, Clone)]
pub struct RunConfig {
    /// Working directory; must be inside one of `approved_dirs`.
    pub cwd: PathBuf,
    /// Directories the user approved for scripts (and their subfolders).
    pub approved_dirs: Vec<PathBuf>,
    /// Arguments after the script path.
    pub args: Vec<String>,
    /// Time limit.
    pub timeout: Duration,
    /// Cap on each of stdout and stderr, in bytes.
    pub max_output_bytes: usize,
    /// Variables copied from the app's environment (case-insensitive on
    /// Windows). Defaults to [`DEFAULT_ENV_ALLOWLIST`].
    pub env_allowlist: Vec<String>,
    /// Variables set explicitly, after the allowlist.
    pub env_set: Vec<(String, String)>,
    /// Python interpreter; `None` finds `py.exe`, then `python.exe`, on
    /// PATH.
    pub python: Option<PathBuf>,
}

impl RunConfig {
    /// Defaults: no arguments, 60 s, 64 KiB per stream, the default
    /// environment allowlist, Python from PATH.
    pub fn new(cwd: impl Into<PathBuf>, approved_dirs: Vec<PathBuf>) -> Self {
        Self {
            cwd: cwd.into(),
            approved_dirs,
            args: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            env_allowlist: DEFAULT_ENV_ALLOWLIST
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            env_set: Vec::new(),
            python: None,
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptEnd {
    /// The script's process exited with this code.
    Exited(i64),
    /// Killed at the time limit.
    TimedOut,
    /// Killed by [`CancelToken::cancel`].
    Cancelled,
}

/// What a finished run produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutput {
    /// How it ended.
    pub end: ScriptEnd,
    /// Captured stdout (lossy UTF-8, capped).
    pub stdout: String,
    /// Captured stderr (lossy UTF-8, capped).
    pub stderr: String,
    /// stdout went over the cap; the rest was read and dropped.
    pub stdout_truncated: bool,
    /// stderr went over the cap.
    pub stderr_truncated: bool,
    /// Wall-clock time.
    pub duration: Duration,
    /// PowerShell's execution policy refused to run the script file.
    pub blocked_by_policy: bool,
}

impl ScriptOutput {
    /// Exit code 0.
    pub fn succeeded(&self) -> bool {
        self.end == ScriptEnd::Exited(0)
    }

    /// One line for the user: "Exit code 0 in 1.2 s" or why it stopped.
    pub fn headline(&self) -> String {
        let secs = self.duration.as_secs_f64();
        if self.blocked_by_policy {
            return "PowerShell's execution policy blocked this script. Little Guy doesn't \
                    bypass it: ask whoever manages this PC, or, if you're allowed to, set a \
                    policy such as RemoteSigned for your account."
                .into();
        }
        match self.end {
            ScriptEnd::Exited(c) => format!("Exit code {c} after {secs:.1} s."),
            ScriptEnd::TimedOut => {
                format!("Stopped at the time limit ({secs:.0} s); its processes were ended.")
            }
            ScriptEnd::Cancelled => "Cancelled; its processes were ended.".into(),
        }
    }
}

/// Why a script could not start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunError {
    /// No approved directories were given.
    NoApprovedDirs,
    /// The working directory does not exist or is not a folder.
    BadCwd(String),
    /// The working directory is outside every approved directory.
    CwdNotApproved(String),
    /// No interpreter found (or the given one does not exist).
    InterpreterNotFound(String),
    /// The app is running elevated; scripts would inherit it.
    Elevated,
    /// Writing the temporary script file failed.
    TempFile(String),
    /// The process could not be created.
    Spawn(String),
    /// The Job Object could not be created or applied; nothing ran.
    JobObject(String),
    /// Not supported on this OS.
    Unsupported,
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RunError::NoApprovedDirs => {
                f.write_str("No folders are approved for scripts yet; add one in Settings.")
            }
            RunError::BadCwd(p) => write!(f, "The working folder {p} doesn't exist."),
            RunError::CwdNotApproved(p) => write!(
                f,
                "The working folder {p} isn't inside a folder approved for scripts."
            ),
            RunError::InterpreterNotFound(m) => f.write_str(m),
            RunError::Elevated => f.write_str(
                "Little Guy is running as administrator, so it won't run scripts (they would \
                 run as administrator too). Start it normally.",
            ),
            RunError::TempFile(e) => {
                write!(f, "Couldn't write the script to a temporary file: {e}")
            }
            RunError::Spawn(e) => write!(f, "Couldn't start the script: {e}"),
            RunError::JobObject(e) => write!(
                f,
                "Couldn't put the script in a Job Object, so it was not run: {e}"
            ),
            RunError::Unsupported => f.write_str("Scripts only run on Windows."),
        }
    }
}

impl std::error::Error for RunError {}

/// Strip `\\?\` from a canonical path when it has a plain equivalent, so
/// tools that dislike verbatim paths (and CreateProcess's working
/// directory) get the ordinary form.
fn plain_path(p: &Path) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        if rest.as_bytes().get(1) == Some(&b':') {
            PathBuf::from(rest)
        } else {
            p.to_path_buf()
        }
    } else {
        p.to_path_buf()
    }
}

/// Resolve `cwd` and check it is inside an approved directory. Links and
/// `..` are resolved first, so they cannot lead outside.
pub fn check_cwd(cwd: &Path, approved_dirs: &[PathBuf]) -> Result<PathBuf, RunError> {
    if approved_dirs.is_empty() {
        return Err(RunError::NoApprovedDirs);
    }
    let shown = cwd.display().to_string();
    let real = std::fs::canonicalize(cwd).map_err(|_| RunError::BadCwd(shown.clone()))?;
    if !real.is_dir() {
        return Err(RunError::BadCwd(shown));
    }
    let real_plain = plain_path(&real);
    let inside = approved_dirs.iter().any(|d| {
        std::fs::canonicalize(d)
            .map(|d| real_plain.starts_with(plain_path(&d)))
            .unwrap_or(false)
    });
    if inside {
        Ok(real_plain)
    } else {
        Err(RunError::CwdNotApproved(shown))
    }
}

fn policy_blocked(language: ScriptLanguage, stderr: &str) -> bool {
    language == ScriptLanguage::PowerShell
        && (stderr.contains("about_Execution_Policies")
            || stderr.contains("running scripts is disabled")
            || stderr.contains("is not digitally signed"))
}

/// Run an approved script to completion (blocking). Run it off the UI
/// thread. The token is only obtainable from the store, through
/// [`ApprovedScript::load`].
pub fn run_script(
    script: &ApprovedScript,
    cfg: &RunConfig,
    cancel: &CancelToken,
) -> Result<ScriptOutput, RunError> {
    spawn_script(script, cfg)?.wait(cancel)
}

#[cfg(windows)]
pub use imp::{
    find_python, is_elevated, pid_is_running, powershell_path, spawn_script, RunningScript,
};

#[cfg(not(windows))]
pub use stub::{
    find_python, is_elevated, pid_is_running, powershell_path, spawn_script, RunningScript,
};

#[cfg(windows)]
mod imp {
    use super::{
        check_cwd, policy_blocked, CancelToken, RunConfig, RunError, ScriptEnd, ScriptOutput,
    };
    use crate::scripts::ApprovedScript;
    use littleguy_store::ScriptLanguage;
    use std::ffi::c_void;
    use std::io::{Read, Write};
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Security::{
        GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY,
    };
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows::Win32::System::SystemInformation::GetSystemDirectoryW;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, OpenThread, ResumeThread,
        WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, PROCESS_QUERY_LIMITED_INFORMATION,
        PROCESS_SYNCHRONIZE, THREAD_SUSPEND_RESUME,
    };

    /// Exit code given to processes the runner kills.
    const KILLED_EXIT_CODE: u32 = 0xC000_013A; // STATUS_CONTROL_C_EXIT

    /// A Job Object whose processes all die when it is closed.
    struct JobObject(HANDLE);

    // SAFETY: a job handle is a kernel handle usable from any thread.
    unsafe impl Send for JobObject {}

    impl JobObject {
        fn new() -> Result<Self, RunError> {
            // SAFETY: plain Win32 calls with valid arguments; the handle is
            // owned by the returned value and closed in Drop.
            unsafe {
                let h = CreateJobObjectW(None, PCWSTR::null())
                    .map_err(|e| RunError::JobObject(e.to_string()))?;
                let job = JobObject(h);
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
                    | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
                SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    std::ptr::from_ref(&info).cast::<c_void>(),
                    u32::try_from(std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                        .unwrap_or(0),
                )
                .map_err(|e| RunError::JobObject(e.to_string()))?;
                Ok(job)
            }
        }

        fn assign(&self, process: HANDLE) -> Result<(), RunError> {
            // SAFETY: both handles are valid for the duration of the call.
            unsafe { AssignProcessToJobObject(self.0, process) }
                .map_err(|e| RunError::JobObject(e.to_string()))
        }

        fn terminate(&self) {
            // SAFETY: valid job handle; failure (already empty) is fine.
            let _ = unsafe { TerminateJobObject(self.0, KILLED_EXIT_CODE) };
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            // SAFETY: we own the handle. Closing the last handle kills every
            // process still in the job (KILL_ON_JOB_CLOSE).
            let _ = unsafe { CloseHandle(self.0) };
        }
    }

    /// Whether this program runs as an administrator (then no script does).
    pub fn is_elevated() -> bool {
        // SAFETY: querying our own token; the token handle is closed below.
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let mut elev = TOKEN_ELEVATION::default();
            let mut len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(std::ptr::from_mut(&mut elev).cast::<c_void>()),
                u32::try_from(std::mem::size_of::<TOKEN_ELEVATION>()).unwrap_or(0),
                &mut len,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elev.TokenIsElevated != 0
        }
    }

    /// Resume every thread of a process created suspended (it has one).
    fn resume_process(pid: u32) -> Result<(), String> {
        // SAFETY: snapshot and thread handles are closed before returning.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0).map_err(|e| e.to_string())?;
            let mut te = THREADENTRY32 {
                dwSize: u32::try_from(std::mem::size_of::<THREADENTRY32>()).unwrap_or(0),
                ..THREADENTRY32::default()
            };
            let mut resumed = 0;
            let mut more = Thread32First(snap, &mut te).is_ok();
            while more {
                if te.th32OwnerProcessID == pid {
                    if let Ok(h) = OpenThread(THREAD_SUSPEND_RESUME, false, te.th32ThreadID) {
                        if ResumeThread(h) != u32::MAX {
                            resumed += 1;
                        }
                        let _ = CloseHandle(h);
                    }
                }
                more = Thread32Next(snap, &mut te).is_ok();
            }
            let _ = CloseHandle(snap);
            if resumed == 0 {
                Err("could not resume the script's process".into())
            } else {
                Ok(())
            }
        }
    }

    /// `%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe`, found
    /// through the system directory (not PATH).
    pub fn powershell_path() -> Result<PathBuf, RunError> {
        let mut buf = [0u16; 512];
        // SAFETY: the buffer is valid and its length is passed.
        let n = unsafe { GetSystemDirectoryW(Some(&mut buf)) } as usize;
        if n == 0 || n >= buf.len() {
            return Err(RunError::InterpreterNotFound(
                "Couldn't find the Windows system folder.".into(),
            ));
        }
        let sys = PathBuf::from(String::from_utf16_lossy(&buf[..n]));
        let p = sys.join(r"WindowsPowerShell\v1.0\powershell.exe");
        if p.is_file() {
            Ok(p)
        } else {
            Err(RunError::InterpreterNotFound(
                "Windows PowerShell (powershell.exe) isn't installed.".into(),
            ))
        }
    }

    fn exists(p: &Path) -> bool {
        // App execution aliases (WindowsApps) are reparse points that
        // metadata() cannot follow; symlink_metadata still sees them.
        p.is_file() || std::fs::symlink_metadata(p).is_ok_and(|m| !m.is_dir())
    }

    /// The Python to use: `explicit` if given (it must exist), otherwise
    /// `py.exe`, then `python.exe` on PATH (a `python.exe` outside
    /// `WindowsApps` before the Store alias).
    pub fn find_python(explicit: Option<&Path>) -> Result<PathBuf, RunError> {
        if let Some(p) = explicit {
            return if exists(p) {
                Ok(p.to_path_buf())
            } else {
                Err(RunError::InterpreterNotFound(format!(
                    "The Python interpreter {} doesn't exist.",
                    p.display()
                )))
            };
        }
        let path = std::env::var_os("PATH").unwrap_or_default();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path)
            .filter(|d| d.is_absolute())
            .collect();
        let is_store = |d: &Path| {
            d.to_string_lossy()
                .to_ascii_lowercase()
                .contains(r"\microsoft\windowsapps")
        };
        let candidates = dirs
            .iter()
            .map(|d| d.join("py.exe"))
            .chain(
                dirs.iter()
                    .filter(|d| !is_store(d))
                    .map(|d| d.join("python.exe")),
            )
            .chain(
                dirs.iter()
                    .filter(|d| is_store(d))
                    .map(|d| d.join("python.exe")),
            );
        for c in candidates {
            if exists(&c) {
                return Ok(c);
            }
        }
        Err(RunError::InterpreterNotFound(
            "Python isn't installed (no py.exe or python.exe on PATH). Install it, or set its path in Settings."
                .into(),
        ))
    }

    /// Is a process with this id still running? For tests and diagnostics.
    #[doc(hidden)]
    pub fn pid_is_running(pid: u32) -> bool {
        // SAFETY: the handle is closed before returning.
        unsafe {
            match OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                false,
                pid,
            ) {
                Err(_) => false,
                Ok(h) => {
                    let r = WaitForSingleObject(h, 0);
                    let _ = CloseHandle(h);
                    r == WAIT_TIMEOUT
                }
            }
        }
    }

    type Captured = (Vec<u8>, bool);

    fn reader<R: Read + Send + 'static>(mut r: R, cap: usize) -> mpsc::Receiver<Captured> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut truncated = false;
            let mut chunk = [0u8; 8192];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        let room = cap.saturating_sub(buf.len());
                        if n > room {
                            truncated = true;
                        }
                        buf.extend_from_slice(&chunk[..n.min(room)]);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            let _ = tx.send((buf, truncated));
        });
        rx
    }

    /// A started script. Dropping it ends the whole process tree.
    pub struct RunningScript {
        // Field order is drop order: the job (killing the tree) goes first,
        // then the child handle, then the temporary folder.
        job: JobObject,
        child: Child,
        stdout: mpsc::Receiver<Captured>,
        stderr: mpsc::Receiver<Captured>,
        language: ScriptLanguage,
        started: Instant,
        timeout: Duration,
        _dir: tempfile::TempDir,
    }

    impl std::fmt::Debug for RunningScript {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("RunningScript")
                .field("pid", &self.child.id())
                .finish_non_exhaustive()
        }
    }

    /// Start an approved script and return at once. See the module docs
    /// for what is guaranteed.
    pub fn spawn_script(
        script: &ApprovedScript,
        cfg: &RunConfig,
    ) -> Result<RunningScript, RunError> {
        if is_elevated() {
            return Err(RunError::Elevated);
        }
        let cwd = check_cwd(&cfg.cwd, &cfg.approved_dirs)?;
        let (program, mut args, file_name, bom): (PathBuf, Vec<String>, &str, bool) =
            match script.language() {
                ScriptLanguage::PowerShell => (
                    powershell_path()?,
                    ["-NoLogo", "-NoProfile", "-NonInteractive", "-File"]
                        .map(String::from)
                        .to_vec(),
                    "script.ps1",
                    // Windows PowerShell reads a BOM-less file as ANSI.
                    true,
                ),
                ScriptLanguage::Python => (
                    find_python(cfg.python.as_deref())?,
                    // Isolated (no user site, no PYTHON* variables, script
                    // folder not on sys.path) and UTF-8 mode.
                    ["-I", "-X", "utf8"].map(String::from).to_vec(),
                    "script.py",
                    false,
                ),
            };
        let dir = tempfile::Builder::new()
            .prefix("littleguy-script-")
            .tempdir()
            .map_err(|e| RunError::TempFile(e.to_string()))?;
        let file = dir.path().join(file_name);
        {
            let mut f =
                std::fs::File::create(&file).map_err(|e| RunError::TempFile(e.to_string()))?;
            if bom {
                f.write_all(b"\xEF\xBB\xBF")
                    .map_err(|e| RunError::TempFile(e.to_string()))?;
            }
            f.write_all(script.body().as_bytes())
                .map_err(|e| RunError::TempFile(e.to_string()))?;
        }
        args.push(file.to_string_lossy().into_owned());
        args.extend(cfg.args.iter().cloned());

        let mut cmd = Command::new(&program);
        cmd.args(&args)
            .current_dir(&cwd)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW.0 | CREATE_SUSPENDED.0);
        for key in &cfg.env_allowlist {
            if let Some(v) = std::env::var_os(key) {
                cmd.env(key, v);
            }
        }
        for (k, v) in &cfg.env_set {
            cmd.env(k, v);
        }

        let job = JobObject::new()?;
        let mut child = cmd.spawn().map_err(|e| RunError::Spawn(e.to_string()))?;
        let handle = HANDLE(child.as_raw_handle());
        if let Err(e) = job.assign(handle) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        if let Err(e) = resume_process(child.id()) {
            job.terminate();
            let _ = child.wait();
            return Err(RunError::Spawn(e));
        }
        let cap = cfg.max_output_bytes;
        let stdout = child.stdout.take().map(|o| reader(o, cap));
        let stderr = child.stderr.take().map(|e| reader(e, cap));
        let (Some(stdout), Some(stderr)) = (stdout, stderr) else {
            job.terminate();
            let _ = child.wait();
            return Err(RunError::Spawn("no output pipes".into()));
        };
        tracing::info!(script = script.seq(), pid = child.id(), "script started");
        Ok(RunningScript {
            job,
            child,
            stdout,
            stderr,
            language: script.language(),
            started: Instant::now(),
            timeout: cfg.timeout,
            _dir: dir,
        })
    }

    impl RunningScript {
        /// Process id of the script's interpreter.
        pub fn pid(&self) -> u32 {
            self.child.id()
        }

        /// Wait for the script to end (or time out, or be cancelled), then
        /// end anything it left running and collect its output.
        pub fn wait(mut self, cancel: &CancelToken) -> Result<ScriptOutput, RunError> {
            let deadline = self.started + self.timeout;
            let handle = HANDLE(self.child.as_raw_handle());
            let end = loop {
                // SAFETY: the child handle stays valid while self lives.
                let r = unsafe { WaitForSingleObject(handle, 50) };
                if r == WAIT_OBJECT_0 {
                    let code = self
                        .child
                        .try_wait()
                        .ok()
                        .flatten()
                        .and_then(|s| s.code())
                        .map_or(-1, i64::from);
                    break ScriptEnd::Exited(code);
                }
                if cancel.is_cancelled() {
                    break ScriptEnd::Cancelled;
                }
                if Instant::now() >= deadline {
                    break ScriptEnd::TimedOut;
                }
            };
            // End the whole tree: on timeout and cancel, and anything the
            // script left running after it exited.
            self.job.terminate();
            let _ = self.child.wait();
            let duration = self.started.elapsed();
            let collect = |rx: &mpsc::Receiver<Captured>| {
                rx.recv_timeout(Duration::from_secs(5))
                    .unwrap_or_else(|_| (Vec::new(), true))
            };
            let (out, out_t) = collect(&self.stdout);
            let (err, err_t) = collect(&self.stderr);
            let stdout = String::from_utf8_lossy(&out).into_owned();
            let stderr = String::from_utf8_lossy(&err).into_owned();
            let blocked_by_policy = matches!(end, ScriptEnd::Exited(c) if c != 0)
                && policy_blocked(self.language, &stderr);
            tracing::info!(pid = self.child.id(), ?end, "script ended");
            Ok(ScriptOutput {
                end,
                stdout,
                stderr,
                stdout_truncated: out_t,
                stderr_truncated: err_t,
                duration,
                blocked_by_policy,
            })
        }
    }

    impl Drop for RunningScript {
        fn drop(&mut self) {
            self.job.terminate();
            let _ = self.child.wait();
        }
    }
}

#[cfg(not(windows))]
mod stub {
    use super::{CancelToken, RunConfig, RunError, ScriptOutput};
    use crate::scripts::ApprovedScript;
    use std::path::{Path, PathBuf};

    /// Not available off Windows.
    #[derive(Debug)]
    pub struct RunningScript;

    impl RunningScript {
        /// Not available off Windows.
        pub fn pid(&self) -> u32 {
            0
        }

        /// Not available off Windows.
        pub fn wait(self, _cancel: &CancelToken) -> Result<ScriptOutput, RunError> {
            Err(RunError::Unsupported)
        }
    }

    /// Not available off Windows.
    pub fn spawn_script(_s: &ApprovedScript, _c: &RunConfig) -> Result<RunningScript, RunError> {
        Err(RunError::Unsupported)
    }

    /// Not available off Windows.
    pub fn powershell_path() -> Result<PathBuf, RunError> {
        Err(RunError::Unsupported)
    }

    /// Not available off Windows.
    pub fn find_python(_explicit: Option<&Path>) -> Result<PathBuf, RunError> {
        Err(RunError::Unsupported)
    }

    /// Not available off Windows.
    #[doc(hidden)]
    pub fn is_elevated() -> bool {
        false
    }

    pub fn pid_is_running(_pid: u32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verbatim_paths_are_made_plain() {
        assert_eq!(
            plain_path(Path::new(r"\\?\C:\x\y")),
            PathBuf::from(r"C:\x\y")
        );
        assert_eq!(
            plain_path(Path::new(r"\\?\UNC\srv\share\x")),
            PathBuf::from(r"\\srv\share\x")
        );
        assert_eq!(plain_path(Path::new(r"C:\x")), PathBuf::from(r"C:\x"));
    }

    #[test]
    fn policy_messages_are_recognised() {
        let e = "File C:\\t\\script.ps1 cannot be loaded because running scripts is disabled on \
                 this system. For more information, see about_Execution_Policies at ...";
        assert!(policy_blocked(ScriptLanguage::PowerShell, e));
        assert!(!policy_blocked(ScriptLanguage::Python, e));
        assert!(!policy_blocked(ScriptLanguage::PowerShell, "boom"));
    }

    #[test]
    fn cancel_token_is_shared() {
        let a = CancelToken::new();
        let b = a.clone();
        assert!(!b.is_cancelled());
        a.cancel();
        assert!(b.is_cancelled());
    }
}

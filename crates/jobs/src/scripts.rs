//! The script library: saving, approving, and the [`ApprovedScript`] token
//! the runner requires.
//!
//! The rule the types enforce: a script runs only if the user approved its
//! exact body. [`ApprovedScript`] has private fields and one constructor,
//! [`ApprovedScript::load`], which reads the store and re-hashes the body;
//! the hash must equal both the stored `sha256` and `approved_sha256`. Any
//! body change goes through [`littleguy_store::Store::update_script_body`],
//! which clears the approval (and the schema refuses a change that keeps
//! it).

use crate::runner::{RunError, ScriptEnd, ScriptOutput};
use crate::scheduler::RunOutcome;
use littleguy_store::{
    NewScript, Provenance, Script, ScriptLanguage, ScriptRunStatus, Store, StoreError,
};
use littleguy_work::WorkError;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;

/// Lowercase hex SHA-256 of `body`'s UTF-8 bytes.
pub fn sha256_hex(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let mut s = String::with_capacity(64);
    for b in digest.iter() {
        let _ = write!(s, "{b:02x}");
    }
    s
}

/// The first 8 hex characters of a hash, shown to the user so an approval
/// can name the version reviewed.
pub fn fingerprint(sha256: &str) -> &str {
    sha256.get(..8).unwrap_or(sha256)
}

/// Proof that a script's current body is the one the user approved. Only
/// [`ApprovedScript::load`] makes one; the runner accepts nothing else.
#[derive(Debug)]
pub struct ApprovedScript {
    id: String,
    workspace_id: String,
    seq: i64,
    name: String,
    language: ScriptLanguage,
    body: String,
    sha256: String,
}

impl ApprovedScript {
    /// Load script `script_id` of workspace `ws` and check its approval.
    /// The error is a message for the user (not found, not approved,
    /// changed since approval).
    pub fn load(store: &Store, ws: &str, script_id: &str) -> Result<ApprovedScript, WorkError> {
        let s = store.get_script(ws, script_id)?.ok_or_else(|| {
            WorkError::User("That script doesn't exist in this workspace.".into())
        })?;
        Self::check(s)
    }

    /// Like [`ApprovedScript::load`], by the script's number.
    pub fn load_by_seq(store: &Store, ws: &str, seq: i64) -> Result<ApprovedScript, WorkError> {
        let s = store.get_script_by_seq(ws, seq)?.ok_or_else(|| {
            WorkError::User(format!("There's no script S{seq} in this workspace."))
        })?;
        Self::check(s)
    }

    fn check(s: Script) -> Result<ApprovedScript, WorkError> {
        let Some(approved) = s.approved_sha256.as_deref() else {
            return Err(WorkError::User(format!(
                "Script S{n} isn't approved, so it won't run. Review it with `/script show {n}`, then `/script approve {n}`.",
                n = s.seq
            )));
        };
        let actual = sha256_hex(&s.body);
        if actual != s.sha256 || actual != approved {
            tracing::warn!(script = s.seq, "script body does not match its approval");
            return Err(WorkError::User(format!(
                "Script S{n} changed since it was approved, so it won't run. Review it with `/script show {n}` and approve it again.",
                n = s.seq
            )));
        }
        Ok(ApprovedScript {
            id: s.id,
            workspace_id: s.workspace_id,
            seq: s.seq,
            name: s.name,
            language: s.language,
            body: s.body,
            sha256: actual,
        })
    }

    /// Script id.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Workspace.
    pub fn workspace_id(&self) -> &str {
        &self.workspace_id
    }

    /// Number (`Sn`).
    pub fn seq(&self) -> i64 {
        self.seq
    }

    /// Name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Language.
    pub fn language(&self) -> ScriptLanguage {
        self.language
    }

    /// The approved body.
    pub fn body(&self) -> &str {
        &self.body
    }

    /// Its hash.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// Save a new script (unapproved). Computes the hash.
#[allow(clippy::too_many_arguments)]
pub fn save_script(
    store: &Store,
    ws: &str,
    name: &str,
    description: &str,
    language: ScriptLanguage,
    body: &str,
    source: Provenance,
    conversation_id: Option<&str>,
    now_ms: i64,
) -> Result<Script, StoreError> {
    store.create_script(
        ws,
        &NewScript {
            name: name.to_owned(),
            description: description.to_owned(),
            language,
            body: body.to_owned(),
            sha256: sha256_hex(body),
            source,
            conversation_id: conversation_id.map(str::to_owned),
        },
        now_ms,
    )
}

/// Replace a script's body; its approval is cleared.
pub fn edit_script_body(
    store: &Store,
    ws: &str,
    script_id: &str,
    body: &str,
    source: Provenance,
    conversation_id: Option<&str>,
    now_ms: i64,
) -> Result<Script, StoreError> {
    store.update_script_body(
        ws,
        script_id,
        body,
        &sha256_hex(body),
        source,
        conversation_id,
        now_ms,
    )
}

/// Record that a script is starting; returns the script-run id to pass to
/// [`record_script_result`].
pub fn begin_script_run(
    store: &Store,
    script: &ApprovedScript,
    job_run_id: Option<&str>,
    now_ms: i64,
) -> Result<String, StoreError> {
    Ok(store
        .start_script_run(
            &script.workspace_id,
            &script.id,
            job_run_id,
            &script.sha256,
            ScriptRunStatus::Running,
            now_ms,
        )?
        .id)
}

/// Record that a script was refused before it started (not approved,
/// changed): an audit row, nothing ran.
pub fn record_refusal(
    store: &Store,
    ws: &str,
    script_id: &str,
    job_run_id: Option<&str>,
    now_ms: i64,
) -> Result<(), StoreError> {
    if let Some(s) = store.get_script(ws, script_id)? {
        store.start_script_run(
            ws,
            script_id,
            job_run_id,
            &s.sha256,
            ScriptRunStatus::Refused,
            now_ms,
        )?;
    }
    Ok(())
}

/// Store a run's result and turn it into a job [`RunOutcome`] (whose
/// summary is the user-facing text).
pub fn record_script_result(
    store: &Store,
    ws: &str,
    script_run_id: &str,
    result: &Result<ScriptOutput, RunError>,
    now_ms: i64,
) -> Result<RunOutcome, StoreError> {
    let (status, code, out, err, outcome) = match result {
        Err(e) => (
            ScriptRunStatus::Failed,
            None,
            String::new(),
            e.to_string(),
            RunOutcome::Failed {
                error: e.to_string(),
            },
        ),
        Ok(o) => {
            let status = match o.end {
                ScriptEnd::Exited(0) => ScriptRunStatus::Succeeded,
                ScriptEnd::Exited(_) => ScriptRunStatus::Failed,
                ScriptEnd::TimedOut => ScriptRunStatus::TimedOut,
                ScriptEnd::Cancelled => ScriptRunStatus::Cancelled,
            };
            let code = match o.end {
                ScriptEnd::Exited(c) => Some(c),
                _ => None,
            };
            let summary = output_summary(o);
            let outcome = match o.end {
                ScriptEnd::Exited(0) => RunOutcome::Succeeded { summary },
                ScriptEnd::Cancelled => RunOutcome::Cancelled,
                _ => RunOutcome::Failed { error: summary },
            };
            (status, code, o.stdout.clone(), o.stderr.clone(), outcome)
        }
    };
    store.finish_script_run(ws, script_run_id, status, code, &out, &err, now_ms)?;
    Ok(outcome)
}

/// Headline plus the tail of the output, for a run summary or a bubble.
pub fn output_summary(o: &ScriptOutput) -> String {
    let mut s = o.headline();
    let tail = |t: &str, max: usize| -> String {
        let t = t.trim_end();
        let n = t.chars().count();
        if n <= max {
            t.to_owned()
        } else {
            format!("…{}", t.chars().skip(n - max).collect::<String>())
        }
    };
    if !o.stdout.trim().is_empty() {
        let _ = write!(s, "\n\nOutput:\n{}", fenced(&tail(&o.stdout, 1200)));
        if o.stdout_truncated {
            s.push_str("\n(output was cut at the size limit)");
        }
    }
    if !o.stderr.trim().is_empty() && !o.blocked_by_policy {
        let _ = write!(s, "\n\nErrors:\n{}", fenced(&tail(&o.stderr, 500)));
    }
    s
}

/// `text` as a Markdown code block, so line breaks survive and nothing in it
/// is read as formatting. The fence is longer than any run of backticks in it.
fn fenced(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let longest = text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn output_is_fenced_past_its_own_backticks() {
        assert_eq!(super::fenced("a\r\nb"), "```\na\nb\n```");
        assert_eq!(super::fenced("x ```` y"), "`````\nx ```` y\n`````");
    }

    use super::*;
    use littleguy_store::GENERAL_WORKSPACE as WS;

    #[test]
    fn hashes() {
        assert_eq!(
            sha256_hex(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(fingerprint(&sha256_hex("")), "e3b0c442");
    }

    #[test]
    fn only_approved_bodies_load() {
        let s = Store::open_in_memory().unwrap();
        let sc = save_script(
            &s,
            WS,
            "Hello",
            "",
            ScriptLanguage::PowerShell,
            "Write-Output hi",
            Provenance::Model,
            None,
            1,
        )
        .unwrap();
        let e = ApprovedScript::load(&s, WS, &sc.id).unwrap_err();
        assert!(e.message().contains("isn't approved"));
        s.approve_script(WS, &sc.id, &sc.sha256, 2).unwrap();
        let a = ApprovedScript::load(&s, WS, &sc.id).unwrap();
        assert_eq!(a.body(), "Write-Output hi");
        assert_eq!(a.sha256(), sha256_hex("Write-Output hi"));
        // Editing clears the approval.
        edit_script_body(&s, WS, &sc.id, "Remove-Item x", Provenance::Model, None, 3).unwrap();
        assert!(ApprovedScript::load(&s, WS, &sc.id).is_err());
        // Another workspace sees nothing.
        s.create_workspace_at("other", "Other", 0).unwrap();
        assert!(ApprovedScript::load(&s, "other", &sc.id).is_err());
    }
}

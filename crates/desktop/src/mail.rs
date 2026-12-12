//! "Read my Outlook mail": `little-guy-mail.exe` (crates/mail), set up as an
//! ordinary local tool server bound to the workspaces it is ticked in. Its
//! tools only read, so they run without approval cards.

use littleguy_core::config::{McpServer, McpTransport};
use std::path::{Path, PathBuf};

/// The tool server's id in `config.toml`.
pub const ID: &str = "outlook-mail";
const EXE: &str = "little-guy-mail.exe";

/// The mail program beside Little Guy, if it is there.
pub fn exe() -> Option<PathBuf> {
    let p = std::env::current_exe().ok()?.parent()?.join(EXE);
    p.is_file().then_some(p)
}

/// Whether mail is on in `workspace`.
pub fn on_in(servers: &[McpServer], workspace: &str) -> bool {
    servers
        .iter()
        .any(|s| s.id == ID && s.enabled && s.workspaces.iter().any(|w| w == workspace))
}

/// Turn mail on or off in `workspace`, keeping the other workspaces it is
/// on in. The entry goes when no workspace is left.
pub fn set(
    servers: &mut Vec<McpServer>,
    old: Option<&McpServer>,
    workspace: &str,
    on: bool,
    exe: Option<&Path>,
) -> Result<(), String> {
    servers.retain(|s| s.id != ID);
    let mut workspaces: Vec<String> = old
        .map(|o| o.workspaces.clone())
        .unwrap_or_default()
        .into_iter()
        .filter(|w| w != workspace)
        .collect();
    if on && !workspace.is_empty() {
        workspaces.push(workspace.to_string());
    }
    if workspaces.is_empty() {
        return Ok(());
    }
    // The program beside this copy of Little Guy, else where it was.
    let program = match (exe, old.and_then(|o| o.command.as_ref()?.first().cloned())) {
        (Some(p), _) => p.display().to_string(),
        (None, Some(was)) if !on => was,
        _ => {
            return Err(format!(
            "Outlook mail: {EXE} isn't next to Little Guy. Reinstalling Little Guy puts it back."
        ))
        }
    };
    let mut entry = old.cloned().unwrap_or_else(|| McpServer {
        id: ID.into(),
        transport: McpTransport::Stdio,
        ..Default::default()
    });
    entry.transport = McpTransport::Stdio;
    entry.url = None;
    entry.command = Some(vec![program]);
    entry.enabled = true;
    entry.workspaces = workspaces;
    entry.allow_reads = true;
    servers.push(entry);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn on_and_off_per_workspace() {
        let exe = Path::new("C:\\Apps\\Little Guy\\little-guy-mail.exe");
        let mut servers = Vec::new();
        set(&mut servers, None, "work", true, Some(exe)).unwrap();
        assert!(on_in(&servers, "work") && !on_in(&servers, "home"));
        let s = &servers[0];
        assert_eq!(s.transport, McpTransport::Stdio);
        assert_eq!(s.command.as_deref(), Some(&[exe.display().to_string()][..]));
        assert!(s.allow_reads && s.enabled);

        let old = servers[0].clone();
        set(&mut servers, Some(&old), "home", true, Some(exe)).unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].workspaces, vec!["work", "home"]);

        // Off where it isn't on changes nothing; off in the last one removes it.
        let old = servers[0].clone();
        set(&mut servers, Some(&old), "work", false, None).unwrap();
        assert_eq!(servers[0].workspaces, vec!["home"]);
        assert_eq!(servers[0].command, old.command, "kept without the program");
        let old = servers[0].clone();
        set(&mut servers, Some(&old), "home", false, None).unwrap();
        assert!(servers.is_empty());
    }

    #[test]
    fn needs_the_program_to_turn_on() {
        let mut servers = Vec::new();
        let e = set(&mut servers, None, "work", true, None).unwrap_err();
        assert!(e.contains("little-guy-mail.exe"));
        // Off with nothing set up is fine.
        set(&mut servers, None, "work", false, None).unwrap();
        assert!(servers.is_empty());
    }
}

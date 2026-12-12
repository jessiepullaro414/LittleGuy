//! Little Guy's own local tool servers with a Settings switch: "Read my
//! Outlook mail and calendar" (`little-guy-mail.exe`, crates/mail) and the
//! experimental "Read my Teams chats" (`little-guy-teams.exe`, crates/teams).
//! Each is an ordinary `[[mcp_servers]]` entry bound to the workspaces it is
//! ticked in. Their tools only read, so they run without approval cards.

use littleguy_core::config::{McpServer, McpTransport};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One of the programs that ship beside Little Guy.
pub struct Local {
    /// The tool server's id in `config.toml`.
    pub id: &'static str,
    exe: &'static str,
    /// For messages: "Outlook mail".
    what: &'static str,
}

pub const MAIL: Local = Local {
    id: "outlook-mail",
    exe: "little-guy-mail.exe",
    what: "Outlook mail",
};

pub const TEAMS: Local = Local {
    id: littleguy_teams::auth::SERVER_ID,
    exe: "little-guy-teams.exe",
    what: "Teams",
};

/// The mail server's id.
pub const ID: &str = MAIL.id;

/// The mail program beside Little Guy, if it is there.
pub fn exe() -> Option<PathBuf> {
    MAIL.program()
}

/// Whether mail is on in `workspace`.
pub fn on_in(servers: &[McpServer], workspace: &str) -> bool {
    MAIL.on_in(servers, workspace)
}

/// Turn mail on or off in `workspace`.
pub fn set(
    servers: &mut Vec<McpServer>,
    old: Option<&McpServer>,
    workspace: &str,
    on: bool,
    exe: Option<&Path>,
) -> Result<(), String> {
    MAIL.set(servers, old, workspace, on, exe, BTreeMap::new())
}

impl Local {
    /// The program beside Little Guy, if it is there.
    pub fn program(&self) -> Option<PathBuf> {
        let p = std::env::current_exe().ok()?.parent()?.join(self.exe);
        p.is_file().then_some(p)
    }

    pub fn on_in(&self, servers: &[McpServer], workspace: &str) -> bool {
        servers
            .iter()
            .any(|s| s.id == self.id && s.enabled && s.workspaces.iter().any(|w| w == workspace))
    }

    /// Turn it on or off in `workspace`, keeping the other workspaces it is
    /// on in, with `env` (when on here) for the program. The entry goes when
    /// no workspace is left.
    pub fn set(
        &self,
        servers: &mut Vec<McpServer>,
        old: Option<&McpServer>,
        workspace: &str,
        on: bool,
        exe: Option<&Path>,
        env: BTreeMap<String, String>,
    ) -> Result<(), String> {
        servers.retain(|s| s.id != self.id);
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
                    "{}: {} isn't next to Little Guy. Reinstalling Little Guy puts it back.",
                    self.what, self.exe
                ))
            }
        };
        let mut entry = old.cloned().unwrap_or_else(|| McpServer {
            id: self.id.into(),
            transport: McpTransport::Stdio,
            ..Default::default()
        });
        entry.transport = McpTransport::Stdio;
        entry.url = None;
        entry.command = Some(vec![program]);
        entry.enabled = true;
        entry.workspaces = workspaces;
        entry.allow_reads = true;
        if on {
            entry.env = env;
        }
        servers.push(entry);
        Ok(())
    }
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
    fn teams_keeps_its_settings_for_the_program() {
        let exe = Path::new("C:\\Apps\\Little Guy\\little-guy-teams.exe");
        let env: BTreeMap<String, String> =
            [("LG_TEAMS_CLIENT_ID".to_string(), "id".to_string())].into();
        let mut servers = Vec::new();
        TEAMS
            .set(&mut servers, None, "work", true, Some(exe), env.clone())
            .unwrap();
        assert_eq!(servers[0].id, "teams-chats");
        assert_eq!(servers[0].env, env);
        assert!(TEAMS.on_in(&servers, "work") && !MAIL.on_in(&servers, "work"));
        let e = TEAMS
            .set(&mut Vec::new(), None, "w", true, None, env)
            .unwrap_err();
        assert!(e.starts_with("Teams: little-guy-teams.exe"), "{e}");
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

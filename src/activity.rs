//! What a terminal is doing right now, as a short title.
//!
//! A terminal without a name of its own is called after its work: the folder it is in and the
//! program that runs there ("api · npm", "sdterm-native · ✳ Claude Code"), or just the folder while
//! the shell waits at its prompt. The title the program sets (OSC 0 or 2) is used only while a
//! program other than the shell runs: at the prompt it is the shell's own "user@host:~/dir".

use std::collections::HashMap;

use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The longest title: it has to fit a terminal's header and the sidebar.
const MAX_CHARS: usize = 48;

/// What is known about one terminal at the moment.
pub struct Probe {
    pub pane: String,
    /// The shell's process id.
    pub shell: Option<u32>,
    /// The process group that has the terminal now: the shell itself at the prompt, the program
    /// (or the first of a pipeline) while one runs. Unix only.
    pub foreground: Option<u32>,
    pub cwd: Option<String>,
    /// The title the program set, empty when none did.
    pub osc: String,
}

/// Programs that are shells: running one of them is the same as waiting at a prompt.
fn is_shell(name: &str) -> bool {
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    matches!(name, "zsh" | "bash" | "sh" | "fish" | "dash" | "ksh" | "tcsh" | "csh" | "nu" | "pwsh" | "powershell" | "cmd")
}

/// The last part of a folder's path; `~` for the home folder.
fn folder_name(cwd: &str, home: Option<&str>) -> Option<String> {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return (!cwd.is_empty()).then(|| "/".to_string());
    }
    if home.is_some_and(|h| h.trim_end_matches(['/', '\\']) == trimmed) {
        return Some("~".to_string());
    }
    trimmed.rsplit(['/', '\\']).next().filter(|n| !n.is_empty()).map(str::to_string)
}

/// A title a shell sets for itself ("user@host:~/dir", or just a path) says nothing the folder does not.
fn is_shell_title(title: &str) -> bool {
    let looks_like_prompt = title.contains('@') && (title.contains(':') || title.contains(' '));
    looks_like_prompt || title.starts_with('/') || title.starts_with('~')
}

fn clip(text: &str) -> String {
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    let clean = clean.trim();
    if clean.chars().count() <= MAX_CHARS {
        return clean.to_string();
    }
    let mut cut: String = clean.chars().take(MAX_CHARS - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// The title for a terminal. `program` is the name of what runs in the foreground when that is not
/// the shell. None when nothing is known.
pub fn compose(cwd: Option<&str>, osc: &str, program: Option<&str>, home: Option<&str>) -> Option<String> {
    let folder = cwd.and_then(|c| folder_name(c, home));
    let osc = osc.trim();
    let doing = program.map(|p| {
        // What the program says about itself is better than its file name ("✳ Claude Code" over "node").
        if !osc.is_empty() && !is_shell_title(osc) { osc.to_string() } else { p.to_string() }
    });
    let title = match (folder, doing) {
        (Some(folder), Some(doing)) if doing.contains(&folder) => doing,
        (Some(folder), Some(doing)) => format!("{folder} \u{b7} {doing}"),
        (Some(folder), None) => folder,
        (None, Some(doing)) => doing,
        (None, None) => return None,
    };
    Some(clip(&title))
}

/// The AI coding agents we know by name. Anything else that runs is just a program.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Agent {
    Claude,
    Codex,
    Gemini,
    Aider,
    OpenCode,
    Cursor,
    Copilot,
    Goose,
    Qwen,
}

impl Agent {
    pub fn label(self) -> &'static str {
        match self {
            Agent::Claude => "Claude Code",
            Agent::Codex => "Codex",
            Agent::Gemini => "Gemini CLI",
            Agent::Aider => "Aider",
            Agent::OpenCode => "OpenCode",
            Agent::Cursor => "Cursor Agent",
            Agent::Copilot => "Copilot CLI",
            Agent::Goose => "Goose",
            Agent::Qwen => "Qwen Code",
        }
    }
}

/// Which agent runs in a terminal, from the program's name or the title it sets ("\u{2733} Claude Code":
/// Claude Code runs as `node` on some installs, so its name alone says nothing).
pub fn agent_of(program: &str, osc: &str) -> Option<Agent> {
    let name = program.trim().to_ascii_lowercase();
    let name = name.strip_suffix(".exe").unwrap_or(&name);
    let by_name = match name {
        n if n.contains("claude") => Some(Agent::Claude),
        n if n.contains("codex") => Some(Agent::Codex),
        n if n.contains("gemini") => Some(Agent::Gemini),
        "aider" => Some(Agent::Aider),
        "opencode" => Some(Agent::OpenCode),
        "cursor-agent" => Some(Agent::Cursor),
        "copilot" | "github-copilot" => Some(Agent::Copilot),
        "goose" => Some(Agent::Goose),
        "qwen" | "qwen-code" => Some(Agent::Qwen),
        _ => None,
    };
    by_name.or_else(|| {
        let title = osc.to_ascii_lowercase();
        if title.contains("claude code") || title.contains("claude") && title.starts_with('\u{2733}') {
            Some(Agent::Claude)
        } else if title.contains("codex") {
            Some(Agent::Codex)
        } else if title.contains("gemini") {
            Some(Agent::Gemini)
        } else {
            None
        }
    })
}

/// A program that runs in a terminal's foreground, and the agent it is when it is one.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    pub name: String,
    pub agent: Option<Agent>,
    /// The computer it is connected to, when the program is an ssh session.
    pub ssh: Option<crate::ssh::Target>,
}

/// What the terminals are doing: their titles, and the program in front of each one that is not at its
/// prompt, by terminal id.
#[derive(Default, PartialEq)]
pub struct Observed {
    pub titles: HashMap<String, String>,
    pub programs: HashMap<String, Program>,
}

/// The titles of the terminals, by terminal id. The look-up of program names is the slow part
/// (it asks the system), so this runs away from the interface.
pub fn observe(probes: Vec<Probe>) -> Observed {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().to_string());
    let running: Vec<Pid> = probes
        .iter()
        .filter(|p| p.foreground.is_some() && p.foreground != p.shell)
        .filter_map(|p| p.foreground.map(Pid::from_u32))
        .collect();
    let mut system = System::new().ok();
    if let Some(system) = system.as_mut() {
        if !running.is_empty() {
            // The command line too: it says which computer an ssh session is on.
            system.refresh_processes_specifics(ProcessesToUpdate::Some(&running), true, ProcessRefreshKind::nothing().with_cmd(UpdateKind::OnlyIfNotSet));
        }
    }
    let mut seen = Observed::default();
    for probe in probes {
        let program = probe
            .foreground
            .filter(|fg| Some(*fg) != probe.shell)
            .and_then(|fg| system.as_ref()?.process(Pid::from_u32(fg)))
            .map(|p| p.name().to_string_lossy().to_string())
            .filter(|name| !name.is_empty() && !is_shell(name));
        if let Some(name) = &program {
            let ssh = (name == "ssh")
                .then(|| probe.foreground)
                .flatten()
                .and_then(|fg| system.as_ref()?.process(Pid::from_u32(fg)))
                .map(|p| p.cmd().iter().map(|a| a.to_string_lossy().to_string()).collect::<Vec<_>>())
                .and_then(|argv| crate::ssh::parse_command(&argv));
            // On Windows nothing tells the foreground program: the title is all there is.
            seen.programs.insert(
                probe.pane.clone(),
                Program { name: name.clone(), agent: agent_of(name, &probe.osc), ssh },
            );
        } else if let Some(agent) = agent_of("", &probe.osc).filter(|_| probe.foreground.is_none()) {
            seen.programs.insert(probe.pane.clone(), Program { name: agent.label().to_string(), agent: Some(agent), ssh: None });
        }
        if let Some(title) = compose(probe.cwd.as_deref(), &probe.osc, program.as_deref(), home.as_deref()) {
            seen.titles.insert(probe.pane, title);
        }
    }
    seen
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: Option<&str> = Some("/Users/me");

    #[test]
    fn at_the_prompt_a_terminal_is_called_after_its_folder() {
        assert_eq!(compose(Some("/Users/me/api"), "me@mac:~/api", None, HOME).as_deref(), Some("api"));
        assert_eq!(compose(Some("/Users/me/"), "", None, HOME).as_deref(), Some("~"));
        assert_eq!(compose(Some("/"), "", None, HOME).as_deref(), Some("/"));
        assert_eq!(compose(Some("C:\\work\\shop\\"), "", None, None).as_deref(), Some("shop"));
    }

    #[test]
    fn a_running_program_is_added_to_the_folder() {
        assert_eq!(compose(Some("/Users/me/api"), "", Some("npm"), HOME).as_deref(), Some("api \u{b7} npm"));
        // What the program calls itself wins over its file name.
        assert_eq!(
            compose(Some("/Users/me/api"), "\u{2733} Claude Code", Some("node"), HOME).as_deref(),
            Some("api \u{b7} \u{2733} Claude Code")
        );
        // But a shell's own prompt title is not what the program says.
        assert_eq!(compose(Some("/Users/me/api"), "me@mac: ~/api", Some("vim"), HOME).as_deref(), Some("api \u{b7} vim"));
    }

    #[test]
    fn the_folder_is_not_said_twice() {
        assert_eq!(compose(Some("/Users/me/api"), "api dev server", Some("node"), HOME).as_deref(), Some("api dev server"));
    }

    #[test]
    fn nothing_known_means_no_title() {
        assert_eq!(compose(None, "", None, HOME), None);
        assert_eq!(compose(None, "", Some("top"), HOME).as_deref(), Some("top"));
    }

    #[test]
    fn a_long_title_is_cut() {
        let long = "x".repeat(200);
        let title = compose(Some("/a/b"), &long, Some("node"), HOME).unwrap();
        assert_eq!(title.chars().count(), MAX_CHARS);
        assert!(title.ends_with('\u{2026}'));
    }

    #[test]
    fn agents_are_known_by_their_program_or_their_title() {
        assert_eq!(agent_of("claude", ""), Some(Agent::Claude));
        assert_eq!(agent_of("node", "\u{2733} Claude Code"), Some(Agent::Claude));
        assert_eq!(agent_of("codex", ""), Some(Agent::Codex));
        assert_eq!(agent_of("Gemini.exe", ""), Some(Agent::Gemini));
        assert_eq!(agent_of("aider", ""), Some(Agent::Aider));
        assert_eq!(agent_of("cursor-agent", ""), Some(Agent::Cursor));
        assert_eq!(agent_of("node", "Codex \u{b7} api"), Some(Agent::Codex));
        // Programs that merely sound alike are not agents.
        for other in ["node", "vim", "npm", "cursor", "amplitude", "python3"] {
            assert_eq!(agent_of(other, "my server"), None, "{other}");
        }
    }

    #[test]
    fn shells_do_not_count_as_programs() {
        for name in ["zsh", "-zsh", "bash", "fish", "pwsh.exe", "PowerShell"] {
            assert!(is_shell(name), "{name}");
        }
        for name in ["node", "vim", "claude", "npm"] {
            assert!(!is_shell(name), "{name}");
        }
    }
}

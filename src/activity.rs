//! What a terminal is doing right now, as a short title.
//!
//! A terminal without a name of its own is called after its work: the folder it is in and the
//! program that runs there ("api · npm", "sdterm-native · ✳ Claude Code"), or just the folder while
//! the shell waits at its prompt. The title the program sets (OSC 0 or 2) is used only while a
//! program other than the shell runs: at the prompt it is the shell's own "user@host:~/dir".

use std::collections::HashMap;

use sysinfo::{Pid, ProcessesToUpdate, System};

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

/// The titles of the terminals, by terminal id. The look-up of program names is the slow part
/// (it asks the system), so this runs away from the interface.
pub fn titles(probes: Vec<Probe>) -> HashMap<String, String> {
    let home = dirs::home_dir().map(|h| h.to_string_lossy().to_string());
    let running: Vec<Pid> = probes
        .iter()
        .filter(|p| p.foreground.is_some() && p.foreground != p.shell)
        .filter_map(|p| p.foreground.map(Pid::from_u32))
        .collect();
    let mut system = System::new().ok();
    if let Some(system) = system.as_mut() {
        if !running.is_empty() {
            system.refresh_processes(ProcessesToUpdate::Some(&running), true);
        }
    }
    probes
        .into_iter()
        .filter_map(|probe| {
            let program = probe
                .foreground
                .filter(|fg| Some(*fg) != probe.shell)
                .and_then(|fg| system.as_ref()?.process(Pid::from_u32(fg)))
                .map(|p| p.name().to_string_lossy().to_string())
                .filter(|name| !name.is_empty() && !is_shell(name));
            compose(probe.cwd.as_deref(), &probe.osc, program.as_deref(), home.as_deref())
                .map(|title| (probe.pane, title))
        })
        .collect()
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
    fn shells_do_not_count_as_programs() {
        for name in ["zsh", "-zsh", "bash", "fish", "pwsh.exe", "PowerShell"] {
            assert!(is_shell(name), "{name}");
        }
        for name in ["node", "vim", "claude", "npm"] {
            assert!(!is_shell(name), "{name}");
        }
    }
}

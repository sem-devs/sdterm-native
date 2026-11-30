//! Looking at the files of another computer you are connected to with ssh.
//!
//! When a terminal runs `ssh`, the command line says which computer it is (and the port, the key, the
//! jump host). The files pane that goes with it uses that same command line to run a few small
//! commands there (`ls`, `pwd`, `scp`), through the user's own `ssh` and their own configuration, so it
//! is the same computer, with the same keys. It never asks for a password: a computer that can only be
//! reached with one is reported as such, and the files are not shown.

use std::process::Command;

use serde::{Deserialize, Serialize};

/// Which computer, and the options of the connection that have to be repeated to reach it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// What was given to ssh: `host`, `user@host` or `ssh://user@host:port`.
    pub dest: String,
    /// `-p`, `-i`, `-l`, `-J`, `-F`, `-o`, `-4`, `-6` with their values, in order.
    pub args: Vec<String>,
}

impl Target {
    /// "user@host", for a title.
    pub fn label(&self) -> String {
        self.dest.strip_prefix("ssh://").unwrap_or(&self.dest).trim_end_matches('/').to_string()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Option<Target> {
        serde_json::from_str(text).ok().filter(|t: &Target| !t.dest.trim().is_empty())
    }
}

/// Options that take a value (`-p 22`, or `-p22`).
const TAKES_VALUE: &str = "bcDEeFIiJLlmOopQRSWw";
/// The ones worth repeating.
const KEEP_WITH_VALUE: &str = "pilJFo";

/// The computer a command line connects to, when it is an interactive session on it: `ssh -p 2222
/// me@box` is, `ssh box ls` and `ssh -N -L 80:x:80 box` are not (there is no shell to look beside).
/// `argv` includes the program's own name first.
pub fn parse_command(argv: &[String]) -> Option<Target> {
    let name = argv.first()?.rsplit(['/', '\\']).next()?.trim_end_matches(".exe");
    if name != "ssh" {
        return None;
    }
    let mut args = Vec::new();
    let mut dest: Option<String> = None;
    let mut i = 1;
    while i < argv.len() {
        let a = &argv[i];
        i += 1;
        if dest.is_some() {
            // Whatever follows the computer is a command to run there, not a session.
            return None;
        }
        if a == "--" {
            dest = argv.get(i).cloned();
            i += 1;
            continue;
        }
        if !a.starts_with('-') || a.len() == 1 {
            dest = Some(a.clone());
            continue;
        }
        let flags: Vec<char> = a[1..].chars().collect();
        let mut k = 0;
        while k < flags.len() {
            let f = flags[k];
            // No shell: nothing to browse beside.
            if matches!(f, 'N' | 'W' | 'G' | 'V' | 'Q') {
                return None;
            }
            if TAKES_VALUE.contains(f) {
                let attached: String = flags[k + 1..].iter().collect();
                let value = if attached.is_empty() {
                    let v = argv.get(i).cloned().unwrap_or_default();
                    i += 1;
                    v
                } else {
                    attached
                };
                if KEEP_WITH_VALUE.contains(f) {
                    args.push(format!("-{f}"));
                    args.push(value);
                }
                break;
            }
            match f {
                '4' | '6' => args.push(format!("-{f}")),
                _ => {}
            }
            k += 1;
        }
    }
    dest.filter(|d| !d.trim().is_empty()).map(|dest| Target { dest, args })
}

/// A path in single quotes for the remote shell, whatever it holds.
pub fn quote(path: &str) -> String {
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// What is in a folder, as the output of `ls -1AFL` gives it: a name for each line, with a mark after
/// it for what it is. Folders first, then the rest, each by name without regard to case.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub is_dir: bool,
}

pub fn parse_ls(output: &str, hidden: bool) -> Vec<Item> {
    let mut items: Vec<Item> = output
        .lines()
        .filter(|l| !l.is_empty())
        .map(|line| {
            let (name, is_dir) = match line.strip_suffix('/') {
                Some(n) => (n, true),
                // Executables, sockets and pipes carry a mark of their own: it is not part of the name.
                None => (line.strip_suffix(['*', '=', '|', '@', '>']).unwrap_or(line), false),
            };
            Item { name: name.to_string(), is_dir }
        })
        .filter(|i| !i.name.is_empty() && (hidden || !i.name.starts_with('.')))
        .collect();
    items.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    items
}

/// What ssh said, in words for the person who sees it.
pub fn friendly(error: &str) -> String {
    let e = error.to_lowercase();
    if e.contains("permission denied") || e.contains("authentication") {
        "This computer asks for a password, so its files cannot be listed here. Connect with a key (ssh-copy-id) or an ssh agent and they will appear.".to_string()
    } else if e.contains("could not resolve") || e.contains("name or service not known") {
        "That computer's name was not found.".to_string()
    } else if e.contains("timed out") || e.contains("connection refused") || e.contains("no route") {
        "The computer did not answer.".to_string()
    } else if e.contains("host key verification failed") {
        "ssh does not know this computer yet: connect once in the terminal and answer its question.".to_string()
    } else {
        let first = error.lines().find(|l| !l.trim().is_empty()).unwrap_or("ssh failed");
        first.chars().take(160).collect()
    }
}

/// `ssh` set up to reach the computer without ever asking for a password, keeping the connection open
/// for a little while so that the next few commands are quick. Ours come first: ssh uses the first
/// value it is given for an option, so the user's own cannot undo them.
fn command(target: &Target, remote: &str) -> Command {
    let mut cmd = Command::new("ssh");
    cmd.args([
        "-o", "BatchMode=yes",
        "-o", "ConnectTimeout=8",
        "-o", "ServerAliveInterval=5",
        "-o", "ServerAliveCountMax=2",
        "-o", "StrictHostKeyChecking=yes",
        "-o", "ControlMaster=auto",
        "-o", "ControlPath=/tmp/sdterm-ssh-%C",
        "-o", "ControlPersist=120",
    ])
    .args(&target.args)
    .arg("--")
    .arg(&target.dest)
    .arg(remote);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    cmd
}

fn ssh_error(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound { "ssh is not installed".to_string() } else { e.to_string() }
}

/// Runs a command on the computer, one shot.
pub fn run(target: &Target, remote: &str) -> Result<String, String> {
    let out = command(target, remote).output().map_err(ssh_error)?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let said = String::from_utf8_lossy(&out.stderr);
    if out.status.success() || !text.trim().is_empty() {
        Ok(text)
    } else if said.trim().is_empty() {
        // The command failed on its own, quietly (a folder that may not be read): nothing to show.
        Ok(String::new())
    } else {
        Err(friendly(&said))
    }
}

/// Where you land on the computer: the home folder.
pub fn home(target: &Target) -> Result<String, String> {
    run(target, "pwd").map(|s| s.trim().to_string()).and_then(|p| if p.starts_with('/') { Ok(p) } else { Err("The computer gave no home folder.".to_string()) })
}

/// What is in a folder of the computer.
pub fn list(target: &Target, dir: &str, hidden: bool) -> Result<Vec<Item>, String> {
    run(target, &format!("LC_ALL=C ls -1AFL -- {} 2>/dev/null", quote(dir))).map(|out| parse_ls(&out, hidden))
}

/// A name in `folder` that is not taken yet: `notes.txt`, then `notes (1).txt`, `notes (2).txt`.
fn free_name(folder: &std::path::Path, name: &str) -> std::path::PathBuf {
    let first = folder.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rfind('.').filter(|&i| i > 0) {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    };
    (1..)
        .map(|n| folder.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Copies a file from the computer into `folder` on this one, and says where it went. It is read
/// with `cat` over the same connection, so it works on any computer, whether or not it has sftp.
pub fn download(target: &Target, remote: &str, folder: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let name = remote.trim_end_matches('/').rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("download");
    let to = free_name(folder, name);
    let file = std::fs::File::create(&to).map_err(|e| e.to_string())?;
    let out = command(target, &format!("cat -- {}", quote(remote)))
        .stdout(file)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(ssh_error);
    match out {
        Ok(o) if o.status.success() => Ok(to),
        Ok(o) => {
            let _ = std::fs::remove_file(&to);
            let said = String::from_utf8_lossy(&o.stderr);
            Err(if said.trim().is_empty() { "The file could not be read.".to_string() } else { friendly(&said) })
        }
        Err(e) => {
            let _ = std::fs::remove_file(&to);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn the_computer_is_the_first_thing_that_is_not_an_option() {
        let t = parse_command(&argv("ssh me@box")).unwrap();
        assert_eq!((t.dest.as_str(), t.args.len()), ("me@box", 0));
        let t = parse_command(&argv("/usr/bin/ssh -p 2222 -i /k/id -J jump me@box")).unwrap();
        assert_eq!(t.dest, "me@box");
        assert_eq!(t.args, ["-p", "2222", "-i", "/k/id", "-J", "jump"]);
        assert_eq!(t.label(), "me@box");
        // Values stuck to their option, and a run of flags.
        let t = parse_command(&argv("ssh -vvA -p2222 -oStrictHostKeyChecking=no box")).unwrap();
        assert_eq!(t.args, ["-p", "2222", "-o", "StrictHostKeyChecking=no"]);
        // A URL, and "--" before the name.
        assert_eq!(parse_command(&argv("ssh ssh://me@box:2200")).unwrap().label(), "me@box:2200");
        assert_eq!(parse_command(&argv("ssh -4 -- -oddname")).unwrap().dest, "-oddname");
        assert_eq!(parse_command(&argv("ssh -4 -l root box")).unwrap().args, ["-4", "-l", "root"]);
    }

    #[test]
    fn only_a_session_you_can_browse_beside_counts() {
        for not in ["ssh", "ssh box ls -la", "ssh -N -L 80:x:80 box", "ssh -W host:22 jump", "scp a b", "sshd", "ssh -G box", "ssh -V"] {
            assert!(parse_command(&argv(not)).is_none(), "{not}");
        }
        assert!(parse_command(&[]).is_none());
        assert!(parse_command(&["ssh.exe".to_string(), "box".to_string()]).is_some());
    }

    #[test]
    fn a_target_survives_being_stored() {
        let t = Target { dest: "me@box".into(), args: vec!["-p".into(), "2222".into()] };
        assert_eq!(Target::from_json(&t.to_json()), Some(t));
        assert_eq!(Target::from_json(""), None);
        assert_eq!(Target::from_json("not json"), None);
        assert_eq!(Target::from_json(r#"{"dest":" ","args":[]}"#), None);
    }

    #[test]
    fn paths_are_quoted_for_the_other_shell() {
        assert_eq!(quote("/home/me"), "'/home/me'");
        assert_eq!(quote("/a b/it's"), "'/a b/it'\\''s'");
        assert_eq!(quote("$(rm -rf ~)"), "'$(rm -rf ~)'");
    }

    #[test]
    fn a_listing_has_folders_first_and_the_marks_are_not_names() {
        let out = "zeta/\nnotes.txt\nrun.sh*\nlink@\n.hidden\n.config/\nAlpha/\nsock=\n";
        let names = |hidden| parse_ls(out, hidden).into_iter().map(|i| (i.name, i.is_dir)).collect::<Vec<_>>();
        assert_eq!(names(false), [("Alpha".into(), true), ("zeta".into(), true), ("link".into(), false), ("notes.txt".into(), false), ("run.sh".into(), false), ("sock".into(), false)]);
        assert_eq!(names(true).len(), 8);
        assert!(parse_ls("", true).is_empty());
    }

    #[test]
    fn a_download_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("sdterm-names-{}", crate::model::new_id("n")));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "notes.txt"), dir.join("notes.txt"));
        std::fs::write(dir.join("notes.txt"), "").unwrap();
        assert_eq!(free_name(&dir, "notes.txt"), dir.join("notes (1).txt"));
        std::fs::write(dir.join("notes (1).txt"), "").unwrap();
        assert_eq!(free_name(&dir, "notes.txt"), dir.join("notes (2).txt"));
        std::fs::write(dir.join("Makefile"), "").unwrap();
        assert_eq!(free_name(&dir, "Makefile"), dir.join("Makefile (1)"));
        std::fs::write(dir.join(".profile"), "").unwrap();
        assert_eq!(free_name(&dir, ".profile"), dir.join(".profile (1)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn errors_are_said_in_words() {
        assert!(friendly("me@box: Permission denied (publickey,password).").contains("password"));
        assert!(friendly("ssh: Could not resolve hostname nope").contains("not found"));
        assert!(friendly("ssh: connect to host x port 22: Connection refused").contains("did not answer"));
        assert!(friendly("Host key verification failed.").contains("connect once"));
        assert_eq!(friendly("\nsomething odd\nsecond line"), "something odd");
    }

    /// Against a real computer. `SDTERM_SSH_TEST` holds its target as JSON and `SDTERM_SSH_DIR` a folder
    /// on it with `docs/`, `projects/`, `notes.txt` (saying "hi") and `.profile`. Run with
    /// `cargo test it_lists_the_files_of_a_real_computer -- --ignored`.
    #[test]
    #[ignore = "needs a computer to connect to"]
    fn it_lists_the_files_of_a_real_computer() {
        let (Some(target), Some(dir)) = (std::env::var("SDTERM_SSH_TEST").ok().and_then(|j| Target::from_json(&j)), std::env::var("SDTERM_SSH_DIR").ok()) else {
            return;
        };
        assert!(home(&target).unwrap().starts_with('/'));
        let names = |hidden| list(&target, &dir, hidden).unwrap().into_iter().map(|i| format!("{}{}", i.name, if i.is_dir { "/" } else { "" })).collect::<Vec<_>>();
        assert_eq!(names(false), ["docs/", "projects/", "notes.txt"]);
        assert_eq!(names(true), ["docs/", "projects/", ".profile", "notes.txt"]);
        // A folder that is not there, or may not be read, is empty, not a failure.
        assert!(list(&target, &format!("{dir}/nothing-here"), true).unwrap().is_empty());
        // And a file can be brought over.
        let folder = std::env::temp_dir().join(format!("sdterm-ssh-download-{}", crate::model::new_id("d")));
        std::fs::create_dir_all(&folder).unwrap();
        let got = download(&target, &format!("{dir}/notes.txt"), &folder).unwrap();
        assert_eq!(std::fs::read_to_string(&got).unwrap(), "hi\n");
        let _ = std::fs::remove_dir_all(&folder);
        // A computer that is not there says so in words.
        let nobody = Target { dest: "127.0.0.1".into(), args: vec!["-p".into(), "1".into()] };
        assert!(home(&nobody).unwrap_err().contains("did not answer"));
    }
}

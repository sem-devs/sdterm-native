//! What the git pane shows: the state of a repository, its history and diffs, read by running `git`
//! and parsing what it prints. Nothing here changes a repository except staging and unstaging a file.
//!
//! `git` is run with `GIT_OPTIONAL_LOCKS=0`, so looking never takes the index lock away from a
//! commit or a rebase the user is running in a terminal beside it.

use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub path: String,
    /// Where it was before, for a rename or a copy.
    pub from: Option<String>,
    /// What happened to it in the index (staged) and in the working folder: `M` modified, `A` added,
    /// `D` deleted, `R` renamed, `C` copied, `U` in conflict, `?` not tracked, `.` nothing.
    pub staged: char,
    pub work: char,
}

impl Change {
    pub fn is_staged(&self) -> bool {
        !matches!(self.staged, '.' | '?')
    }

    pub fn is_unstaged(&self) -> bool {
        self.work != '.'
    }

    pub fn is_conflict(&self) -> bool {
        self.staged == 'U' || self.work == 'U' || (self.staged == 'A' && self.work == 'A') || (self.staged == 'D' && self.work == 'D')
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub branch: String,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<Change>,
}

/// The output of `git status --porcelain=v2 --branch -z`.
pub fn parse_status(out: &str) -> Status {
    let mut status = Status::default();
    let mut tokens = out.split('\0').filter(|t| !t.is_empty());
    while let Some(token) = tokens.next() {
        if let Some(head) = token.strip_prefix("# branch.head ") {
            status.branch = if head == "(detached)" { "detached HEAD".to_string() } else { head.to_string() };
        } else if let Some(up) = token.strip_prefix("# branch.upstream ") {
            status.upstream = Some(up.to_string());
        } else if let Some(ab) = token.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(n) = part.strip_prefix('+') {
                    status.ahead = n.parse().unwrap_or(0);
                } else if let Some(n) = part.strip_prefix('-') {
                    status.behind = n.parse().unwrap_or(0);
                }
            }
        } else if token.starts_with('#') {
            continue;
        } else if let Some(path) = token.strip_prefix("? ") {
            status.changes.push(Change { path: path.to_string(), from: None, staged: '?', work: '?' });
        } else if token.starts_with("1 ") || token.starts_with("2 ") || token.starts_with("u ") {
            // 1: ordinary, 2: renamed or copied (its old path is the next token), u: in conflict.
            let renamed = token.starts_with("2 ");
            let fields = match token.as_bytes()[0] {
                b'1' => 9,
                b'2' => 10,
                _ => 11,
            };
            let parts: Vec<&str> = token.splitn(fields, ' ').collect();
            if parts.len() < fields {
                continue;
            }
            let mut xy = parts[1].chars();
            let (staged, work) = (xy.next().unwrap_or('.'), xy.next().unwrap_or('.'));
            let from = if renamed { tokens.next().map(str::to_string) } else { None };
            status.changes.push(Change { path: parts[fields - 1].to_string(), from, staged, work });
        }
    }
    status
}

#[derive(Clone, Debug, PartialEq)]
pub struct Commit {
    pub hash: String,
    pub author: String,
    /// "3 days ago".
    pub when: String,
    /// Branches and tags that point at it.
    pub refs: Vec<String>,
    pub subject: String,
}

/// The output of `git log --format=%h%x1f%an%x1f%ar%x1f%D%x1f%s%x1e`.
pub fn parse_log(out: &str) -> Vec<Commit> {
    out.split('\u{1e}')
        .filter_map(|entry| {
            let mut f = entry.trim_matches(['\n', '\r']).split('\u{1f}');
            let hash = f.next().filter(|h| !h.is_empty())?.to_string();
            let author = f.next()?.to_string();
            let when = f.next()?.to_string();
            let refs = f
                .next()?
                .split(", ")
                .map(|r| r.trim().trim_start_matches("HEAD -> ").to_string())
                .filter(|r| !r.is_empty() && r != "HEAD")
                .collect();
            let subject = f.next().unwrap_or("").to_string();
            Some(Commit { hash, author, when, refs, subject })
        })
        .collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Added,
    Removed,
    Hunk,
    /// File names, modes and the commit header: what is not a line of the file.
    Meta,
    Context,
}

/// Every line of a diff with what it is, to color it.
pub fn classify_diff(diff: &str) -> Vec<(Line, String)> {
    let mut in_hunk = false;
    diff.lines()
        .map(|line| {
            let kind = if line.starts_with("@@") {
                in_hunk = true;
                Line::Hunk
            } else if line.starts_with("diff --git") {
                in_hunk = false;
                Line::Meta
            } else if in_hunk && line.starts_with('+') {
                Line::Added
            } else if in_hunk && line.starts_with('-') {
                Line::Removed
            } else if in_hunk {
                Line::Context
            } else {
                Line::Meta
            };
            (kind, line.to_string())
        })
        .collect()
}

/// Runs `git` in `dir`. An error is what git said, or that it could not be started.
pub fn run(dir: &Path, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .args(["-c", "core.quotepath=off", "-c", "color.ui=never"])
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound { "git is not installed".to_string() } else { e.to_string() }
    })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(if err.is_empty() { format!("git exited with {}", out.status) } else { err })
    }
}

/// Everything the pane needs about a repository in one go.
pub struct Snapshot {
    pub status: Status,
    pub log: Vec<Commit>,
}

pub fn load(dir: &Path, want_log: bool) -> Result<Snapshot, String> {
    let status = parse_status(&run(dir, &["status", "--porcelain=v2", "--branch", "-z"])?);
    let log = if want_log {
        // A repository with no commit yet has no history to show; that is not an error.
        run(dir, &["log", "-n", "200", "--format=%h%x1f%an%x1f%ar%x1f%D%x1f%s%x1e"])
            .map(|out| parse_log(&out))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(Snapshot { status, log })
}

/// The diff of a changed file: its staged changes, or its changes in the folder, or for a file git
/// does not know yet, the start of the file itself.
pub fn diff_of(dir: &Path, change: &Change, staged: bool) -> String {
    const LIMIT: usize = 400_000;
    let text = if change.staged == '?' {
        std::fs::read_to_string(dir.join(&change.path))
            .map(|t| t.lines().map(|l| format!("+{l}")).collect::<Vec<_>>().join("\n"))
            .map(|body| format!("diff --git a/{0} b/{0}\nnew file (not tracked yet)\n@@ new file @@\n{body}", change.path))
            .unwrap_or_else(|_| format!("{} is not a text file", change.path))
    } else {
        let mut args = vec!["diff", "--no-ext-diff"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--", &change.path]);
        run(dir, &args).unwrap_or_else(|e| e)
    };
    if text.len() > LIMIT {
        let mut cut = LIMIT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}\n\n\u{2026} the rest is not shown ({} KB in all)", &text[..cut], text.len() / 1024)
    } else {
        text
    }
}

pub fn show_commit(dir: &Path, hash: &str) -> String {
    run(dir, &["show", "--stat", "--patch", "--no-ext-diff", "--format=commit %H%nAuthor: %an <%ae>%nDate:   %ad%n%n    %s%n%n%b", hash])
        .unwrap_or_else(|e| e)
}

pub fn stage(dir: &Path, path: &str) -> Result<(), String> {
    run(dir, &["add", "--", path]).map(|_| ())
}

pub fn unstage(dir: &Path, path: &str) -> Result<(), String> {
    // `restore --staged` fails in a repository with no commit yet; `rm --cached` is the way there.
    run(dir, &["restore", "--staged", "--", path])
        .or_else(|_| run(dir, &["rm", "--cached", "-q", "--", path]))
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reads_the_branch_and_every_kind_of_change() {
        let out = "# branch.oid abc\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 aaa bbb src/a b.rs\0\
1 A. N... 000000 100644 100644 000 ccc new.rs\0\
2 R. N... 100644 100644 100644 ddd eee R100 renamed.rs\0old name.rs\0\
u UU N... 100644 100644 100644 100644 f1 f2 f3 conflict.rs\0\
? loose.txt\0";
        let s = parse_status(out);
        assert_eq!((s.branch.as_str(), s.upstream.as_deref(), s.ahead, s.behind), ("main", Some("origin/main"), 2, 1));
        assert_eq!(s.changes.len(), 5);
        assert_eq!(s.changes[0], Change { path: "src/a b.rs".into(), from: None, staged: '.', work: 'M' });
        assert!(s.changes[0].is_unstaged() && !s.changes[0].is_staged());
        assert!(s.changes[1].is_staged() && !s.changes[1].is_unstaged());
        assert_eq!(s.changes[2].path, "renamed.rs");
        assert_eq!(s.changes[2].from.as_deref(), Some("old name.rs"));
        assert!(s.changes[3].is_conflict());
        assert_eq!(s.changes[3].path, "conflict.rs");
        assert_eq!(s.changes[4], Change { path: "loose.txt".into(), from: None, staged: '?', work: '?' });
    }

    #[test]
    fn a_clean_or_detached_repository() {
        let s = parse_status("# branch.oid abc\0# branch.head (detached)\0");
        assert_eq!(s.branch, "detached HEAD");
        assert!(s.changes.is_empty() && s.upstream.is_none() && s.ahead == 0);
        assert_eq!(parse_status(""), Status::default());
    }

    #[test]
    fn the_log_has_hash_author_time_refs_and_subject() {
        let out = "abc123\u{1f}Ada\u{1f}2 days ago\u{1f}HEAD -> main, origin/main, tag: v1\u{1f}Fix the thing\u{1e}\n\
def456\u{1f}Bob\u{1f}3 weeks ago\u{1f}\u{1f}Start | with pipes\u{1e}\n";
        let log = parse_log(out);
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].hash, "abc123");
        assert_eq!(log[0].refs, vec!["main", "origin/main", "tag: v1"]);
        assert_eq!(log[0].subject, "Fix the thing");
        assert!(log[1].refs.is_empty());
        assert_eq!(log[1].subject, "Start | with pipes");
        assert!(parse_log("").is_empty());
    }

    #[test]
    fn diff_lines_are_told_apart() {
        let diff = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n keep\n-old\n+new\n";
        let kinds: Vec<Line> = classify_diff(diff).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            kinds,
            vec![Line::Meta, Line::Meta, Line::Meta, Line::Hunk, Line::Context, Line::Removed, Line::Added]
        );
        // "--- a/x" before the first hunk is a file name, not a removed line.
        assert_eq!(classify_diff("--- a/x\n+++ b/x")[0].0, Line::Meta);
    }

    #[test]
    fn it_talks_to_a_real_repository() {
        let dir = std::env::temp_dir().join(format!("sdterm-git-test-{}", crate::model::new_id("t")));
        std::fs::create_dir_all(&dir).unwrap();
        if run(&dir, &["init", "-q"]).is_err() {
            return; // no git on this machine: nothing to check against
        }
        let _ = run(&dir, &["config", "user.email", "t@example.com"]);
        let _ = run(&dir, &["config", "user.name", "T"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        let snap = load(&dir, true).unwrap();
        assert_eq!(snap.status.changes.len(), 1);
        assert_eq!(snap.status.changes[0].staged, '?');
        assert!(snap.log.is_empty());

        stage(&dir, "a.txt").unwrap();
        let snap = load(&dir, false).unwrap();
        assert!(snap.status.changes[0].is_staged());
        unstage(&dir, "a.txt").unwrap();
        assert_eq!(load(&dir, false).unwrap().status.changes[0].staged, '?');

        stage(&dir, "a.txt").unwrap();
        run(&dir, &["commit", "-q", "-m", "first"]).unwrap();
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        let snap = load(&dir, true).unwrap();
        assert_eq!(snap.log.len(), 1);
        assert_eq!(snap.log[0].subject, "first");
        let change = &snap.status.changes[0];
        assert_eq!(change.work, 'M');
        assert!(diff_of(&dir, change, false).contains("+two"));
        assert!(show_commit(&dir, &snap.log[0].hash).contains("first"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_folder_that_is_not_a_repository_says_so() {
        let dir = std::env::temp_dir();
        match run(&dir, &["rev-parse", "--is-inside-work-tree"]) {
            Err(e) => assert!(!e.is_empty()),
            Ok(_) => {} // the temp folder happens to be inside a repository
        }
    }
}

//! The files pane: the folder tree of a project, beside its terminals.
//!
//! Click a folder to open or close it, double-click a file to open it with its own program, drag a
//! file onto a terminal to type its path there.
//!
//! Beside a terminal that runs ssh it shows the files of that computer instead (see `ssh`): the
//! folders are asked for in the background, and a path dragged from it into the terminal is a path
//! on the computer the terminal is on. There, Cmd (Ctrl) and Shift pick several things, and what is
//! picked can be opened (a read-only copy, with the program of this computer), copied to this
//! computer (files and folders), copied as text, or its path copied. Files dropped from the desktop,
//! or dragged from the files of this computer, are copied to the folder that is selected there; what
//! is dragged from there onto the files of this computer is copied here.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    ClickEvent, ClipboardItem, Context, Entity, ExternalPaths, FontWeight, Render, Subscription, UniformListScrollHandle,
    Window, div, px, uniform_list,
};

use super::super::parts::{DragGhost, Icon, PathDrag, icon, mini_icon_button, text_button};
use super::{bar, expand_home, message, pick_folder, shorten_home};
use crate::filetree::{self, Entry, Row};
use crate::model::Pane;
use crate::ssh;
use crate::state::AppState;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;

pub struct FilesView {
    pane: String,
    state: Entity<AppState>,
    root: PathBuf,
    open: HashSet<PathBuf>,
    cache: HashMap<PathBuf, Vec<Entry>>,
    rows: Vec<Row>,
    dirty: bool,
    selected: Option<PathBuf>,
    hidden: bool,
    scroll: UniformListScrollHandle,
    path: Entity<TextInput>,
    /// The computer whose files these are, when they are not this one's.
    remote: Option<ssh::Target>,
    /// Folders of the other computer being asked for.
    loading: HashSet<PathBuf>,
    /// Why the other computer's files are not shown.
    problem: Option<String>,
    /// Whether the selected thing is a folder (the other computer's files cannot be asked about here).
    selected_dir: bool,
    /// What is picked on the other computer, each with whether it is a folder. A click picks one,
    /// Cmd (Ctrl) adds or removes one, Shift picks the rows from the last click.
    picked: Vec<(PathBuf, bool)>,
    /// What the last thing done said, and whether it went wrong.
    status: Option<(String, bool)>,
    /// How many things are being copied or opened.
    busy: usize,
    _sub: Subscription,
}

/// The name of the last part of a path, for a message.
fn name_of(path: &Path) -> String {
    path.file_name().map_or_else(|| path.to_string_lossy().to_string(), |n| n.to_string_lossy().to_string())
}

/// "notes.txt", or "3 items".
fn what(items: &[(PathBuf, bool)]) -> String {
    match items {
        [(one, _)] => name_of(one),
        many => format!("{} items", many.len()),
    }
}

/// How a folder is written in the path field: `user@host:/path` for another computer.
fn shown_path(remote: &Option<ssh::Target>, root: &Path) -> String {
    match remote {
        Some(t) => format!("{}:{}", t.label(), root.to_string_lossy()),
        None => shorten_home(root),
    }
}

impl FilesView {
    pub fn new(pane: &Pane, state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = PathBuf::from(&pane.target);
        let remote = ssh::Target::from_json(&pane.body);
        let path = cx.new(|cx| TextInput::new(&shown_path(&remote, &root), "Folder", false, false, window, cx));
        let _sub = cx.subscribe_in(&path, window, |this, input, event: &InputEvent, _window, cx| match event {
            InputEvent::Submit(text) => {
                let typed = match &this.remote {
                    Some(t) => {
                        let text = text.trim();
                        let text = text.strip_prefix(&t.label()).and_then(|r| r.strip_prefix(':')).unwrap_or(text);
                        if text.starts_with('/') || text == "~" { PathBuf::from(text) } else { this.root.join(text) }
                    }
                    None => expand_home(text),
                };
                this.go(typed, cx)
            }
            InputEvent::Cancel | InputEvent::Blur(_) => {
                let shown = shown_path(&this.remote, &this.root);
                input.update(cx, |i, cx| i.set_text(&shown, cx));
            }
            _ => {}
        });
        let mut view = Self {
            pane: pane.id.clone(),
            state,
            root,
            open: HashSet::new(),
            cache: HashMap::new(),
            rows: Vec::new(),
            dirty: true,
            selected: None,
            hidden: false,
            scroll: UniformListScrollHandle::new(),
            path,
            remote,
            loading: HashSet::new(),
            problem: None,
            selected_dir: false,
            picked: Vec::new(),
            status: None,
            busy: 0,
            _sub,
        };
        view.connect(cx);
        view
    }

    /// For another computer: finds its home folder, where the pane starts.
    fn connect(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.remote.clone() else { return };
        if !self.root.to_string_lossy().starts_with('~') && !self.root.as_os_str().is_empty() {
            return;
        }
        self.problem = None;
        cx.spawn(async move |this, cx| {
            let found = cx.background_executor().spawn(async move { ssh::home(&target) }).await;
            this.update(cx, |this, cx| match found {
                Ok(home) => this.go(PathBuf::from(home), cx),
                Err(why) => {
                    this.problem = Some(why);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Asks the other computer what is in a folder, in the background.
    fn fetch_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some(target) = self.remote.clone() else { return };
        if !self.loading.insert(dir.clone()) {
            return;
        }
        let hidden = self.hidden;
        cx.spawn(async move |this, cx| {
            let name = dir.to_string_lossy().to_string();
            let asked = name.clone();
            let result = cx.background_executor().spawn(async move { ssh::list(&target, &asked, hidden) }).await;
            this.update(cx, |this, cx| {
                this.loading.remove(&dir);
                match result {
                    Ok(items) => {
                        let base = name.trim_end_matches('/').to_string();
                        let entries = items
                            .into_iter()
                            .map(|i| Entry { path: PathBuf::from(format!("{base}/{}", i.name)), name: i.name, is_dir: i.is_dir })
                            .collect();
                        this.cache.insert(dir, entries);
                    }
                    // A folder that cannot be listed is empty here; the top one failing is the news.
                    Err(why) if dir == this.root => this.problem = Some(why),
                    Err(_) => {
                        this.cache.insert(dir, Vec::new());
                    }
                }
                this.dirty = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Shows another folder. The pane remembers it, so it is the same one on the next start.
    fn go(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        // A folder of another computer cannot be looked at from here: it is asked for when it is shown.
        if self.remote.is_none() && !folder.is_dir() {
            let shown = shorten_home(&self.root);
            self.path.update(cx, |i, cx| i.set_text(&shown, cx));
            return;
        }
        let target = folder.to_string_lossy().to_string();
        let pane = self.pane.clone();
        self.state.update(cx, |s, cx| s.set_pane_target(&pane, &target, cx));
        self.adopt(folder, cx);
    }

    fn adopt(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let shown = shown_path(&self.remote, &folder);
        self.path.update(cx, |i, cx| i.set_text(&shown, cx));
        self.root = folder;
        self.open.clear();
        self.cache.clear();
        self.problem = None;
        self.loading.clear();
        self.selected = None;
        self.picked.clear();
        self.dirty = true;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cache.clear();
        self.problem = None;
        self.loading.clear();
        if self.remote.is_some() && self.root.to_string_lossy().starts_with('~') {
            self.connect(cx);
        }
        self.dirty = true;
        cx.notify();
    }

    /// The folder the pane points at changed somewhere else (it was reopened, or moved here).
    fn sync(&mut self, cx: &mut Context<Self>) {
        let target = self.state.read(cx).find_pane(&self.pane).map(|(w, i)| w.panes[i].target.clone());
        if let Some(target) = target.filter(|t| !t.is_empty() && Path::new(t) != self.root) {
            self.adopt(PathBuf::from(target), cx);
        }
    }

    fn click(&mut self, ix: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else { return };
        let (path, is_dir) = (row.entry.path.clone(), row.entry.is_dir);
        let remote = self.remote.is_some();
        let keys = event.modifiers();
        if self.busy == 0 {
            self.status = None;
        }
        // Several things on the other computer: Cmd (Ctrl) adds or removes one, Shift takes the rows
        // between the last click and this one.
        if remote && keys.secondary() {
            match self.picked.iter().position(|(p, _)| *p == path) {
                Some(at) => {
                    self.picked.remove(at);
                }
                None => self.picked.push((path, is_dir)),
            }
            self.selected = self.picked.last().map(|(p, _)| p.clone());
            self.selected_dir = self.picked.last().is_some_and(|(_, dir)| *dir);
            cx.notify();
            return;
        }
        if remote && keys.shift {
            let from = self.selected.as_ref().and_then(|a| self.rows.iter().position(|r| r.entry.path == *a));
            if let Some(from) = from {
                let (low, high) = (from.min(ix), from.max(ix));
                self.picked = self.rows[low..=high].iter().map(|r| (r.entry.path.clone(), r.entry.is_dir)).collect();
                cx.notify();
                return;
            }
        }
        self.selected = Some(path.clone());
        self.selected_dir = is_dir;
        if remote {
            self.picked = vec![(path.clone(), is_dir)];
        }
        if is_dir {
            if !self.open.remove(&path) {
                self.open.insert(path);
            }
            self.dirty = true;
        } else if event.click_count() >= 2 {
            if remote {
                self.open_picked(cx);
            } else {
                cx.open_with_system(&path);
            }
        }
        cx.notify();
    }

    /// Says how the last thing went; an error stays red until something else is done.
    fn say(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some((text.into(), error));
    }

    /// Does something slow in the background (a copy over the connection) while the pane stays alive,
    /// saying what is going on. `done` gets what `work` found; a failure is said in words.
    fn job<T: Send + 'static>(
        &mut self,
        doing: String,
        work: impl FnOnce() -> Result<T, String> + Send + 'static,
        done: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy += 1;
        self.say(doing, false);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { work() }).await;
            this.update(cx, |this, cx| {
                this.busy -= 1;
                match result {
                    Ok(found) => done(this, found, cx),
                    Err(why) => this.say(why, true),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Opens what is picked: each file is brought over and opened with the program of this computer.
    fn open_picked(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.remote.clone() else { return };
        let files: Vec<PathBuf> = self.picked.iter().filter(|(_, dir)| !dir).map(|(p, _)| p.clone()).collect();
        if files.is_empty() {
            return;
        }
        let shown = what(&files.iter().map(|p| (p.clone(), false)).collect::<Vec<_>>());
        self.job(
            format!("Opening {shown}\u{2026}"),
            move || {
                files.iter().map(|p| ssh::open_copy(&target, &p.to_string_lossy())).collect::<Result<Vec<_>, _>>()
            },
            move |this, copies, cx| {
                for copy in &copies {
                    cx.open_with_system(copy);
                }
                this.say(format!("Opened {shown} as a read-only copy; changes are not sent back."), false);
            },
            cx,
        );
    }

    /// Copies what is on the other computer (files and whole folders) into a folder of this one.
    fn copy_from(&mut self, target: ssh::Target, items: Vec<(PathBuf, bool)>, folder: PathBuf, cx: &mut Context<Self>) {
        if items.is_empty() {
            return;
        }
        let shown = what(&items);
        let here = shorten_home(&folder);
        let into = folder.clone();
        self.job(
            format!("Copying {shown}\u{2026}"),
            move || {
                let mut last = None;
                for (path, is_dir) in &items {
                    let remote = path.to_string_lossy().to_string();
                    let got = if *is_dir { ssh::download_dir(&target, &remote, &into) } else { ssh::download(&target, &remote, &into) };
                    last = Some(got.map_err(|why| format!("{}: {why}", name_of(path)))?);
                }
                Ok(last)
            },
            move |this, last, cx| {
                this.say(format!("Copied {shown} to {here}"), false);
                if this.remote.is_none() {
                    // The folder of this computer that is shown has something new in it.
                    this.refresh(cx);
                } else if let Some(to) = last {
                    cx.reveal_path(&to);
                }
            },
            cx,
        );
    }

    /// Copies what is picked into a folder of this computer.
    fn download_to(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if let Some(target) = self.remote.clone() {
            let items = self.picked.clone();
            self.copy_from(target, items, folder, cx);
        }
    }

    /// Puts what is written in the picked file on the clipboard.
    fn copy_text(&mut self, cx: &mut Context<Self>) {
        let (Some(target), [(path, false)]) = (self.remote.clone(), self.picked.as_slice()) else { return };
        let (remote, name) = (path.to_string_lossy().to_string(), name_of(path));
        self.job(
            format!("Reading {name}\u{2026}"),
            move || ssh::read_text(&target, &remote),
            move |this, text, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                this.say(format!("Copied the text of {name}"), false);
            },
            cx,
        );
    }

    /// The folder that things dropped on the pane go to: the folder that is selected, the one the
    /// selected file is in, or the one the pane shows.
    fn drop_folder(&self) -> PathBuf {
        match &self.selected {
            Some(p) if self.selected_dir => p.clone(),
            Some(p) => p.parent().map_or_else(|| self.root.clone(), Path::to_path_buf),
            None => self.root.clone(),
        }
    }

    /// Copies files and folders of this computer to the other one, into the folder they were dropped on.
    fn upload(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(target) = self.remote.clone() else { return };
        let paths: Vec<PathBuf> = paths.into_iter().filter(|p| p.exists()).collect();
        if paths.is_empty() {
            return;
        }
        let folder = self.drop_folder();
        let mut taken: Vec<String> = self.cache.get(&folder).map(|e| e.iter().map(|e| e.name.clone()).collect()).unwrap_or_default();
        let (shown, there) = (what(&paths.iter().map(|p| (p.clone(), false)).collect::<Vec<_>>()), format!("{}:{}", target.label(), folder.to_string_lossy()));
        let (dir, again) = (folder.to_string_lossy().to_string(), folder.clone());
        if folder != self.root {
            self.open.insert(folder.clone());
        }
        self.job(
            format!("Copying {shown} to the other computer\u{2026}"),
            move || {
                // What went across is shown even when a later one fails.
                let (mut done, mut failed) = (0usize, None);
                for path in &paths {
                    let name = ssh::free_remote_name(&taken, &name_of(path));
                    match ssh::upload(&target, path, &dir, &name) {
                        Ok(()) => {
                            taken.push(name);
                            done += 1;
                        }
                        Err(why) => {
                            failed = Some(format!("{}: {why}", name_of(path)));
                            break;
                        }
                    }
                }
                Ok((done, failed))
            },
            move |this, (done, failed), cx| {
                this.cache.remove(&again);
                this.dirty = true;
                match failed {
                    Some(why) => this.say(if done == 0 { why } else { format!("Copied {done}, then: {why}") }, true),
                    None => this.say(format!("Copied {shown} to {there}"), false),
                }
                cx.notify();
            },
            cx,
        );
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = filetree::parent_of(&self.root) {
            self.go(parent, cx);
        }
    }

    /// What can be done with what is picked on another computer: go into a folder, open files, copy
    /// them (or whole folders) to this computer, copy a file's text, copy the paths.
    fn remote_actions(&self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let picked = self.picked.clone();
        let (many, one_folder) = (picked.len() > 1, picked.len() == 1 && picked[0].1);
        let one_file = picked.len() == 1 && !picked[0].1;
        let has_files = picked.iter().any(|(_, dir)| !dir);
        let paths = picked.iter().map(|(p, _)| p.to_string_lossy().to_string()).collect::<Vec<_>>().join("\n");
        let view = cx.entity();
        let mut bar = div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_center()
            .gap_1()
            .min_h(px(34.))
            .px_2()
            .py_1()
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.))
            .child(div().flex_1().min_w(px(70.)).truncate().text_color(theme.muted_foreground).child(what(&picked)));
        if one_folder {
            let (v, p) = (view.clone(), picked[0].0.clone());
            bar = bar.child(text_button("file-open", "Open here", theme, false, move |cx| {
                let p = p.clone();
                v.update(cx, |v, cx| v.go(p, cx))
            }));
        } else if has_files {
            let v = view.clone();
            bar = bar.child(text_button("file-open", "Open", theme, false, move |cx| v.update(cx, |v, cx| v.open_picked(cx))));
        }
        let (v, w) = (view.clone(), view.clone());
        bar = bar
            .child(text_button("file-download", "Download", theme, false, move |cx| {
                let folder = dirs::download_dir().unwrap_or_else(|| PathBuf::from("."));
                v.update(cx, |v, cx| v.download_to(folder, cx))
            }))
            .child(text_button("file-copy-to", "Copy to\u{2026}", theme, false, move |cx| {
                w.update(cx, |_, cx| pick_folder(cx, |v: &mut FilesView, folder, cx| v.download_to(folder, cx)))
            }));
        if one_file {
            let v = view.clone();
            bar = bar.child(text_button("file-copy-text", "Copy text", theme, false, move |cx| v.update(cx, |v, cx| v.copy_text(cx))));
        }
        bar.child(text_button("file-copy-path", if many { "Copy paths" } else { "Copy path" }, theme, false, move |cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(paths.clone()))
        }))
    }

    /// What the last copy or open said: grey while it goes, red when it failed.
    fn status_line(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (text, failed) = self.status.clone()?;
        let view = cx.entity();
        let color = if failed { gpui::hsla(0.98, 0.8, 0.62, 1.0) } else { theme.muted_foreground };
        Some(
            div()
                .flex()
                .flex_none()
                .items_start()
                .gap_1()
                .px_2()
                .py_1()
                .border_t_1()
                .border_color(theme.border)
                .text_size(px(12.))
                .text_color(color)
                .child(div().flex_1().min_w(px(0.)).child(text))
                .when(self.busy == 0, |d| {
                    d.child(mini_icon_button("status-close", Icon::X, "Dismiss", theme, move |cx| {
                        view.update(cx, |v, cx| {
                            v.status = None;
                            cx.notify();
                        })
                    }))
                }),
        )
    }

    /// What can be done with the selected thing on this computer.
    fn actions(&self, selected: &Path, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        let is_dir = selected.is_dir();
        let name = selected.file_name().map_or_else(|| selected.to_string_lossy().to_string(), |n| n.to_string_lossy().to_string());
        let (open_path, reveal_path, copy_path) = (selected.to_path_buf(), selected.to_path_buf(), selected.to_path_buf());
        let state = self.state.clone();
        let folder = if is_dir { selected.to_path_buf() } else { selected.parent().unwrap_or(&self.root).to_path_buf() };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(px(34.))
            .px_2()
            .border_t_1()
            .border_color(theme.border)
            .text_size(px(12.))
            .child(div().flex_1().min_w(px(0.)).truncate().text_color(theme.muted_foreground).child(name))
            .child(text_button("file-open", if is_dir { "Open here" } else { "Open" }, theme, false, {
                let view = cx.entity();
                move |cx| {
                    if open_path.is_dir() {
                        let p = open_path.clone();
                        view.update(cx, |v, cx| v.go(p, cx));
                    } else {
                        cx.open_with_system(&open_path);
                    }
                }
            }))
            .child(text_button("file-reveal", if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Explorer" }, theme, false, move |cx| {
                cx.reveal_path(&reveal_path)
            }))
            .child(mini_icon_button("file-copy", Icon::Copy, "Copy the path", theme, move |cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copy_path.to_string_lossy().to_string()))
            }))
            .child(mini_icon_button("file-terminal", Icon::TerminalWindow, "New terminal here", theme, move |cx| {
                let folder = folder.clone();
                state.update(cx, |s, cx| s.add_terminal_in(&folder, cx))
            }))
    }
}

impl Render for FilesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync(cx);
        let theme = cx.global::<Theme>().clone();
        let remote = self.remote.is_some();
        // Another computer's folders are not on this disk: they are there when they have been asked for.
        let waiting = remote && self.problem.is_none() && self.root.to_string_lossy().starts_with('~');
        let exists = remote || self.root.is_dir();
        if self.dirty {
            self.rows = if remote {
                if waiting || self.problem.is_some() {
                    Vec::new()
                } else {
                    let mut wanted: Vec<PathBuf> = Vec::new();
                    let rows = filetree::flatten_with(&self.root, &self.open, &mut self.cache, &mut |dir| {
                        wanted.push(dir.to_path_buf());
                        None
                    });
                    for dir in wanted {
                        self.fetch_dir(dir, cx);
                    }
                    rows
                }
            } else if exists {
                filetree::flatten(&self.root, &self.open, &mut self.cache, self.hidden)
            } else {
                Vec::new()
            };
            self.dirty = false;
        }

        let view = cx.entity();
        let (up_view, hidden_view, refresh_view, pick_view) = (view.clone(), view.clone(), view.clone(), view);
        let toolbar = bar(&theme)
            .child(mini_icon_button("files-up", Icon::ArrowUp, "Folder above", &theme, move |cx| {
                up_view.update(cx, |v, cx| v.up(cx))
            }))
            .child(div().flex_1().min_w(px(0.)).child(self.path.clone()))
            .child(mini_icon_button(
                "files-hidden",
                Icon::Eye,
                if self.hidden { "Hide hidden files" } else { "Show hidden files" },
                &theme,
                move |cx| {
                    hidden_view.update(cx, |v, cx| {
                        v.hidden = !v.hidden;
                        v.refresh(cx);
                    })
                },
            ))
            .child(mini_icon_button("files-refresh", Icon::Refresh, "Read the folder again", &theme, move |cx| {
                refresh_view.update(cx, |v, cx| v.refresh(cx))
            }))
            .when(!remote, |bar| {
                bar.child(mini_icon_button("files-pick", Icon::FolderOpen, "Choose a folder", &theme, move |cx| {
                    pick_view.update(cx, |_, cx| pick_folder(cx, |v: &mut FilesView, folder, cx| v.go(folder, cx)))
                }))
            });

        let retry = cx.entity();
        let body = if let Some(why) = self.problem.clone() {
            message(&theme, Icon::Folder, "This computer's files cannot be shown", why).child(text_button(
                "files-retry",
                "Try again",
                &theme,
                true,
                move |cx| retry.update(cx, |v, cx| v.refresh(cx)),
            ))
        } else if waiting {
            message(&theme, Icon::Folder, "Connecting\u{2026}", self.remote.as_ref().map(|t| t.label()).unwrap_or_default())
        } else if !exists {
            let view = cx.entity();
            message(&theme, Icon::Folder, "This folder is not there", shorten_home(&self.root)).child(text_button(
                "files-choose",
                "Choose a folder",
                &theme,
                true,
                move |cx| view.update(cx, |_, cx| pick_folder(cx, |v: &mut FilesView, folder, cx| v.go(folder, cx))),
            ))
        } else if self.rows.is_empty() && remote && (self.loading.contains(&self.root) || !self.cache.contains_key(&self.root)) {
            message(&theme, Icon::Folder, "Reading\u{2026}", self.remote.as_ref().map(|t| t.label()).unwrap_or_default())
        } else if self.rows.is_empty() {
            message(&theme, Icon::Folder, "Nothing here", "This folder is empty.")
        } else {
            let fg = theme.foreground;
            let (muted, primary) = (theme.muted_foreground, theme.primary);
            let selected_bg = theme.primary.opacity(0.16);
            let hover_bg = theme.accent.opacity(0.7);
            div().flex_1().min_h(px(0.)).child(
                uniform_list(
                    "files",
                    self.rows.len(),
                    cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .filter_map(|ix| this.rows.get(ix).cloned().map(|row| (ix, row)))
                            .map(|(ix, row)| {
                                let is_selected = this.selected.as_ref() == Some(&row.entry.path) || this.picked.iter().any(|(p, _)| *p == row.entry.path);
                                let drag = PathDrag {
                                    path: row.entry.path.clone(),
                                    label: row.entry.name.clone(),
                                    is_dir: row.entry.is_dir,
                                    computer: this.remote.clone(),
                                };
                                let (glyph, glyph_color) =
                                    if row.entry.is_dir { (Icon::Folder, primary) } else { (Icon::File, muted) };
                                div()
                                    .id(("file-row", ix))
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .h(px(24.))
                                    .pl(px(8. + 14. * row.depth as f32))
                                    .pr_2()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .text_color(fg)
                                    .when(is_selected, |d| d.bg(selected_bg))
                                    .hover(move |s| s.bg(hover_bg))
                                    .child(div().w(px(12.)).flex_none().text_color(muted).when(row.entry.is_dir, |d| {
                                        if row.loading {
                                            d.child("\u{2026}")
                                        } else {
                                            d.child(icon(if row.open { Icon::CaretDown } else { Icon::CaretRight }, 12., muted))
                                        }
                                    }))
                                    .child(icon(glyph, 15., glyph_color))
                                    .child(
                                        div()
                                            .min_w(px(0.))
                                            .truncate()
                                            .font_weight(if row.entry.is_dir { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                            .child(row.entry.name.clone()),
                                    )
                                    .on_click(cx.listener(move |this, ev: &ClickEvent, _, cx| this.click(ix, ev, cx)))
                                    .on_drag(drag, |drag, _, _, cx| {
                                        cx.new(|_| DragGhost { label: drag.label.clone(), color: gpui::hsla(0.5, 0.8, 0.6, 1.0) })
                                    })
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(self.scroll.clone())
                .size_full(),
            )
        };

        let footer = if remote {
            (!self.picked.is_empty()).then(|| self.remote_actions(&theme, cx))
        } else {
            self.selected.clone().filter(|p| p.exists()).map(|p| self.actions(&p, &theme, cx))
        };
        let status = self.status_line(&theme, cx);
        let lit = theme.primary;
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            // Things dropped here are copied across: onto the other computer's files from the desktop or
            // from this computer's files; onto this computer's files from the other computer's.
            .when(remote, |d| {
                d.drag_over::<ExternalPaths>(move |s, _, _, _| s.bg(lit.opacity(0.08)))
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.upload(paths.paths().to_vec(), cx)))
                    .drag_over::<PathDrag>(move |s, drag, _, _| if drag.computer.is_none() { s.bg(lit.opacity(0.08)) } else { s })
                    .on_drop(cx.listener(|this, drag: &PathDrag, _, cx| {
                        if drag.computer.is_none() {
                            this.upload(vec![drag.path.clone()], cx);
                        }
                    }))
            })
            .when(!remote, |d| {
                d.drag_over::<PathDrag>(move |s, drag, _, _| if drag.computer.is_some() { s.bg(lit.opacity(0.08)) } else { s })
                    .on_drop(cx.listener(|this, drag: &PathDrag, _, cx| {
                        if let Some(computer) = drag.computer.clone() {
                            let folder = match &this.selected {
                                Some(p) if p.is_dir() => p.clone(),
                                Some(p) => p.parent().map_or_else(|| this.root.clone(), Path::to_path_buf),
                                None => this.root.clone(),
                            };
                            this.copy_from(computer, vec![(drag.path.clone(), drag.is_dir)], folder, cx);
                        }
                    }))
            })
            .child(toolbar)
            .child(body)
            .children(status)
            .children(footer)
    }
}

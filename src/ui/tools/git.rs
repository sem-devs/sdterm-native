//! The git pane: what changed in a project, its history, and the diff of whatever you click.
//!
//! It only looks, apart from staging and unstaging a file: nothing here can lose work. The state is
//! read again every few seconds while the pane is on screen, so it follows what a terminal beside
//! it does.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{Context, Entity, FontWeight, Render, Subscription, Task, UniformListScrollHandle, Window, div, px, uniform_list};

use super::super::parts::{Icon, icon, mini_icon_button, mix, text_button};
use super::{bar, expand_home, message, pick_folder, shorten_home};
use crate::gitinfo::{self, Change, Commit, Line, Snapshot};
use crate::model::Pane;
use crate::state::AppState;
use crate::text_input::{InputEvent, TextInput};
use crate::theme::Theme;

/// How often the pane looks again while it is showing.
const POLL: Duration = Duration::from_secs(3);
/// Past this long without being drawn, the pane is hidden and stops looking.
const HIDDEN_AFTER: Duration = Duration::from_secs(8);
/// The most files listed; a repository with thousands of untracked files lists the first of them.
const MAX_CHANGES: usize = 400;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Changes,
    History,
}

/// What the diff area shows.
#[derive(Clone, PartialEq)]
enum Pick {
    /// A file, as staged or as changed in the folder.
    File { path: String, staged: bool },
    Commit(String),
}

pub struct GitView {
    pane: String,
    state: Entity<AppState>,
    dir: PathBuf,
    path: Entity<TextInput>,
    tab: Tab,
    loaded: Option<Result<Snapshot, String>>,
    picked: Option<Pick>,
    diff: Vec<(Line, String)>,
    scroll: UniformListScrollHandle,
    last_drawn: Instant,
    busy: bool,
    again: bool,
    _poll: Task<()>,
    _sub: Subscription,
}

impl GitView {
    pub fn new(pane: &Pane, state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dir = PathBuf::from(&pane.target);
        let path = cx.new(|cx| TextInput::new(&shorten_home(&dir), "Repository folder", false, false, window, cx));
        let _sub = cx.subscribe_in(&path, window, |this, input, event: &InputEvent, _window, cx| match event {
            InputEvent::Submit(text) => this.go(expand_home(text), cx),
            InputEvent::Cancel | InputEvent::Blur(_) => {
                let shown = shorten_home(&this.dir);
                input.update(cx, |i, cx| i.set_text(&shown, cx));
            }
            _ => {}
        });
        let _poll = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(POLL).await;
                let alive = this.update(cx, |this, cx| {
                    if this.last_drawn.elapsed() < HIDDEN_AFTER {
                        this.refresh(cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        });
        let mut view = Self {
            pane: pane.id.clone(),
            state,
            dir,
            path,
            tab: Tab::Changes,
            loaded: None,
            picked: None,
            diff: Vec::new(),
            scroll: UniformListScrollHandle::new(),
            last_drawn: Instant::now(),
            busy: false,
            again: false,
            _poll,
            _sub,
        };
        view.refresh(cx);
        view
    }

    fn go(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if !folder.is_dir() {
            let shown = shorten_home(&self.dir);
            self.path.update(cx, |i, cx| i.set_text(&shown, cx));
            return;
        }
        let target = folder.to_string_lossy().to_string();
        let pane = self.pane.clone();
        self.state.update(cx, |s, cx| s.set_pane_target(&pane, &target, cx));
        self.adopt(folder, cx);
    }

    fn adopt(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let shown = shorten_home(&folder);
        self.path.update(cx, |i, cx| i.set_text(&shown, cx));
        self.dir = folder;
        self.loaded = None;
        self.picked = None;
        self.diff.clear();
        self.refresh(cx);
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let target = self.state.read(cx).find_pane(&self.pane).map(|(w, i)| w.panes[i].target.clone());
        if let Some(target) = target.filter(|t| !t.is_empty() && Path::new(t) != self.dir) {
            self.adopt(PathBuf::from(target), cx);
        }
    }

    /// Reads the repository again, away from the interface. One read at a time: if one is running,
    /// another follows it.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            self.again = true;
            return;
        }
        self.busy = true;
        let dir = self.dir.clone();
        let want_log = self.tab == Tab::History;
        let picked = self.picked.clone();
        let status_of_picked = |snap: &Snapshot, path: &str| snap.status.changes.iter().find(|c| c.path == path).cloned();
        cx.spawn(async move |this, cx| {
            let (snap, diff) = cx
                .background_executor()
                .spawn(async move {
                    let snap = gitinfo::load(&dir, want_log);
                    let diff = match (&snap, &picked) {
                        (Ok(snap), Some(Pick::File { path, staged })) => status_of_picked(snap, path)
                            .map(|change| gitinfo::diff_of(&dir, &change, *staged)),
                        (Ok(_), Some(Pick::Commit(hash))) => Some(gitinfo::show_commit(&dir, hash)),
                        _ => None,
                    };
                    (snap, diff)
                })
                .await;
            this.update(cx, |this, cx| {
                this.busy = false;
                let changed = match (&this.loaded, &snap) {
                    (Some(Ok(old)), Ok(new)) => {
                        old.status != new.status || (this.tab == Tab::History && old.log != new.log)
                    }
                    _ => true,
                };
                // Keep the history already read when only the changes were looked at.
                let snap = match (snap, &this.loaded) {
                    (Ok(mut new), Some(Ok(old))) if !want_log => {
                        new.log = old.log.clone();
                        Ok(new)
                    }
                    (other, _) => other,
                };
                if changed {
                    this.loaded = Some(snap);
                }
                match diff {
                    Some(text) => {
                        let lines = gitinfo::classify_diff(&text);
                        if lines != this.diff {
                            this.diff = lines;
                            changed_notify(cx);
                        }
                    }
                    None if this.picked.is_some() && this.diff.is_empty() => {}
                    None if this.picked.is_some() => {
                        // The file is not changed any more: nothing left to show.
                        this.picked = None;
                        this.diff.clear();
                    }
                    None => {}
                }
                if changed {
                    cx.notify();
                }
                if std::mem::take(&mut this.again) {
                    this.refresh(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn pick(&mut self, pick: Pick, cx: &mut Context<Self>) {
        self.picked = Some(pick);
        self.diff.clear();
        self.refresh(cx);
        cx.notify();
    }

    fn set_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.picked = None;
            self.diff.clear();
            self.refresh(cx);
            cx.notify();
        }
    }

    fn stage(&mut self, path: String, staged: bool, cx: &mut Context<Self>) {
        let dir = self.dir.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { if staged { gitinfo::unstage(&dir, &path) } else { gitinfo::stage(&dir, &path) } })
                .await;
            this.update(cx, |this, cx| {
                if let Err(err) = result {
                    eprintln!("git: {err}");
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }
}

fn changed_notify<T: 'static>(cx: &mut Context<T>) {
    cx.notify();
}

/// The letter and color that say what happened to a file.
fn badge(code: char, theme: &Theme) -> (char, gpui::Hsla) {
    let color = match code {
        'A' | '?' => gpui::hsla(0.38, 0.62, 0.55, 1.0),
        'D' => gpui::hsla(0.99, 0.75, 0.62, 1.0),
        'R' | 'C' => gpui::hsla(0.75, 0.6, 0.7, 1.0),
        'U' => gpui::hsla(0.08, 0.9, 0.6, 1.0),
        'M' => gpui::hsla(0.12, 0.75, 0.6, 1.0),
        _ => theme.muted_foreground,
    };
    (if code == '?' { 'U' } else { code }, color)
}

impl Render for GitView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.last_drawn = Instant::now();
        self.sync(cx);
        let theme = cx.global::<Theme>().clone();
        let (fg, muted) = (theme.foreground, theme.muted_foreground);
        let view = cx.entity();

        let (refresh_view, pick_view) = (view.clone(), view.clone());
        let mut toolbar = bar(&theme);
        if let Some(Ok(snap)) = &self.loaded {
            let status = &snap.status;
            toolbar = toolbar.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .h(px(22.))
                    .rounded_md()
                    .bg(theme.primary.opacity(0.14))
                    .text_color(theme.primary)
                    .font_weight(FontWeight::MEDIUM)
                    .child(icon(Icon::GitBranch, 13., theme.primary))
                    .child(status.branch.clone())
                    .when(status.ahead > 0, |d| d.child(format!("\u{2191}{}", status.ahead)))
                    .when(status.behind > 0, |d| d.child(format!("\u{2193}{}", status.behind))),
            );
        }
        toolbar = toolbar
            .child(div().flex_1().min_w(px(0.)).child(self.path.clone()))
            .child(mini_icon_button("git-refresh", Icon::Refresh, "Read it again", &theme, move |cx| {
                refresh_view.update(cx, |v, cx| v.refresh(cx))
            }))
            .child(mini_icon_button("git-pick", Icon::FolderOpen, "Choose a folder", &theme, move |cx| {
                pick_view.update(cx, |_, cx| pick_folder(cx, |v: &mut GitView, folder, cx| v.go(folder, cx)))
            }));

        let choose = {
            let view = view.clone();
            text_button("git-choose", "Choose a folder", &theme, true, move |cx| {
                view.update(cx, |_, cx| pick_folder(cx, |v: &mut GitView, folder, cx| v.go(folder, cx)))
            })
        };

        let body = match &self.loaded {
            None => message(&theme, Icon::GitBranch, "Reading the repository\u{2026}", ""),
            Some(Err(err)) => {
                let (title, detail) = if err.contains("not a git repository") {
                    ("Not a git repository".to_string(), shorten_home(&self.dir))
                } else {
                    ("Git could not read this folder".to_string(), err.clone())
                };
                message(&theme, Icon::GitBranch, title, detail).child(choose)
            }
            Some(Ok(snap)) => {
                let staged: Vec<&Change> = snap.status.changes.iter().filter(|c| c.is_staged()).collect();
                let unstaged: Vec<&Change> = snap.status.changes.iter().filter(|c| c.is_unstaged()).collect();
                let count = snap.status.changes.len();

                let tab = |id: &'static str, label: String, tab: Tab, view: Entity<GitView>, current: Tab| {
                    div()
                        .id(id)
                        .px_2()
                        .h(px(28.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .border_b_2()
                        .border_color(if current == tab { theme.primary } else { gpui::transparent_black() })
                        .text_color(if current == tab { fg } else { muted })
                        .font_weight(if current == tab { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                        .child(label)
                        .on_click(move |_, _, cx| view.update(cx, |v, cx| v.set_tab(tab, cx)))
                };
                let tabs = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .px_1()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_size(px(12.))
                    .child(tab("git-tab-changes", format!("Changes ({count})"), Tab::Changes, view.clone(), self.tab))
                    .child(tab("git-tab-history", "History".to_string(), Tab::History, view.clone(), self.tab));

                let list = if self.tab == Tab::Changes {
                    if count == 0 {
                        message(&theme, Icon::Check, "Nothing to commit", "Everything is as it was at the last commit.")
                            .into_any_element()
                    } else {
                        let section = |title: String| {
                            div()
                                .px_2()
                                .pt_2()
                                .pb_1()
                                .text_size(px(11.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(muted)
                                .child(title)
                        };
                        let mut rows = div().id("git-changes").flex().flex_col().flex_1().min_h(px(0.)).overflow_y_scroll();
                        let mut shown = 0;
                        for (title, items, is_staged) in
                            [("Staged", &staged, true), ("Changes", &unstaged, false)]
                        {
                            if items.is_empty() {
                                continue;
                            }
                            rows = rows.child(section(format!("{title} ({})", items.len())));
                            for change in items.iter() {
                                if shown >= MAX_CHANGES {
                                    break;
                                }
                                shown += 1;
                                let code = if change.is_conflict() { 'U' } else if is_staged { change.staged } else { change.work };
                                let (letter, color) = badge(code, &theme);
                                let is_picked = self.picked
                                    == Some(Pick::File { path: change.path.clone(), staged: is_staged });
                                let (pick_view, stage_view) = (view.clone(), view.clone());
                                let (pick_path, stage_path) = (change.path.clone(), change.path.clone());
                                let (name, folder) = match change.path.rsplit_once('/') {
                                    Some((dir, name)) => (name.to_string(), format!("{dir}/")),
                                    None => (change.path.clone(), String::new()),
                                };
                                let hover_bg = theme.accent.opacity(0.7);
                                rows = rows.child(
                                    div()
                                        .id(gpui::SharedString::from(format!("git-file-{is_staged}-{}", change.path)))
                                        .group("git-row")
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .h(px(26.))
                                        .px_2()
                                        .cursor_pointer()
                                        .when(is_picked, |d| d.bg(theme.primary.opacity(0.16)))
                                        .hover(move |s| s.bg(hover_bg))
                                        .text_size(px(13.))
                                        .child(div().w(px(12.)).flex_none().text_color(color).font_weight(FontWeight::BOLD).child(letter.to_string()))
                                        .child(div().flex_1().min_w(px(0.)).truncate().child(name).child(
                                            div().text_color(muted).text_size(px(11.)).ml_1().child(folder),
                                        ))
                                        .child(mini_icon_button(
                                            gpui::SharedString::from(format!("git-stage-{is_staged}-{}", change.path)),
                                            if is_staged { Icon::Minus } else { Icon::Plus },
                                            if is_staged { "Take it out of the next commit" } else { "Add it to the next commit" },
                                            &theme,
                                            move |cx| {
                                                let path = stage_path.clone();
                                                stage_view.update(cx, |v, cx| v.stage(path, is_staged, cx))
                                            },
                                        ))
                                        .on_click(move |_, _, cx| {
                                            let pick = Pick::File { path: pick_path.clone(), staged: is_staged };
                                            pick_view.update(cx, |v, cx| v.pick(pick, cx))
                                        }),
                                );
                            }
                        }
                        rows.into_any_element()
                    }
                } else if snap.log.is_empty() {
                    message(&theme, Icon::GitBranch, "No commits yet", "The history appears after the first commit.")
                        .into_any_element()
                } else {
                    let commits: Vec<Commit> = snap.log.clone();
                    let picked = self.picked.clone();
                    let (fg, muted, primary) = (fg, muted, theme.primary);
                    let selected_bg = theme.primary.opacity(0.16);
                    let hover_bg = theme.accent.opacity(0.7);
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .child(
                            uniform_list(
                                "git-log",
                                commits.len(),
                                cx.processor(move |_this, range: std::ops::Range<usize>, _window, cx| {
                                    range
                                        .filter_map(|ix| commits.get(ix).cloned().map(|c| (ix, c)))
                                        .map(|(ix, c)| {
                                            let is_picked = picked == Some(Pick::Commit(c.hash.clone()));
                                            let hash = c.hash.clone();
                                            div()
                                                .id(("commit", ix))
                                                .flex()
                                                .items_center()
                                                .gap_2()
                                                .h(px(30.))
                                                .px_2()
                                                .cursor_pointer()
                                                .text_size(px(13.))
                                                .text_color(fg)
                                                .when(is_picked, |d| d.bg(selected_bg))
                                                .hover(move |s| s.bg(hover_bg))
                                                .child(div().flex_none().font_family("Geist Mono").text_size(px(12.)).text_color(primary).child(c.hash.clone()))
                                                .child(div().flex_1().min_w(px(0.)).truncate().child(c.subject.clone()))
                                                .children(c.refs.iter().take(2).map(|r| {
                                                    div()
                                                        .flex_none()
                                                        .px_1()
                                                        .rounded(px(4.))
                                                        .bg(primary.opacity(0.14))
                                                        .text_size(px(11.))
                                                        .text_color(primary)
                                                        .child(r.clone())
                                                }))
                                                .child(div().flex_none().text_size(px(11.)).text_color(muted).child(format!("{} \u{b7} {}", c.author, c.when)))
                                                .on_click(cx.listener(move |this, _, _, cx| this.pick(Pick::Commit(hash.clone()), cx)))
                                        })
                                        .collect::<Vec<_>>()
                                }),
                            )
                            .size_full(),
                        )
                        .into_any_element()
                };

                let diff_lines = self.diff.clone();
                let added = gpui::hsla(0.38, 0.55, 0.5, 0.16);
                let removed = gpui::hsla(0.99, 0.65, 0.55, 0.16);
                let diff = if self.picked.is_none() {
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(if self.tab == Tab::Changes { "Click a file to see what changed" } else { "Click a commit to see what it did" })
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h(px(0.))
                        .font_family("Geist Mono")
                        .text_size(px(12.))
                        .child(
                            uniform_list(
                                "git-diff",
                                diff_lines.len(),
                                move |range, _window, _cx| {
                                    range
                                        .filter_map(|ix| diff_lines.get(ix).cloned())
                                        .map(|(kind, text)| {
                                            let (bg, color) = match kind {
                                                Line::Added => (Some(added), fg),
                                                Line::Removed => (Some(removed), fg),
                                                Line::Hunk => (Some(primary_tint(fg)), muted),
                                                Line::Meta => (None, muted),
                                                Line::Context => (None, fg),
                                            };
                                            div()
                                                .h(px(17.))
                                                .px_2()
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_color(color)
                                                .when_some(bg, |d, bg| d.bg(bg))
                                                .child(if text.is_empty() { " ".to_string() } else { text })
                                        })
                                        .collect::<Vec<_>>()
                                },
                            )
                            .track_scroll(self.scroll.clone())
                            .size_full(),
                        )
                        .into_any_element()
                };

                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(tabs)
                    .child(div().flex().flex_col().flex_basis(gpui::relative(0.42)).min_h(px(0.)).flex_grow().child(list))
                    .child(div().h(px(1.)).flex_none().bg(mix(theme.background, theme.foreground, 0.12)))
                    .child(div().flex().flex_col().flex_basis(gpui::relative(0.58)).min_h(px(0.)).flex_grow().child(diff))
            }
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(fg)
            .child(toolbar)
            .child(div().flex_1().min_h(px(0.)).child(body))
    }
}

fn primary_tint(fg: gpui::Hsla) -> gpui::Hsla {
    fg.opacity(0.07)
}

//! The files pane: the folder tree of a project, beside its terminals.
//!
//! Click a folder to open or close it, double-click a file to open it with its own program, drag a
//! file onto a terminal to type its path there.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    ClickEvent, ClipboardItem, Context, Entity, FontWeight, Render, Subscription, UniformListScrollHandle, Window,
    div, px, uniform_list,
};

use super::super::parts::{DragGhost, Icon, PathDrag, icon, mini_icon_button, text_button};
use super::{bar, expand_home, message, pick_folder, shorten_home};
use crate::filetree::{self, Entry, Row};
use crate::model::Pane;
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
    _sub: Subscription,
}

impl FilesView {
    pub fn new(pane: &Pane, state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let root = PathBuf::from(&pane.target);
        let path = cx.new(|cx| TextInput::new(&shorten_home(&root), "Folder", false, false, window, cx));
        let _sub = cx.subscribe_in(&path, window, |this, input, event: &InputEvent, _window, cx| match event {
            InputEvent::Submit(text) => this.go(expand_home(text), cx),
            InputEvent::Cancel | InputEvent::Blur(_) => {
                let shown = shorten_home(&this.root);
                input.update(cx, |i, cx| i.set_text(&shown, cx));
            }
            _ => {}
        });
        Self {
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
            _sub,
        }
    }

    /// Shows another folder. The pane remembers it, so it is the same one on the next start.
    fn go(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        if !folder.is_dir() {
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
        let shown = shorten_home(&folder);
        self.path.update(cx, |i, cx| i.set_text(&shown, cx));
        self.root = folder;
        self.open.clear();
        self.cache.clear();
        self.selected = None;
        self.dirty = true;
        cx.notify();
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.cache.clear();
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
        let path = row.entry.path.clone();
        self.selected = Some(path.clone());
        if row.entry.is_dir {
            if !self.open.remove(&path) {
                self.open.insert(path);
            }
            self.dirty = true;
        } else if event.click_count() >= 2 {
            cx.open_with_system(&path);
        }
        cx.notify();
    }

    fn up(&mut self, cx: &mut Context<Self>) {
        if let Some(parent) = filetree::parent_of(&self.root) {
            self.go(parent, cx);
        }
    }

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
        let exists = self.root.is_dir();
        if self.dirty {
            self.rows = if exists {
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
            .child(mini_icon_button("files-pick", Icon::FolderOpen, "Choose a folder", &theme, move |cx| {
                pick_view.update(cx, |_, cx| pick_folder(cx, |v: &mut FilesView, folder, cx| v.go(folder, cx)))
            }));

        let body = if !exists {
            let view = cx.entity();
            message(&theme, Icon::Folder, "This folder is not there", shorten_home(&self.root)).child(text_button(
                "files-choose",
                "Choose a folder",
                &theme,
                true,
                move |cx| view.update(cx, |_, cx| pick_folder(cx, |v: &mut FilesView, folder, cx| v.go(folder, cx))),
            ))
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
                                let is_selected = this.selected.as_ref() == Some(&row.entry.path);
                                let drag = PathDrag { path: row.entry.path.clone(), label: row.entry.name.clone() };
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
                                    .child(div().w(px(12.)).flex_none().when(row.entry.is_dir, |d| {
                                        d.child(icon(
                                            if row.open { Icon::CaretDown } else { Icon::CaretRight },
                                            12.,
                                            muted,
                                        ))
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

        let footer = self.selected.clone().filter(|p| p.exists()).map(|p| self.actions(&p, &theme, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background)
            .text_color(theme.foreground)
            .child(toolbar)
            .child(body)
            .children(footer)
    }
}

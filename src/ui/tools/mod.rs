//! The panes that are not terminals: files, notes, git and web. Each is a view of its own that keeps
//! what it needs (which folders are open, which file is selected) and reads what it points at from
//! the pane in the shared state, so it can be closed and brought back from the Recent list.

pub mod files;
pub mod git;
pub mod notes;
pub mod web;

use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyView, App, AppContext, Context, Entity, PathPromptOptions, SharedString, Window, div, px,
};

use super::parts::{Icon, icon, mix};
use crate::model::{Pane, PaneKind};
use crate::state::AppState;
use crate::theme::Theme;

/// The view of a pane that is not a terminal.
pub struct Tool {
    pub kind: PaneKind,
    pub view: AnyView,
    /// The native page of a web pane, so the window can hide it when it must not show.
    pub web: Option<Rc<web::WebSlot>>,
}

/// The view for a pane, or none for a terminal (its view is the shell's).
pub fn create(pane: &Pane, state: &Entity<AppState>, window: &mut Window, cx: &mut App) -> Option<Tool> {
    let (view, web): (AnyView, Option<Rc<web::WebSlot>>) = match pane.kind {
        PaneKind::Terminal => return None,
        PaneKind::Files => (cx.new(|cx| files::FilesView::new(pane, state.clone(), window, cx)).into(), None),
        PaneKind::Git => (cx.new(|cx| git::GitView::new(pane, state.clone(), window, cx)).into(), None),
        PaneKind::Notes => (cx.new(|cx| notes::NotesView::new(pane, state.clone(), window, cx)).into(), None),
        PaneKind::Web => {
            let slot = web::new_slot();
            let view = cx.new(|cx| web::WebPane::new(pane, state.clone(), slot.clone(), window, cx));
            (view.into(), Some(slot))
        }
    };
    Some(Tool { kind: pane.kind, view, web })
}

/// The strip at the top of a tool pane.
pub fn bar(theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .h(px(34.))
        .px_2()
        .border_b_1()
        .border_color(theme.border)
        .bg(mix(theme.background, theme.foreground, 0.025))
        .text_size(px(12.))
}

/// A short message in the middle of a pane, with room for a button under it.
pub fn message(theme: &Theme, glyph: Icon, title: impl Into<SharedString>, detail: impl Into<SharedString>) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .p_4()
        .text_color(theme.muted_foreground)
        .child(icon(glyph, 28., theme.muted_foreground.opacity(0.7)))
        .child(div().text_size(px(13.)).text_color(theme.foreground).child(title.into()))
        .child(div().text_size(px(12.)).max_w(px(320.)).text_center().child(detail.into()))
}

/// Asks for a folder with the system's dialog and hands it to `then`.
pub fn pick_folder<T: 'static>(
    cx: &mut Context<T>,
    then: impl Fn(&mut T, PathBuf, &mut Context<T>) + 'static,
) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Choose".into()),
    });
    cx.spawn(async move |this, cx| {
        if let Ok(Ok(Some(paths))) = chosen.await {
            if let Some(folder) = paths.into_iter().next() {
                this.update(cx, |this, cx| then(this, folder, cx)).ok();
            }
        }
    })
    .detach();
}

/// `~` and `~/x` in a path the user typed.
pub fn expand_home(text: &str) -> PathBuf {
    let text = text.trim();
    if let Some(home) = dirs::home_dir() {
        if text == "~" {
            return home;
        }
        if let Some(rest) = text.strip_prefix("~/") {
            return home.join(rest);
        }
    }
    PathBuf::from(text)
}

/// A path as the user would write it: under the home folder it starts with `~`.
pub fn shorten_home(path: &std::path::Path) -> String {
    match dirs::home_dir().and_then(|h| path.strip_prefix(&h).ok().map(|r| r.to_path_buf())) {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_string(),
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => path.to_string_lossy().to_string(),
    }
}

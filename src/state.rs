//! The state of the app: workspaces, terminals, which shell is running where.
//!
//! One shared object that every view reads. Every change goes through a method here, which keeps
//! the shells in step with the data (park stops them, launch starts them, closing a terminal ends
//! its shell) and schedules a save.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{AnyWindowHandle, App, AppContext, Context, Entity, Task};

use crate::activity;
use crate::layout;
use crate::metrics::WidgetKind;
use crate::resources::ResourceFeed;
use crate::model::{
    FreeRect, LayoutId, PANE_COLORS, Pane, PaneColor, PaneKind, PersistedWorkspaces, RECENT_LIMIT, RecentPane,
    Settings, StoreData, Workspace, new_id,
};
use crate::session::{self, Session};
use crate::updater::{self, Offer, UpdateStatus};
use crate::store;
use crate::theme::Theme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsSection {
    Appearance,
    Terminal,
    Workspaces,
    Resources,
    Updates,
    Shortcuts,
    About,
}

pub const SETTINGS_SECTIONS: [(SettingsSection, &str); 7] = [
    (SettingsSection::Appearance, "Appearance"),
    (SettingsSection::Terminal, "Terminal"),
    (SettingsSection::Workspaces, "Workspaces"),
    (SettingsSection::Resources, "Resources"),
    (SettingsSection::Updates, "Updates"),
    (SettingsSection::Shortcuts, "Shortcuts"),
    (SettingsSection::About, "About"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Terminals,
    Settings,
    /// The 3D office: a desk for every terminal, a person at every one with a program running.
    Office,
}

/// Something being renamed or written in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    WorkspaceName(String),
    /// The name, note and color of a terminal, edited together.
    PaneDetails(String),
}

/// A small menu that is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Menu {
    Layout,
    Workspace(String),
    ConfirmDelete(String),
    /// The three dots of a terminal's title: move it, show its folder, close it.
    Pane(String),
    /// What to open next to the terminals: a terminal, files, notes, git, a web page.
    NewPane,
}

/// The files pane that goes with a terminal running ssh.
#[derive(Clone, Debug)]
pub struct SshLink {
    pub pane: String,
    /// Opened by itself (and closed by itself when ssh ends), not from the menu.
    pub auto: bool,
}

pub struct AppState {
    pub data: StoreData,
    /// The window the user is working in: "main", "w2", ... Actions apply to it.
    pub window_id: String,
    /// The app windows that are open.
    pub open_windows: Vec<String>,
    /// Set when the app is quitting, so closing the windows does not shuffle workspaces around.
    pub quitting: bool,
    /// Which window opened the menu or the editor that is open.
    pub menu_owner: String,
    pub edit_owner: String,
    /// The running shells, by terminal id.
    pub sessions: HashMap<String, Session>,
    /// What each window shows.
    pub views: HashMap<String, View>,
    /// The windows whose sidebar is hidden.
    pub collapsed: HashSet<String>,
    pub resources: Entity<ResourceFeed>,
    /// The pop-out windows that are open.
    pub widgets: HashMap<WidgetKind, AnyWindowHandle>,
    /// The office in a window of its own, when it is open.
    pub office_window: Option<AnyWindowHandle>,
    /// The app windows that are open, by id, to bring one to the front.
    pub window_handles: HashMap<String, AnyWindowHandle>,
    pub settings_section: SettingsSection,
    pub show_parked: bool,
    /// Whether the list of recently closed terminals is open in the sidebar.
    pub show_recent: bool,
    /// What each terminal without a name of its own is called, from what it is doing (see
    /// `activity`), by terminal id.
    pub auto_titles: HashMap<String, String>,
    /// The files pane beside each terminal that runs ssh, by terminal id.
    pub ssh_links: HashMap<String, SshLink>,
    /// For how many looks in a row a terminal has run ssh (up to 3), or not (down to 0): a program
    /// that blinks in and out is not a connection.
    ssh_ticks: HashMap<String, i8>,
    /// Terminals whose program rang the bell lately, and when: it wants you. Going there clears it.
    pub alerts: HashMap<String, std::time::Instant>,
    /// The program in front of each terminal that is not at its prompt, by terminal id: who is at work.
    pub programs: HashMap<String, activity::Program>,
    /// What each web pane's page calls itself, by pane id.
    pub page_titles: HashMap<String, String>,
    pub update: UpdateStatus,
    offer: Option<Offer>,
    pub confirm_reset: bool,
    pub editing: Option<Edit>,
    pub menu: Option<Menu>,
    /// A terminal that should get the keyboard focus on the next frame.
    pub pending_focus: Option<String>,
    /// What happened while loading the data file, for the log.
    pub load_note: String,
    save_task: Option<Task<()>>,
    _cwd_task: Option<Task<()>>,
    _title_task: Option<Task<()>>,
}

/// The name shown for a terminal: the one the user gave it, otherwise what it is doing now, and
/// failing that its position.
pub fn pane_label(pane: &Pane, index: usize, auto: Option<&str>) -> String {
    if !pane.name.trim().is_empty() {
        pane.name.clone()
    } else if let Some(auto) = auto.filter(|a| !a.trim().is_empty()) {
        auto.to_string()
    } else if pane.kind == PaneKind::Files && crate::ssh::Target::from_json(&pane.body).is_some() {
        format!("Files \u{b7} {}", crate::ssh::Target::from_json(&pane.body).map(|t| t.label()).unwrap_or_default())
    } else if !pane.kind.is_terminal() {
        pane.kind.default_title(&pane.target)
    } else {
        format!("Terminal {}", index + 1)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn home() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
}

fn is_dir(path: &str) -> bool {
    !path.is_empty() && Path::new(path).is_dir()
}

#[cfg(target_os = "macos")]
fn cwd_of(pid: u32) -> Option<PathBuf> {
    let out = std::process::Command::new("lsof")
        .args(["-a", "-d", "cwd", "-Fn", "-p", &pid.to_string()])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|line| line.strip_prefix('n').map(PathBuf::from))
}

#[cfg(target_os = "linux")]
fn cwd_of(pid: u32) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn cwd_of(_pid: u32) -> Option<PathBuf> {
    None // Windows: PowerShell and cmd report their folder with OSC 9;9 (see session.rs)
}

impl AppState {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let loaded = store::load();
        let mut data = loaded.data;
        let window_id = "main".to_string();

        // First launch, or an empty file: start with one workspace with one terminal.
        let empty = data.workspaces.as_ref().is_none_or(|w| w.workspaces.is_empty());
        if empty {
            let mut ws = Workspace::new("Workspace 1", &window_id);
            ws.panes.push(Pane::terminal(new_id("p"), String::new(), String::new(), Some(PANE_COLORS[0])));
            ws.active_pane_id = Some(ws.panes[0].id.clone());
            data.workspaces = Some(PersistedWorkspaces {
                active_by_window: HashMap::from([(window_id.clone(), ws.id.clone())]),
                workspaces: vec![ws],
            });
        }

        let resources = cx.new(|cx| ResourceFeed::new(data.settings.resources.interval_ms, cx));
        let mut state = Self {
            data,
            window_id,
            open_windows: vec!["main".to_string()],
            quitting: false,
            menu_owner: String::new(),
            edit_owner: String::new(),
            sessions: HashMap::new(),
            views: HashMap::new(),
            collapsed: HashSet::new(),
            resources,
            widgets: HashMap::new(),
            settings_section: SettingsSection::Appearance,
            show_parked: false,
            show_recent: false,
            auto_titles: HashMap::new(),
            page_titles: HashMap::new(),
            programs: HashMap::new(),
            alerts: HashMap::new(),
            ssh_links: HashMap::new(),
            ssh_ticks: HashMap::new(),
            office_window: None,
            window_handles: HashMap::new(),
            update: UpdateStatus::Idle,
            offer: None,
            confirm_reset: false,
            editing: None,
            menu: None,
            pending_focus: None,
            load_note: loaded.note,
            save_task: None,
            _cwd_task: None,
            _title_task: None,
        };
        state.ensure_active_exists();
        state.normalize_free();
        state.ensure_sessions(cx);
        if let Some(id) = state.active().and_then(|w| w.active_pane_id.clone()) {
            state.pending_focus = Some(id);
        }
        state.start_cwd_tracking(cx);
        state.start_title_tracking(cx);
        state
    }

    // ---- Reading ------------------------------------------------------------------------

    pub fn all(&self) -> &[Workspace] {
        self.data.workspaces.as_ref().map_or(&[], |w| w.workspaces.as_slice())
    }

    fn all_mut(&mut self) -> &mut Vec<Workspace> {
        &mut self.data.workspaces.get_or_insert_with(Default::default).workspaces
    }

    fn ws_mut(&mut self, id: &str) -> Option<&mut Workspace> {
        self.all_mut().iter_mut().find(|w| w.id == id)
    }

    pub fn ws(&self, id: &str) -> Option<&Workspace> {
        self.all().iter().find(|w| w.id == id)
    }

    /// The workspaces of a window.
    pub fn mine_of(&self, window: &str) -> Vec<&Workspace> {
        self.all().iter().filter(|w| w.window_id == window).collect()
    }

    /// The workspaces of the window the user is working in.
    pub fn mine(&self) -> Vec<&Workspace> {
        self.mine_of(&self.window_id)
    }

    pub fn view_of(&self, window: &str) -> View {
        self.views.get(window).copied().unwrap_or(View::Terminals)
    }

    pub fn collapsed_of(&self, window: &str) -> bool {
        self.collapsed.contains(window)
    }

    /// The window a terminal is shown in.
    pub fn pane_window(&self, pane_id: &str) -> Option<String> {
        self.find_pane(pane_id).map(|(w, _)| w.window_id.clone())
    }

    pub fn active_id_of(&self, window: &str) -> Option<String> {
        let picked = self
            .data
            .workspaces
            .as_ref()
            .and_then(|w| w.active_by_window.get(window))
            .filter(|id| self.mine_of(window).iter().any(|w| &w.id == *id))
            .cloned();
        picked.or_else(|| self.mine_of(window).first().map(|w| w.id.clone()))
    }

    pub fn active_of(&self, window: &str) -> Option<&Workspace> {
        let id = self.active_id_of(window)?;
        self.ws(&id)
    }

    pub fn active_id(&self) -> Option<String> {
        self.active_id_of(&self.window_id)
    }

    pub fn active(&self) -> Option<&Workspace> {
        self.active_of(&self.window_id)
    }

    fn ensure_active_exists(&mut self) {
        let windows: Vec<String> = self.all().iter().map(|w| w.window_id.clone()).collect::<HashSet<_>>().into_iter().collect();
        for window in windows {
            if let Some(id) = self.active_id_of(&window) {
                self.data
                    .workspaces
                    .get_or_insert_with(Default::default)
                    .active_by_window
                    .insert(window, id);
            }
        }
    }

    /// A terminal and the workspace it is in.
    pub fn find_pane(&self, pane_id: &str) -> Option<(&Workspace, usize)> {
        self.all().iter().find_map(|w| {
            w.panes.iter().position(|p| p.id == pane_id).map(|i| (w, i))
        })
    }

    // ---- Shells -------------------------------------------------------------------------

    fn start_dir(&self, ws: &Workspace, pane_id: &str) -> PathBuf {
        let remembered = self.data.pane_cwds.get(pane_id).map(String::as_str).unwrap_or("");
        for candidate in [remembered, ws.folder.as_str(), self.data.settings.terminal.start_directory.as_str()] {
            if is_dir(candidate) {
                return PathBuf::from(candidate);
            }
        }
        home()
    }

    /// Starts a shell for every terminal of a running workspace of this window that has none.
    pub fn ensure_sessions(&mut self, cx: &mut Context<Self>) {
        let wanted: Vec<(String, PathBuf)> = self
            .all()
            .iter()
            .filter(|w| !w.parked)
            .flat_map(|w| w.panes.iter().map(move |p| (w, p)))
            .filter(|(_, p)| p.kind.is_terminal() && !self.sessions.contains_key(&p.id))
            .map(|(w, p)| (p.id.clone(), self.start_dir(w, &p.id)))
            .collect();

        let theme = cx.global::<Theme>().clone();
        let settings = self.data.settings.terminal.clone();
        for (pane_id, cwd) in wanted {
            let me = cx.weak_entity();
            let id = pane_id.clone();
            let (bell_me, bell_id) = (me.clone(), pane_id.clone());
            let started = session::spawn(
                cx,
                &settings,
                &theme,
                &cwd,
                move |cx| {
                    me.update(cx, |state, cx| state.shell_exited(&id, cx)).ok();
                },
                move |cx| {
                    bell_me.update(cx, |state, cx| state.rang(&bell_id, cx)).ok();
                },
            );
            match started {
                Ok(session) => {
                    self.sessions.insert(pane_id, session);
                }
                Err(err) => eprintln!("could not start a shell for {pane_id}: {err:#}"),
            }
        }
    }

    fn end_session(&mut self, pane_id: &str) {
        if let Some(mut session) = self.sessions.remove(pane_id) {
            session.kill();
        }
    }

    /// Remembers where each shell is, so a terminal starts again in the same folder.
    fn start_cwd_tracking(&mut self, cx: &mut Context<Self>) {
        self._cwd_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let Ok(pids) = this.update(cx, |state, cx| state.unreported_pids(cx)) else { break };
                let looked_up = cx
                    .background_executor()
                    .spawn(async move {
                        pids.into_iter()
                            .filter_map(|(id, pid)| cwd_of(pid).map(|dir| (id, dir.to_string_lossy().to_string())))
                            .collect::<Vec<_>>()
                    })
                    .await;
                let updated = this.update(cx, |state, cx| {
                    let mut changed = false;
                    // What a shell reports about itself wins over looking it up from outside.
                    let found = looked_up.into_iter().chain(state.reported_cwds(cx));
                    for (id, dir) in found {
                        if state.data.pane_cwds.get(&id) != Some(&dir) {
                            state.data.pane_cwds.insert(id, dir);
                            changed = true;
                        }
                    }
                    if changed {
                        state.schedule_save(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    /// The shells whose folder has to be looked up from outside: the ones that do not report it
    /// themselves (OSC 7 or OSC 9;9).
    fn unreported_pids(&self, cx: &App) -> Vec<(String, u32)> {
        self.sessions
            .iter()
            .filter(|(_, s)| s.view.read(cx).cwd().is_none())
            .filter_map(|(id, s)| s.pid().map(|pid| (id.clone(), pid)))
            .collect()
    }

    /// The folders the shells reported about themselves.
    fn reported_cwds(&self, cx: &App) -> Vec<(String, String)> {
        self.sessions.iter().filter_map(|(id, s)| s.view.read(cx).cwd().map(|dir| (id.clone(), dir))).collect()
    }

    /// Keeps the titles of the terminals without a name in step with what they are doing.
    fn start_title_tracking(&mut self, cx: &mut Context<Self>) {
        self._title_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let Ok(probes) = this.update(cx, |state, cx| state.title_probes(cx)) else { break };
                let seen = cx.background_executor().spawn(async move { activity::observe(probes) }).await;
                let alive = this.update(cx, |state, cx| {
                    if state.auto_titles != seen.titles || state.programs != seen.programs {
                        state.auto_titles = seen.titles;
                        state.programs = seen.programs;
                        cx.notify();
                    }
                    state.sync_ssh_links(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    /// What is known about each running terminal, for `activity::titles`.
    fn title_probes(&self, cx: &App) -> Vec<activity::Probe> {
        self.sessions
            .iter()
            .map(|(id, s)| {
                let view = s.view.read(cx);
                activity::Probe {
                    pane: id.clone(),
                    shell: s.pid(),
                    foreground: s.foreground_pid(),
                    cwd: view.cwd().or_else(|| self.data.pane_cwds.get(id).cloned()),
                    osc: view.title().to_string(),
                }
            })
            .collect()
    }

    fn snapshot_cwds(&mut self, cx: &App) {
        for (id, pid) in self.unreported_pids(cx) {
            if let Some(dir) = cwd_of(pid) {
                self.data.pane_cwds.insert(id, dir.to_string_lossy().to_string());
            }
        }
        for (id, dir) in self.reported_cwds(cx) {
            self.data.pane_cwds.insert(id, dir);
        }
    }

    // ---- Saving -------------------------------------------------------------------------

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.normalize_free();
        cx.notify();
        self.schedule_save(cx);
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        self.save_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(400)).await;
            this.update(cx, |state, _| state.save_now()).ok();
        }));
    }

    pub fn save_now(&self) {
        if let Err(err) = store::save(&self.data) {
            eprintln!("could not save: {err}");
        }
    }

    /// Before quitting: remember the folders, stop every shell, write the file.
    pub fn shutdown(&mut self, cx: &App) {
        self.snapshot_cwds(cx);
        let ids: Vec<String> = self.sessions.keys().cloned().collect();
        for id in ids {
            self.end_session(&id);
        }
        self.save_now();
    }

    // ---- Workspaces ---------------------------------------------------------------------

    pub fn set_view(&mut self, view: View, cx: &mut Context<Self>) {
        self.views.insert(self.window_id.clone(), view);
        cx.notify();
    }

    /// Shows `view` in the window `window`, whichever one is current.
    pub fn set_view_of(&mut self, window: &str, view: View, cx: &mut Context<Self>) {
        self.views.insert(window.to_string(), view);
        cx.notify();
    }

    /// Brings an app window to the front (the office lives in a window of its own and points at
    /// terminals of the others).
    pub fn reveal_window(&self, window: &str, cx: &mut Context<Self>) {
        if let Some(handle) = self.window_handles.get(window).copied() {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
            });
        }
    }

    pub fn set_settings_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        self.settings_section = section;
        cx.notify();
    }

    /// Changes a setting. It takes effect at once: the theme, and the font, colors and keys of the
    /// terminals that are already open.
    pub fn update_settings(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        let mut settings = self.data.settings.clone();
        change(&mut settings);
        self.data.settings = settings.normalized();
        self.apply_settings(cx);
        self.changed(cx);
    }

    pub fn reset_settings(&mut self, cx: &mut Context<Self>) {
        self.data.settings = Settings::default();
        self.apply_settings(cx);
        self.changed(cx);
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        let dark = matches!(
            cx.window_appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let theme = Theme::for_mode(self.data.settings.appearance.theme, dark);
        cx.set_global(theme.clone());
        let interval = self.data.settings.resources.interval_ms;
        self.resources.update(cx, |feed, _| feed.interval_ms = interval);
        let settings = self.data.settings.terminal.clone();
        for session in self.sessions.values() {
            let config = session::terminal_config(&settings, &theme);
            session.view.update(cx, |view, cx| {
                view.update_config(config, cx);
                view.set_option_as_meta(settings.option_as_meta);
                view.set_copy_on_select(settings.copy_on_select);
            });
        }
    }

    /// Remembers where a window is, so it opens there next time. `widget` is for the pop-out
    /// windows (keyed by their kind), otherwise for the app windows (keyed by window id).
    pub fn set_bounds(&mut self, widget: bool, key: &str, rect: crate::model::WindowBounds, cx: &mut Context<Self>) {
        let map = if widget { &mut self.data.widget_bounds } else { &mut self.data.window_bounds };
        if map.get(key) != Some(&rect) {
            map.insert(key.to_string(), rect);
            self.schedule_save(cx);
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&self.window_id) {
            self.collapsed.insert(self.window_id.clone());
        }
        cx.notify();
    }

    pub fn begin_edit(&mut self, edit: Edit, cx: &mut Context<Self>) {
        self.menu = None;
        self.edit_owner = self.window_id.clone();
        self.editing = Some(edit);
        cx.notify();
    }

    /// Ends an edit. `refocus` hands the keyboard back to the terminal (after Enter or Escape, not
    /// when the user clicked somewhere else on purpose).
    pub fn end_edit(&mut self, refocus: bool, cx: &mut Context<Self>) {
        self.editing = None;
        if refocus {
            if let Some(pane) = self.active().and_then(|w| w.active_pane_id.clone()) {
                self.pending_focus = Some(pane);
            }
        }
        cx.notify();
    }

    pub fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.editing = None;
        self.menu_owner = self.window_id.clone();
        self.menu = if self.menu.as_ref() == Some(&menu) { None } else { Some(menu) };
        cx.notify();
    }

    pub fn open_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.menu_owner = self.window_id.clone();
        self.menu = Some(menu);
        cx.notify();
    }

    pub fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            cx.notify();
        }
    }

    /// Clicking away from whatever floats over the window: the open menu goes, and a terminal's
    /// details editor closes with what was typed kept.
    pub fn dismiss_overlays(&mut self, cx: &mut Context<Self>) {
        self.close_menu(cx);
        if matches!(self.editing, Some(Edit::PaneDetails(_))) {
            self.end_edit(true, cx);
        }
    }

    /// The folder a terminal's shell is in, or its workspace's folder.
    pub fn pane_folder(&self, pane_id: &str) -> Option<PathBuf> {
        if let Some((ws, i)) = self.find_pane(pane_id) {
            let pane = &ws.panes[i];
            if pane.kind == PaneKind::Files && !pane.body.is_empty() {
                return None; // the folder is on another computer
            }
            if pane.kind.targets_folder() {
                return Some(pane.target.clone()).filter(|d| is_dir(d)).map(PathBuf::from);
            }
            if !pane.kind.is_terminal() {
                return Some(ws.folder.clone()).filter(|d| is_dir(d)).map(PathBuf::from);
            }
        }
        let remembered = self.data.pane_cwds.get(pane_id).filter(|d| is_dir(d)).map(PathBuf::from);
        remembered.or_else(|| {
            self.find_pane(pane_id)
                .map(|(w, _)| w.folder.clone())
                .filter(|d| is_dir(d))
                .map(PathBuf::from)
        })
    }

    pub fn toggle_parked_list(&mut self, cx: &mut Context<Self>) {
        self.show_parked = !self.show_parked;
        cx.notify();
    }

    pub fn toggle_recent_list(&mut self, cx: &mut Context<Self>) {
        self.show_recent = !self.show_recent;
        cx.notify();
    }

    pub fn set_active_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let window = self.window_id.clone();
        self.data
            .workspaces
            .get_or_insert_with(Default::default)
            .active_by_window
            .insert(window, id.to_string());
        self.views.insert(self.window_id.clone(), View::Terminals);
        self.menu = None;
        if let Some(pane) = self.ws(id).and_then(|w| w.active_pane_id.clone()) {
            self.pending_focus = Some(pane);
        }
        self.changed(cx);
    }

    pub fn add_workspace(&mut self, cx: &mut Context<Self>) {
        let n = self.all().len() + 1;
        let mut ws = Workspace::new(format!("Workspace {n}"), &self.window_id);
        let pane = self.new_pane_for(&ws);
        ws.active_pane_id = Some(pane.id.clone());
        ws.panes.push(pane);
        let id = ws.id.clone();
        self.all_mut().push(ws);
        self.ensure_sessions(cx);
        self.set_active_workspace(&id, cx);
    }

    pub fn rename_workspace(&mut self, id: &str, name: &str, cx: &mut Context<Self>) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        if let Some(ws) = self.ws_mut(id) {
            ws.name = name.chars().take(60).collect();
            self.changed(cx);
        }
    }

    pub fn delete_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        let pane_ids: Vec<String> =
            self.ws(id).map(|w| w.panes.iter().map(|p| p.id.clone()).collect()).unwrap_or_default();
        for pane in &pane_ids {
            self.remember_closed(pane, cx);
            self.end_session(pane);
            self.data.pane_cwds.remove(pane);
        }
        self.all_mut().retain(|w| w.id != id);
        self.ensure_active_exists();
        self.changed(cx);
    }

    /// Parks a workspace: its shells stop, but names, notes, colors and folders are kept.
    pub fn set_parked(&mut self, id: &str, parked: bool, cx: &mut Context<Self>) {
        if parked {
            self.snapshot_cwds(cx);
            let pane_ids: Vec<String> =
                self.ws(id).map(|w| w.panes.iter().map(|p| p.id.clone()).collect()).unwrap_or_default();
            for pane in &pane_ids {
                self.end_session(pane);
            }
        }
        if let Some(ws) = self.ws_mut(id) {
            ws.parked = parked;
        }
        if !parked {
            self.ensure_sessions(cx);
        }
        self.changed(cx);
    }

    /// Another layout starts from its own proportions: what was dragged belonged to the old one.
    /// The free layout starts from where the terminals are now, so nothing jumps.
    pub fn set_layout(&mut self, id: &str, layout: LayoutId, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            if layout == LayoutId::Free && ws.layout != LayoutId::Free {
                let rects = layout::tiled_rects(ws.layout, ws.panes.len(), ws.split, &ws.sizes);
                ws.free = ws.panes.iter().zip(rects).filter_map(|(p, r)| Some((p.id.clone(), r?))).collect();
            } else if layout != LayoutId::Free {
                ws.free.clear();
            }
            ws.layout = layout;
            ws.split = None;
            ws.sizes.clear();
            self.changed(cx);
        }
    }

    /// In the free layout: gives every terminal a place (a new one goes in cascade) and forgets the
    /// places of terminals that are gone.
    fn normalize_free(&mut self) {
        for ws in self.all_mut().iter_mut().filter(|w| w.layout == LayoutId::Free) {
            let ids: HashSet<&str> = ws.panes.iter().map(|p| p.id.as_str()).collect();
            ws.free.retain(|id, _| ids.contains(id.as_str()));
            for (i, pane) in ws.panes.iter().enumerate() {
                ws.free.entry(pane.id.clone()).or_insert_with(|| layout::cascade(i));
            }
        }
    }

    /// Moves or resizes a floating terminal.
    pub fn set_free_rect(&mut self, id: &str, pane: &str, rect: FreeRect, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            if ws.layout == LayoutId::Free && ws.free.get(pane) != Some(&rect) {
                ws.free.insert(pane.to_string(), rect);
                self.changed(cx);
            }
        }
    }

    /// "Tidy up": the floating terminals line up the way the automatic layout would put them. They
    /// stay floating, so they can be moved again.
    pub fn tidy_free(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            let rects = layout::tiled_rects(LayoutId::Auto, ws.panes.len(), None, &layout::Sizes::new());
            ws.free = ws.panes.iter().zip(rects).filter_map(|(p, r)| Some((p.id.clone(), r?))).collect();
            self.changed(cx);
        }
    }

    /// Remembers the shares of the children of one split of a workspace's layout (a line was dragged).
    pub fn set_split_sizes(&mut self, id: &str, path: &str, shares: Vec<f32>, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            ws.sizes.insert(path.to_string(), shares);
            self.changed(cx);
        }
    }

    /// Back to the layout's own proportions for one split (double-clicking its line).
    pub fn reset_split_sizes(&mut self, id: &str, path: &str, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            ws.sizes.remove(path);
            // The one number older files stored belongs to the first split.
            if path == "0" {
                ws.split = None;
            }
            self.changed(cx);
        }
    }

    pub fn set_workspace_folder(&mut self, id: &str, folder: &str, cx: &mut Context<Self>) {
        if let Some(ws) = self.ws_mut(id) {
            ws.folder = folder.to_string();
            self.changed(cx);
        }
    }

    /// The windows the saved workspaces belong to, "main" first.
    pub fn window_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.all().iter().map(|w| w.window_id.clone()).collect::<HashSet<_>>().into_iter().collect();
        ids.sort_by_key(|id| (id != "main", id.clone()));
        if ids.is_empty() {
            ids.push("main".to_string());
        }
        ids
    }

    // ---- Updates ------------------------------------------------------------------------

    /// Looks for a new version now. A check you did not ask for stays quiet when it fails.
    pub fn check_for_update(&mut self, manual: bool, cx: &mut Context<Self>) {
        if !updater::enabled() {
            if manual {
                self.update = UpdateStatus::Error("Updates are off in a development build.".into());
                cx.notify();
            }
            return;
        }
        if matches!(self.update, UpdateStatus::Checking | UpdateStatus::Downloading(_)) {
            return;
        }
        self.update = UpdateStatus::Checking;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { updater::check(&updater::feed_base()) })
                .await;
            this.update(cx, |state, cx| {
                match result {
                    Ok(Some(offer)) => {
                        state.update = UpdateStatus::Available {
                            version: offer.version.clone(),
                            notes: offer.notes.clone(),
                        };
                        state.offer = Some(offer);
                        // For testing the whole update by machine: install as soon as one is found.
                        if std::env::var_os("SDTERM_UPDATE_AUTOINSTALL").is_some() {
                            state.install_update(cx);
                        }
                    }
                    Ok(None) => state.update = UpdateStatus::UpToDate,
                    Err(err) if manual => state.update = UpdateStatus::Error(format!("{err:#}")),
                    Err(_) => state.update = UpdateStatus::Idle,
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Checks at startup and every few hours while the app is open.
    pub fn schedule_update_checks(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(10)).await;
            loop {
                let again = this.update(cx, |state, cx| {
                    if state.data.settings.updates.auto_check {
                        state.check_for_update(false, cx);
                    }
                });
                if again.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(6 * 60 * 60)).await;
            }
        })
        .detach();
    }

    /// Downloads the new version, installs it and restarts. On Windows and Linux it opens the
    /// download page instead.
    pub fn install_update(&mut self, cx: &mut Context<Self>) {
        let Some(offer) = self.offer.clone() else { return };
        if !updater::can_install() {
            cx.open_url(updater::DOWNLOAD_PAGE);
            return;
        }
        self.update = UpdateStatus::Downloading(0);
        cx.notify();
        let percent = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
        let finished = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        // The download runs in the background and reports into a number; this loop shows it.
        let (p, f) = (percent.clone(), finished.clone());
        cx.spawn(async move |this, cx| {
            while !f.load(std::sync::atomic::Ordering::Relaxed) {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let n = p.load(std::sync::atomic::Ordering::Relaxed);
                if this
                    .update(cx, |state, cx| {
                        if matches!(state.update, UpdateStatus::Downloading(_)) {
                            state.update = UpdateStatus::Downloading(n);
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let (p, f) = (percent, finished);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let zip = updater::download(&offer, |n| p.store(n, std::sync::atomic::Ordering::Relaxed))?;
                    updater::install(&zip)
                })
                .await;
            f.store(true, std::sync::atomic::Ordering::Relaxed);
            this.update(cx, |state, cx| match result {
                Ok(()) => {
                    // The swap script waits for this process to end, then reopens the new app.
                    state.quitting = true;
                    cx.quit();
                }
                Err(err) => {
                    state.update = UpdateStatus::Error(format!("{err:#}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn dismiss_update(&mut self, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateStatus::Available { .. } | UpdateStatus::Error(_)) {
            self.update = UpdateStatus::Idle;
            cx.notify();
        }
    }

    // ---- Windows ------------------------------------------------------------------------

    /// The next free window id: w2, w3, ...
    pub fn new_window_id(&self) -> String {
        (2..).map(|n| format!("w{n}")).find(|id| !self.open_windows.contains(id)).unwrap()
    }

    pub fn register_window(&mut self, window: &str) {
        if !self.open_windows.iter().any(|w| w == window) {
            self.open_windows.push(window.to_string());
        }
    }

    /// Gives a window its own first workspace, with a terminal in it.
    pub fn add_workspace_in(&mut self, window: &str, cx: &mut Context<Self>) {
        let n = self.all().len() + 1;
        let mut ws = Workspace::new(format!("Workspace {n}"), window);
        let pane = self.new_pane_for(&ws);
        ws.active_pane_id = Some(pane.id.clone());
        ws.panes.push(pane);
        let id = ws.id.clone();
        self.all_mut().push(ws);
        self.ensure_sessions(cx);
        self.data
            .workspaces
            .get_or_insert_with(Default::default)
            .active_by_window
            .insert(window.to_string(), id);
        self.changed(cx);
    }

    /// Moves a workspace, shells and all, to another window.
    pub fn move_workspace(&mut self, id: &str, window: &str, cx: &mut Context<Self>) {
        let Some(from) = self.ws(id).map(|w| w.window_id.clone()) else { return };
        if from == window {
            return;
        }
        if let Some(ws) = self.ws_mut(id) {
            ws.window_id = window.to_string();
        }
        self.menu = None;
        self.ensure_active_exists();
        self.data
            .workspaces
            .get_or_insert_with(Default::default)
            .active_by_window
            .insert(window.to_string(), id.to_string());
        self.pending_focus = self.ws(id).and_then(|w| w.active_pane_id.clone());
        self.changed(cx);
    }

    /// A window was closed: its workspaces keep running in another window. Returns whether any
    /// window is left.
    pub fn window_closed(&mut self, window: &str, cx: &mut Context<Self>) -> bool {
        self.open_windows.retain(|w| w != window);
        self.views.remove(window);
        self.collapsed.remove(window);
        if self.quitting {
            return !self.open_windows.is_empty();
        }
        if let Some(target) = self.open_windows.first().cloned() {
            let moving: Vec<String> =
                self.mine_of(window).iter().map(|w| w.id.clone()).collect();
            for id in moving {
                if let Some(ws) = self.ws_mut(&id) {
                    ws.window_id = target.clone();
                }
            }
            self.ensure_active_exists();
            self.changed(cx);
        }
        !self.open_windows.is_empty()
    }

    // ---- Terminals ----------------------------------------------------------------------

    /// A new terminal: the first color of the palette not used in the workspace yet.
    fn new_pane_for(&self, ws: &Workspace) -> Pane {
        let color = if self.data.settings.workspaces.auto_color {
            let used: HashSet<PaneColor> = ws.panes.iter().filter_map(|p| p.color).collect();
            PANE_COLORS
                .iter()
                .find(|c| !used.contains(c))
                .copied()
                .or(Some(PANE_COLORS[ws.panes.len() % PANE_COLORS.len()]))
        } else {
            None
        };
        Pane::terminal(new_id("p"), String::new(), String::new(), color)
    }

    /// Adds a terminal to the workspace you are looking at.
    pub fn add_pane(&mut self, cx: &mut Context<Self>) {
        self.add_pane_of(PaneKind::Terminal, cx);
    }

    /// Adds a pane of any kind to the workspace you are looking at. Files and git start in the
    /// workspace's folder, or the folder of the terminal you were working in.
    pub fn add_pane_of(&mut self, kind: PaneKind, cx: &mut Context<Self>) {
        self.add_pane_with(kind, None, cx);
    }

    /// A new terminal that starts in `folder`.
    pub fn add_terminal_in(&mut self, folder: &Path, cx: &mut Context<Self>) {
        self.add_pane_with(PaneKind::Terminal, Some(folder.to_path_buf()), cx);
    }

    fn add_pane_with(&mut self, kind: PaneKind, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(id) = self.active_id() else { return };
        let Some(ws) = self.ws(&id) else { return };
        if ws.parked {
            return;
        }
        let mut pane = self.new_pane_for(ws);
        pane.kind = kind;
        if kind.targets_folder() {
            let from_terminal = ws.active_pane_id.as_deref().and_then(|p| self.pane_folder(p));
            let own = Some(ws.folder.clone()).filter(|f| is_dir(f)).map(PathBuf::from);
            pane.target = own.or(from_terminal).unwrap_or_else(home).to_string_lossy().to_string();
        }
        let pane_id = pane.id.clone();
        if let Some(folder) = folder.filter(|f| f.is_dir()) {
            if kind.is_terminal() {
                self.data.pane_cwds.insert(pane_id.clone(), folder.to_string_lossy().to_string());
            }
        }
        if let Some(ws) = self.ws_mut(&id) {
            ws.panes.push(pane);
            ws.active_pane_id = Some(pane_id.clone());
        }
        self.ensure_sessions(cx);
        if kind.is_terminal() {
            self.pending_focus = Some(pane_id);
        }
        self.changed(cx);
    }

    /// Points a tool pane somewhere else: another folder, another address.
    pub fn set_pane_target(&mut self, pane_id: &str, target: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.pane_mut(pane_id) {
            let target = target.trim().to_string();
            if p.target != target {
                p.target = target;
                self.changed(cx);
            }
        }
    }

    /// The title a web pane's page gave itself, for the pane's header.
    pub fn set_page_title(&mut self, pane_id: &str, title: &str, cx: &mut Context<Self>) {
        let title: String = title.chars().take(80).collect();
        if self.page_titles.get(pane_id) != Some(&title) {
            self.page_titles.insert(pane_id.to_string(), title);
            cx.notify();
        }
    }

    /// What is written in a notes pane. Saved with the rest, a moment after the last key.
    pub fn set_pane_body(&mut self, pane_id: &str, body: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.pane_mut(pane_id) {
            if p.body != body {
                p.body = body.to_string();
                // Not `changed`: typing must not re-run the layout fix-ups of every keystroke.
                self.schedule_save(cx);
            }
        }
    }

    pub fn close_pane(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        self.remove_pane(pane_id, true, cx);
    }

    /// Closes a pane; with `remember` it can be brought back from the Recent list.
    fn remove_pane(&mut self, pane_id: &str, remember: bool, cx: &mut Context<Self>) {
        if remember {
            self.remember_closed(pane_id, cx);
        }
        self.end_session(pane_id);
        self.data.pane_cwds.remove(pane_id);
        for ws in self.all_mut() {
            if ws.panes.iter().any(|p| p.id == pane_id) {
                ws.panes.retain(|p| p.id != pane_id);
                if ws.active_pane_id.as_deref() == Some(pane_id) {
                    ws.active_pane_id = ws.panes.last().map(|p| p.id.clone());
                }
            }
        }
        if let Some(next) = self.active().and_then(|w| w.active_pane_id.clone()) {
            self.pending_focus = Some(next);
        }
        self.changed(cx);
    }

    // ---- Files of the computer a terminal is connected to ---------------------------------

    /// Keeps a files pane beside every terminal that runs ssh: opens it once the connection has been
    /// seen twice in a row, and closes it when the connection ends.
    fn sync_ssh_links(&mut self, cx: &mut Context<Self>) {
        let live: HashMap<String, crate::ssh::Target> =
            self.programs.iter().filter_map(|(id, p)| p.ssh.clone().map(|t| (id.clone(), t))).collect();
        let ids: HashSet<String> = live.keys().cloned().chain(self.ssh_ticks.keys().cloned()).collect();
        for id in ids {
            let present = live.contains_key(&id);
            let n = self.ssh_ticks.entry(id.clone()).or_insert(0);
            *n = if present { (*n + 1).min(3) } else { *n - 1 };
            let n = *n;
            if n <= 0 {
                self.ssh_ticks.remove(&id);
            }
            if present && n >= 2 && self.data.settings.workspaces.ssh_files && !self.ssh_links.contains_key(&id) {
                if let Some(target) = live.get(&id) {
                    self.open_remote_files(&id, target, true, cx);
                }
            }
            if n <= 0 {
                if let Some(link) = self.ssh_links.remove(&id) {
                    if link.auto && self.find_pane(&link.pane).is_some() {
                        self.remove_pane(&link.pane, false, cx);
                    }
                }
            }
        }
        // A terminal that is gone takes its files pane with it.
        let gone: Vec<String> = self.ssh_links.keys().filter(|t| self.find_pane(t).is_none()).cloned().collect();
        for terminal in gone {
            if let Some(link) = self.ssh_links.remove(&terminal) {
                if link.auto && self.find_pane(&link.pane).is_some() {
                    self.remove_pane(&link.pane, false, cx);
                }
            }
        }
    }

    /// Opens the files of the computer `terminal` is connected to, in the workspace of the terminal,
    /// right after it.
    fn open_remote_files(&mut self, terminal: &str, target: &crate::ssh::Target, auto: bool, cx: &mut Context<Self>) {
        let Some((ws, at)) = self.find_pane(terminal).map(|(w, i)| (w.clone(), i)) else { return };
        if ws.parked {
            return;
        }
        let mut pane = self.new_pane_for(&ws);
        pane.kind = PaneKind::Files;
        pane.target = "~".to_string();
        pane.body = target.to_json();
        let pane_id = pane.id.clone();
        if let Some(w) = self.ws_mut(&ws.id) {
            w.panes.insert((at + 1).min(w.panes.len()), pane);
        }
        self.ssh_links.insert(terminal.to_string(), SshLink { pane: pane_id, auto });
        self.changed(cx);
    }

    /// From the menu of a terminal that runs ssh: its computer's files, or the pane that is already there.
    pub fn browse_remote_files(&mut self, terminal: &str, cx: &mut Context<Self>) {
        let Some(target) = self.programs.get(terminal).and_then(|p| p.ssh.clone()) else { return };
        if let Some(link) = self.ssh_links.get(terminal).cloned() {
            if self.find_pane(&link.pane).is_some() {
                self.focus_pane(&link.pane, cx);
                return;
            }
        }
        self.open_remote_files(terminal, &target, false, cx);
    }

    /// A terminal's program rang the bell. It is only worth noting for one you are not looking at.
    pub fn rang(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let focused = self.active().and_then(|w| w.active_pane_id.as_deref()) == Some(pane_id)
            && self.view_of(&self.window_id) == View::Terminals;
        if !focused && self.sessions.contains_key(pane_id) {
            self.alerts.insert(pane_id.to_string(), std::time::Instant::now());
            cx.notify();
        }
    }

    /// Changes the office (the room, a person's look) and saves it.
    pub fn update_office(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut crate::model::OfficeStyle)) {
        change(&mut self.data.office);
        self.schedule_save(cx);
        cx.notify();
    }

    /// The shell ended by itself (the user typed `exit`): the terminal goes with it.
    pub fn shell_exited(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        if self.sessions.contains_key(pane_id) {
            self.close_pane(pane_id, cx);
        }
    }

    // ---- Recently closed terminals -------------------------------------------------------

    /// Keeps a terminal that is about to close, so it can be brought back from the sidebar. A
    /// terminal nobody named, wrote on or took anywhere from home is not worth a place in the list.
    fn remember_closed(&mut self, pane_id: &str, cx: &App) {
        let Some((ws, i)) = self.find_pane(pane_id) else { return };
        let pane = &ws.panes[i];
        let cwd = self
            .sessions
            .get(pane_id)
            .and_then(|s| s.view.read(cx).cwd())
            .or_else(|| self.data.pane_cwds.get(pane_id).cloned())
            .unwrap_or_default();
        let away_from_home =
            !cwd.is_empty() && Path::new(&cwd) != home().as_path() && Path::new(&cwd) != Path::new("/");
        // A tool pane holds something of its own (the notes, the page), so it is always kept.
        let worth_keeping = !pane.kind.is_terminal()
            && (!pane.body.trim().is_empty() || !pane.target.is_empty() || !pane.name.trim().is_empty());
        if !worth_keeping && pane.name.trim().is_empty() && pane.note.trim().is_empty() && !away_from_home {
            return;
        }
        let entry = RecentPane {
            id: new_id("r"),
            name: pane.name.clone(),
            title: self.auto_titles.get(pane_id).cloned().unwrap_or_default(),
            note: pane.note.clone(),
            color: pane.color,
            cwd,
            workspace: ws.name.clone(),
            closed_at: now_secs(),
            kind: pane.kind,
            target: pane.target.clone(),
            body: pane.body.clone(),
        };
        // Closing and reopening the same terminal again and again keeps one entry.
        self.data.recent.retain(|r| {
            !(r.name == entry.name
                && r.cwd == entry.cwd
                && r.note == entry.note
                && r.kind == entry.kind
                && r.target == entry.target
                && r.body == entry.body)
        });
        self.data.recent.insert(0, entry);
        self.data.recent.truncate(RECENT_LIMIT);
    }

    /// Opens a closed terminal again in the workspace you are looking at: a new shell in the folder
    /// the old one was in, with its name, note and color.
    pub fn reopen_recent(&mut self, recent_id: &str, cx: &mut Context<Self>) {
        let Some(entry) = self.data.recent.iter().find(|r| r.id == recent_id).cloned() else { return };
        let Some(ws_id) = self.active_id() else { return };
        if self.ws(&ws_id).is_none_or(|w| w.parked) {
            return;
        }
        let entry_is_terminal = entry.kind.is_terminal();
        let mut pane = Pane::terminal(new_id("p"), entry.name, entry.note, entry.color);
        pane.kind = entry.kind;
        pane.target = entry.target;
        pane.body = entry.body;
        let pane_id = pane.id.clone();
        if !entry.cwd.is_empty() {
            self.data.pane_cwds.insert(pane_id.clone(), entry.cwd);
        }
        if let Some(ws) = self.ws_mut(&ws_id) {
            ws.panes.push(pane);
            ws.active_pane_id = Some(pane_id.clone());
        }
        self.data.recent.retain(|r| r.id != recent_id);
        self.ensure_sessions(cx);
        if entry_is_terminal {
            self.pending_focus = Some(pane_id);
        }
        self.changed(cx);
    }

    pub fn forget_recent(&mut self, recent_id: &str, cx: &mut Context<Self>) {
        self.data.recent.retain(|r| r.id != recent_id);
        self.changed(cx);
    }

    pub fn clear_recent(&mut self, cx: &mut Context<Self>) {
        self.data.recent.clear();
        self.changed(cx);
    }

    pub fn focus_pane(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        self.alerts.remove(pane_id);
        let ws_id = self.find_pane(pane_id).map(|(w, _)| w.id.clone());
        if let Some(ws_id) = ws_id {
            if let Some(ws) = self.ws_mut(&ws_id) {
                ws.active_pane_id = Some(pane_id.to_string());
            }
        }
        self.changed(cx);
    }

    /// Selects a terminal from anywhere (the sidebar, a click): shows its workspace, makes it the
    /// active one there and asks for the keyboard focus to move to it.
    pub fn focus_pane_and_select(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        self.alerts.remove(pane_id);
        let Some((ws_id, window)) =
            self.find_pane(pane_id).map(|(w, _)| (w.id.clone(), w.window_id.clone()))
        else {
            return;
        };
        self.data
            .workspaces
            .get_or_insert_with(Default::default)
            .active_by_window
            .insert(window.clone(), ws_id.clone());
        if let Some(ws) = self.ws_mut(&ws_id) {
            ws.active_pane_id = Some(pane_id.to_string());
        }
        self.views.insert(window, View::Terminals);
        self.pending_focus = Some(pane_id.to_string());
        self.changed(cx);
    }

    fn pane_mut(&mut self, pane_id: &str) -> Option<&mut Pane> {
        self.all_mut().iter_mut().flat_map(|w| w.panes.iter_mut()).find(|p| p.id == pane_id)
    }

    pub fn rename_pane(&mut self, pane_id: &str, name: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.pane_mut(pane_id) {
            p.name = name.trim().chars().take(60).collect();
            self.changed(cx);
        }
    }

    pub fn set_pane_note(&mut self, pane_id: &str, note: &str, cx: &mut Context<Self>) {
        if let Some(p) = self.pane_mut(pane_id) {
            p.note = note.chars().take(2000).collect();
            self.changed(cx);
        }
    }

    pub fn set_pane_color(&mut self, pane_id: &str, color: Option<PaneColor>, cx: &mut Context<Self>) {
        if let Some(p) = self.pane_mut(pane_id) {
            p.color = color;
            self.changed(cx);
        }
    }

    /// Swaps two terminals' positions in a workspace, like dragging one onto the other.
    pub fn swap_panes(&mut self, a: &str, b: &str, cx: &mut Context<Self>) {
        for ws in self.all_mut() {
            let i = ws.panes.iter().position(|p| p.id == a);
            let j = ws.panes.iter().position(|p| p.id == b);
            if let (Some(i), Some(j)) = (i, j) {
                if i != j {
                    ws.panes.swap(i, j);
                }
                break;
            }
        }
        self.changed(cx);
    }

    /// Takes a terminal out of the workspace it is in, leaving its shell running.
    fn take_pane(&mut self, pane_id: &str) -> Option<Pane> {
        let from = self.find_pane(pane_id).map(|(w, _)| w.id.clone())?;
        let ws = self.ws_mut(&from)?;
        let i = ws.panes.iter().position(|p| p.id == pane_id)?;
        let pane = ws.panes.remove(i);
        if ws.active_pane_id.as_deref() == Some(pane_id) {
            ws.active_pane_id = ws.panes.first().map(|p| p.id.clone());
        }
        Some(pane)
    }

    /// Moves a terminal, with its shell, to the end of another workspace, in this window or any
    /// other. A parked workspace takes it too, and the shell keeps running there until that workspace
    /// is parked again (parking is what stops shells, not arriving in one).
    pub fn move_pane(&mut self, pane_id: &str, to: &str, cx: &mut Context<Self>) {
        let Some((from, _)) = self.find_pane(pane_id) else { return };
        if from.id == to || self.ws(to).is_none() {
            return;
        }
        self.menu = None;
        if let Some(pane) = self.take_pane(pane_id) {
            if let Some(ws) = self.ws_mut(to) {
                ws.active_pane_id = Some(pane.id.clone());
                ws.panes.push(pane);
            }
        }
        self.changed(cx);
    }

    /// Moves a terminal into a workspace of its own, in the window you are working in, and goes there.
    pub fn move_pane_to_new_workspace(&mut self, pane_id: &str, cx: &mut Context<Self>) {
        let Some(pane) = self.take_pane(pane_id) else { return };
        let n = self.all().len() + 1;
        let mut ws = Workspace::new(format!("Workspace {n}"), &self.window_id);
        ws.active_pane_id = Some(pane.id.clone());
        let id = ws.id.clone();
        ws.panes.push(pane);
        self.all_mut().push(ws);
        self.set_active_workspace(&id, cx);
    }

    /// Puts a terminal just before another one of the same workspace (the order of the sidebar).
    pub fn place_pane_before(&mut self, pane_id: &str, before: &str, cx: &mut Context<Self>) {
        if pane_id == before {
            return;
        }
        for ws in self.all_mut() {
            let from = ws.panes.iter().position(|p| p.id == pane_id);
            let to = ws.panes.iter().position(|p| p.id == before);
            if let (Some(from), Some(_)) = (from, to) {
                let pane = ws.panes.remove(from);
                let to = ws.panes.iter().position(|p| p.id == before).unwrap_or(ws.panes.len());
                ws.panes.insert(to, pane);
                break;
            }
        }
        self.changed(cx);
    }
}

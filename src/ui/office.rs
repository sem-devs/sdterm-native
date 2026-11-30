//! The office view: the 3D room of `crate::office`, drawn on a canvas, with the controls to turn it,
//! zoom it and dress it.
//!
//! Drag to turn the room, scroll to come closer, click a person to choose how they look, double-click
//! to go to their terminal.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    AnyWindowHandle, Bounds, Context, Entity, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, Render, ScrollWheelEvent, Task, TitlebarOptions, Window,
    WindowOptions, canvas, div, fill, font, linear_color_stop, linear_gradient, point, px, size,
};

use super::parts::{Icon, icon, icon_button_sized, mix, text_button};
use crate::model::{Hat, Look, OFFICE_THEMES};
use crate::office::{self, Camera, ChunkId, HAIR_STYLES, HAIRS, HATS, Mood, Plan, Poly, SHIRTS, SKINS, SeatInput, ZoneInput};
use crate::state::{AppState, View, pane_label};
use crate::theme::Theme;

/// A person is "at work" while their terminal wrote something this recently.
const BUSY: Duration = Duration::from_millis(1800);
/// How long a bell keeps someone waving, unless you go to their terminal first.
pub const ALERT_FOR: Duration = Duration::from_secs(90);
/// The frame the view redraws at while something moves.
const FRAME: Duration = Duration::from_millis(66);
/// How often it looks at who is doing what while nothing moves.
const CALM: Duration = Duration::from_millis(700);

/// Which workspaces the office shows.
#[derive(Clone)]
pub enum Scope {
    /// Those of one app window: the office that opens inside it.
    Window(String),
    /// All of them, in whatever windows: the office in a window of its own.
    Everywhere,
}

/// A chunk that was built, and the paths painted for it.
pub struct Cached {
    key: u64,
    polys: Rc<Vec<Poly>>,
    paths: Vec<(gpui::Path<Pixels>, Hsla)>,
}

pub struct OfficeView {
    state: Entity<AppState>,
    scope: Scope,
    /// Whether this is the office in its own window (Esc closes the window) or the one inside an app
    /// window (Esc goes back to the terminals).
    popped: bool,
    cam: Camera,
    /// The footprint the camera was fitted to, so it is fitted again when workspaces come or go.
    fitted_to: Option<((f32, f32), (f32, f32))>,
    selected: Option<String>,
    /// The polygons of the last frame, chunk by chunk in the order they were painted: where a click
    /// is looked up.
    painted: Rc<RefCell<Vec<Rc<Vec<Poly>>>>>,
    /// What was built and tessellated for each chunk that does not move, to paint it again as it was.
    cache: Rc<RefCell<HashMap<ChunkId, Cached>>>,
    /// The footprint of the room, for the view to slide over.
    room_bounds: Rc<Cell<((f32, f32), (f32, f32))>>,
    /// How much floor around the desks keeps the outside out of the window, and what it was worked
    /// out for.
    margin: Option<(u64, f32)>,
    /// Whether the pointer is sliding the view instead of turning it.
    panning: bool,
    /// Whether the controls for the room are unfolded.
    room_open: bool,
    /// Whether this window is the one in use: the room stands still when it is not.
    active: bool,
    /// Where the canvas is in the window, at the last frame.
    origin: Rc<Cell<(f32, f32)>>,
    /// The size of the canvas at the last frame, to fit the camera to.
    viewport: Rc<Cell<(f32, f32)>>,
    /// The camera is fitted to the room at the next frame that knows the size of the canvas.
    needs_fit: bool,
    /// The seat at each index of the plan of the last frame.
    seat_panes: Rc<RefCell<Vec<String>>>,
    pressed: Option<(Point<Pixels>, bool)>,
    /// The time of the scene: it runs while the office animates and stands still when it is paused.
    clock: f32,
    last_tick: Instant,
    /// Whether anything is moving: someone at work, or the room turning. When nothing is, the view is
    /// not redrawn at all.
    animating: bool,
    /// What each seat was doing at the last look, to notice a change while calm.
    moods: Vec<Mood>,
    focus: FocusHandle,
    want_focus: bool,
    /// The note about what the office is for, until it is dismissed.
    note_open: bool,
    _tick: Task<()>,
    _observe: gpui::Subscription,
}

impl OfficeView {
    pub fn new(state: Entity<AppState>, scope: Scope, popped: bool, camera: Option<Camera>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Moving while something moves, and only looking now and then when nothing does.
        let _tick = cx.spawn(async move |this, cx| {
            loop {
                let Ok(wait) = this.update(cx, |this, _| if this.animating { FRAME } else { CALM }) else { break };
                cx.background_executor().timer(wait).await;
                if this.update(cx, |this, cx| this.advance(cx)).is_err() {
                    break;
                }
            }
        });
        let _observe = cx.observe(&state, |_, _, cx| cx.notify());
        // A room that is not being looked at stands still.
        cx.observe_window_activation(window, |this, window, cx| {
            this.active = window.is_window_active();
            this.last_tick = Instant::now();
            cx.notify();
        })
        .detach();
        let active = window.is_window_active();
        Self {
            state,
            scope,
            popped,
            cam: camera.unwrap_or_else(|| Camera::fit((0.0, 0.0), (10.0, 10.0))),
            fitted_to: None,
            selected: None,
            painted: Rc::new(RefCell::new(Vec::new())),
            cache: Rc::new(RefCell::new(HashMap::new())),
            room_bounds: Rc::new(Cell::new(((0.0, 0.0), (10.0, 10.0)))),
            margin: None,
            panning: false,
            room_open: false,
            active,
            origin: Rc::new(Cell::new((0.0, 0.0))),
            viewport: Rc::new(Cell::new((0.0, 0.0))),
            needs_fit: camera.is_none(),
            seat_panes: Rc::new(RefCell::new(Vec::new())),
            pressed: None,
            clock: 0.0,
            last_tick: Instant::now(),
            animating: false,
            moods: Vec::new(),
            focus: cx.focus_handle(),
            want_focus: true,
            note_open: true,
            _tick,
            _observe,
        }
    }

    pub fn camera(&self) -> Camera {
        self.cam
    }

    /// One step: the scene moves on while it animates, and while it is calm it only notices that
    /// someone started or stopped working. Paused, it does nothing.
    fn advance(&mut self, cx: &mut Context<Self>) {
        let dt = self.last_tick.elapsed().as_secs_f32().min(0.2);
        self.last_tick = Instant::now();
        let style = self.state.read(cx).data.office.clone();
        if style.paused || !self.active {
            self.animating = false;
            return;
        }
        if self.animating {
            self.clock += dt;
            if style.spin && self.pressed.is_none() {
                self.cam.orbit(0.12 * dt, 0.0);
            }
            cx.notify();
            return;
        }
        let moods: Vec<Mood> = self.zones(cx).iter().flat_map(|z| z.seats.iter().map(|s| s.mood)).collect();
        if moods != self.moods || style.spin {
            self.moods = moods;
            cx.notify();
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popped {
            window.remove_window();
        } else if let Scope::Window(id) = &self.scope {
            let id = id.clone();
            self.state.update(cx, |s, cx| s.set_view_of(&id, View::Terminals, cx));
        }
    }

    /// The workspaces of this window as areas of the floor, with a seat for every terminal.
    fn zones(&self, cx: &Context<Self>) -> Vec<ZoneInput> {
        let state = self.state.read(cx);
        let workspaces = match &self.scope {
            Scope::Window(id) => state.mine_of(id),
            Scope::Everywhere => state.all().iter().collect(),
        };
        workspaces
            .into_iter()
            .filter(|w| !w.parked)
            .filter_map(|ws| {
                let seats: Vec<SeatInput> = ws
                    .panes
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.kind.is_terminal())
                    .map(|(i, p)| {
                        let program = state.programs.get(&p.id);
                        let quiet = state.sessions.get(&p.id).map(|s| s.view.read(cx).quiet_for());
                        let alert = state.alerts.get(&p.id).is_some_and(|t| t.elapsed() < ALERT_FOR);
                        let mood = match (program.is_some(), quiet) {
                            (false, _) => Mood::Empty,
                            _ if alert => Mood::Alert,
                            (true, Some(q)) if q < BUSY => Mood::Working,
                            _ => Mood::Idle,
                        };
                        SeatInput {
                            pane: p.id.clone(),
                            label: pane_label(p, i, state.auto_titles.get(&p.id).map(String::as_str)),
                            agent: program.and_then(|p| p.agent),
                            program: program.map(|p| p.name.clone()),
                            mood,
                        }
                    })
                    .collect();
                (!seats.is_empty()).then(|| ZoneInput { name: ws.name.clone(), seats })
            })
            .collect()
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent) {
        // The right button, or shift with the left, slides the view; the left turns it.
        self.panning = ev.button == MouseButton::Right || ev.modifiers.shift;
        self.pressed = Some((ev.position, false));
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some((last, moved)) = self.pressed else { return };
        if ev.pressed_button.is_none() {
            self.pressed = None;
            return;
        }
        let (dx, dy) = (f32::from(ev.position.x - last.x), f32::from(ev.position.y - last.y));
        let far = moved || dx.abs() + dy.abs() > 4.0;
        if far {
            if self.panning {
                self.cam.pan(dx, dy, self.room_bounds.get());
            } else {
                self.cam.orbit(-dx * 0.008, dy * 0.006);
            }
            cx.notify();
        }
        self.pressed = Some((if far { ev.position } else { last }, far));
    }

    fn mouse_up(&mut self, ev: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some((_, moved)) = self.pressed.take() else { return };
        if moved {
            return;
        }
        let (ox, oy) = self.origin.get();
        let at = (f32::from(ev.position.x) - ox, f32::from(ev.position.y) - oy);
        let hit = office::pick(self.painted.borrow().iter().map(|c| c.as_slice()), at).and_then(|i| self.seat_panes.borrow().get(i).cloned());
        match hit {
            Some(pane) if ev.click_count >= 2 => {
                self.selected = Some(pane.clone());
                self.state.update(cx, |s, cx| {
                    s.focus_pane_and_select(&pane, cx);
                    if let Some(window) = s.pane_window(&pane) {
                        s.reveal_window(&window, cx);
                    }
                });
            }
            other => self.selected = other,
        }
        cx.notify();
    }

    fn scroll(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let dy = f32::from(ev.delta.pixel_delta(px(16.)).y);
        self.cam.zoom((1.0 - dy * 0.004).clamp(0.8, 1.25));
        cx.notify();
    }

    fn set_look(&mut self, pane: &str, change: impl FnOnce(&mut Look), default: Look, cx: &mut Context<Self>) {
        let pane = pane.to_string();
        self.state.update(cx, |s, cx| {
            s.update_office(cx, |o| {
                let look = o.looks.entry(pane).or_insert(default);
                change(look);
            })
        });
    }
}

fn rgba(c: office::Rgb) -> Hsla {
    gpui::Rgba { r: c.0, g: c.1, b: c.2, a: 1.0 }.into()
}

/// The path of a polygon, a little larger than it is so neighbours leave no hairline between them,
/// and what to fill it with.
fn path_of(origin: (f32, f32), poly: &Poly) -> Option<(gpui::Path<Pixels>, Hsla)> {
    let n = poly.pts.len() as f32;
    let cx = poly.pts.iter().map(|p| p.0).sum::<f32>() / n;
    let cy = poly.pts.iter().map(|p| p.1).sum::<f32>() / n;
    // Translucent things are not grown: the overlap would show.
    let grow_by = if poly.alpha < 0.95 { 0.0 } else { 0.5 };
    let mut path = PathBuilder::fill();
    for (i, (x, y)) in poly.pts.iter().enumerate() {
        let (dx, dy) = (x - cx, y - cy);
        let len = (dx * dx + dy * dy).sqrt().max(0.001);
        let grow = grow_by / len;
        let p = point(px(origin.0 + x + dx * grow), px(origin.1 + y + dy * grow));
        if i == 0 {
            path.move_to(p);
        } else {
            path.line_to(p);
        }
    }
    path.close();
    path.build().ok().map(|p| (p, rgba(poly.color).opacity(poly.alpha)))
}

/// What makes a chunk look the way it does: the camera, the window, the style, and what the chunk
/// holds. When none of it changed, what was painted last time is still right.
fn chunk_key(plan: &Plan, style: &crate::model::OfficeStyle, cam: &Camera, viewport: (f32, f32), origin: (f32, f32), id: ChunkId) -> u64 {
    let mut h = DefaultHasher::new();
    for v in [cam.yaw, cam.pitch, cam.distance, cam.target.x, cam.target.y, cam.target.z, viewport.0, viewport.1, origin.0, origin.1, plan.min.0, plan.min.1, plan.max.0, plan.max.1] {
        v.to_bits().hash(&mut h);
    }
    (style.theme, style.plants, style.windows, style.lounge, style.games, style.meeting).hash(&mut h);
    match id {
        ChunkId::Room => {
            for z in &plan.zones {
                for v in [z.min.0, z.min.1, z.max.0, z.max.1] {
                    v.to_bits().hash(&mut h);
                }
            }
            plan.areas.len().hash(&mut h);
        }
        ChunkId::Plant(i) => i.hash(&mut h),
        ChunkId::Station(i) => {
            if let Some(seat) = plan.seats.get(i) {
                (&seat.pane, seat.mood, seat.agent, seat.at.x.to_bits(), seat.at.z.to_bits()).hash(&mut h);
                let look = style.looks.get(&seat.pane).copied().unwrap_or_else(|| office::default_look(seat.agent, &seat.pane));
                (look.shirt, look.hair, look.skin, look.hat, look.style, look.glasses).hash(&mut h);
            }
        }
    }
    h.finish()
}

/// Writes `text` centered on `at`, on a rounded plate when `plate` is given.
fn paint_text(
    window: &mut Window,
    cx: &mut gpui::App,
    text: &str,
    at: (f32, f32),
    size_px: f32,
    color: Hsla,
    bold: bool,
    plate: Option<Hsla>,
) {
    // One line only: the shaper refuses a line break, and a name never has one worth keeping.
    let text = text.replace(['\n', '\r'], " ");
    let text = text.as_str();
    if text.is_empty() {
        return;
    }
    let mut face = font(".SystemUIFont");
    if bold {
        face.weight = FontWeight::SEMIBOLD;
    }
    let run = gpui::TextRun { len: text.len(), font: face, color, background_color: None, underline: None, strikethrough: None };
    let line = window.text_system().shape_line(text.to_string().into(), px(size_px), &[run], None);
    let width = f32::from(line.width);
    let origin = point(px(at.0 - width / 2.0), px(at.1 - size_px * 0.65));
    if let Some(plate) = plate {
        let bounds = Bounds { origin: point(origin.x - px(6.), origin.y - px(2.)), size: size(px(width + 12.), px(size_px * 1.3 + 4.)) };
        window.paint_quad(fill(bounds, plate).corner_radii(px(6.)));
    }
    let _ = line.paint(origin, px(size_px * 1.3), window, cx);
}

fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    on: bool,
    theme: &Theme,
    click: impl Fn(&mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let (primary, hover) = (theme.primary, theme.accent);
    div()
        .id(id)
        .flex()
        .items_center()
        .h(px(26.))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .text_size(px(12.))
        .border_1()
        .border_color(if on { primary } else { gpui::transparent_black() })
        .bg(if on { primary.opacity(0.14) } else { gpui::transparent_black() })
        .text_color(if on { primary } else { theme.foreground })
        .hover(move |s| s.bg(hover))
        .child(label.into())
        .on_click(move |_, _, cx| click(cx))
}

fn swatch(id: impl Into<gpui::ElementId>, color: Hsla, on: bool, theme: &Theme, click: impl Fn(&mut gpui::App) + 'static) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .size(px(22.))
        .rounded(px(6.))
        .cursor_pointer()
        .bg(color)
        .border_2()
        .border_color(if on { theme.foreground } else { gpui::transparent_black() })
        .on_click(move |_, _, cx| click(cx))
}

/// A button with a small icon and a word, for the controls laid over the room.
fn tool_button(
    id: impl Into<gpui::ElementId>,
    glyph: Icon,
    label: &'static str,
    on: bool,
    theme: &Theme,
    click: impl Fn(&mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let (primary, hover) = (theme.primary, theme.accent);
    let color = if on { primary } else { theme.foreground };
    div()
        .id(id)
        .flex()
        .items_center()
        .gap_1p5()
        .h(px(28.))
        .px_2()
        .rounded_md()
        .cursor_pointer()
        .text_size(px(12.))
        .border_1()
        .border_color(if on { primary } else { gpui::transparent_black() })
        .bg(if on { primary.opacity(0.14) } else { gpui::transparent_black() })
        .text_color(color)
        .hover(move |s| s.bg(hover))
        .child(icon(glyph, 14., color))
        .child(label)
        .on_click(move |_, _, cx| click(cx))
}

impl Render for OfficeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.want_focus {
            self.want_focus = false;
            window.focus(&self.focus);
        }
        let theme = cx.global::<Theme>().clone();
        let zones = self.zones(cx);
        let seat_info: Vec<(String, String, Option<crate::activity::Agent>, Option<String>, Mood)> = zones
            .iter()
            .flat_map(|z| z.seats.iter().map(|s| (s.pane.clone(), s.label.clone(), s.agent, s.program.clone(), s.mood)))
            .collect();
        let style = self.state.read(cx).data.office.clone();
        let viewport = self.viewport.get();
        // The room: the floor goes as far around the desks as it takes for the window to be full of
        // it from any side, so that nothing outside the office is ever on screen.
        let mut plan = office::plan(&zones);
        let key = {
            let mut h = DefaultHasher::new();
            for v in [plan.content_min.0, plan.content_min.1, plan.content_max.0, plan.content_max.1, viewport.0, viewport.1] {
                v.to_bits().hash(&mut h);
            }
            (style.lounge, style.games, style.meeting).hash(&mut h);
            h.finish()
        };
        let margin = match self.margin {
            Some((k, m)) if k == key => m,
            _ => {
                let m = office::cover_margin(&plan, &style, viewport);
                self.margin = Some((key, m));
                m
            }
        };
        office::furnish(&mut plan, &style, margin);
        let plan: Rc<Plan> = Rc::new(plan);
        self.room_bounds.set((plan.min, plan.max));
        *self.seat_panes.borrow_mut() = plan.seats.iter().map(|s| s.pane.clone()).collect();
        self.moods = seat_info.iter().map(|s| s.4).collect();
        self.animating = !style.paused && (style.spin || self.moods.iter().any(|m| matches!(m, Mood::Working | Mood::Alert)));

        // The camera sees the whole room again when the room changes size.
        let footprint = (plan.content_min, plan.content_max);
        if self.fitted_to != Some(footprint) {
            let fit = Camera::fit(plan.content_min, plan.content_max);
            self.cam.target = fit.target;
            self.cam.distance = fit.distance;
            self.cam.max_distance = fit.max_distance;
            self.fitted_to = Some(footprint);
            self.needs_fit = true;
        }
        if self.needs_fit && viewport.0 > 50.0 {
            self.cam.fit_to(plan.content_min, plan.content_max, viewport);
            self.needs_fit = false;
        }
        if self.selected.as_ref().is_some_and(|p| !plan.seats.iter().any(|s| &s.pane == p)) {
            self.selected = None;
        }

        let (cam, t) = (self.cam, self.clock);
        let (painted_out, cache, origin_out, viewport_out) = (self.painted.clone(), self.cache.clone(), self.origin.clone(), self.viewport.clone());
        let selected = self.selected.clone();
        let (plan_paint, style_paint, ink, plate) = (plan.clone(), style.clone(), theme.foreground, mix(theme.background, theme.foreground, 0.04).opacity(0.86));
        let night = style.theme == crate::model::OfficeTheme::Night;
        // Above the walls, where nothing was built, is the color of a wall in shade.
        let back = rgba(office::backdrop(style.theme));
        let (sky_top, sky_bottom) = (back.opacity(1.0), mix(back, gpui::hsla(0.0, 0.0, 0.0, 1.0), 0.25));
        let primary = theme.primary;
        let scene = canvas(
            |bounds, _, _| bounds,
            move |bounds, _, window, cx| {
                let viewport = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let origin = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
                origin_out.set(origin);
                viewport_out.set(viewport);
                window.paint_quad(fill(bounds, linear_gradient(180., linear_color_stop(sky_top, 0.0), linear_color_stop(sky_bottom, 1.0))));

                // Chunk by chunk, far to near. What does not move is built and tessellated once and
                // painted again from what was kept; only what moves is made anew every frame.
                let order = office::chunk_order(&plan_paint, &style_paint, &cam);
                let mut painted: Vec<Rc<Vec<Poly>>> = Vec::with_capacity(order.len());
                cache.borrow_mut().retain(|id, _| order.contains(id));
                for id in order {
                    let dynamic = office::is_dynamic(&plan_paint, id);
                    let key = chunk_key(&plan_paint, &style_paint, &cam, viewport, origin, id);
                    if !dynamic {
                        if let Some(kept) = cache.borrow().get(&id).filter(|c| c.key == key) {
                            for (path, color) in &kept.paths {
                                window.paint_path(path.clone(), *color);
                            }
                            painted.push(kept.polys.clone());
                            continue;
                        }
                    }
                    let chunk = office::build_chunk(&plan_paint, &style_paint, &cam, t, id);
                    let polys = Rc::new(office::draw(&chunk.parts, &cam, viewport));
                    let paths: Vec<(gpui::Path<Pixels>, Hsla)> = polys.iter().filter_map(|p| path_of(origin, p)).collect();
                    if dynamic {
                        for (path, color) in paths {
                            window.paint_path(path, color);
                        }
                    } else {
                        for (path, color) in &paths {
                            window.paint_path(path.clone(), *color);
                        }
                        cache.borrow_mut().insert(id, Cached { key, polys: polys.clone(), paths });
                    }
                    painted.push(polys);
                }

                // A ring around the person you clicked.
                if let Some(pane) = &selected {
                    if let Some(i) = plan_paint.seats.iter().position(|s| &s.pane == pane) {
                        let mut lo = (f32::MAX, f32::MAX);
                        let mut hi = (f32::MIN, f32::MIN);
                        for p in painted.iter().flat_map(|c| c.iter()).filter(|p| p.owner == Some(i)).flat_map(|p| p.pts.iter()) {
                            lo = (lo.0.min(p.0), lo.1.min(p.1));
                            hi = (hi.0.max(p.0), hi.1.max(p.1));
                        }
                        if lo.0 < hi.0 {
                            let pad = 8.0;
                            let ring = Bounds {
                                origin: point(px(origin.0 + lo.0 - pad), px(origin.1 + lo.1 - pad)),
                                size: size(px(hi.0 - lo.0 + 2.0 * pad), px(hi.1 - lo.1 + 2.0 * pad)),
                            };
                            window.paint_quad(gpui::outline(ring, primary, gpui::BorderStyle::Solid).corner_radii(px(10.)));
                        }
                    }
                }

                // Names of the areas, on their rugs.
                for zone in &plan_paint.zones {
                    if let Some(((x, y), _)) = cam.project(office::zone_anchor(zone), viewport) {
                        let color = if night { gpui::hsla(0.0, 0.0, 0.92, 0.85) } else { gpui::hsla(0.0, 0.0, 0.12, 0.75) };
                        paint_text(window, cx, &zone.name, (origin.0 + x + 40.0, origin.1 + y), 12.0, color, true, None);
                    }
                }
                // Names over the desks.
                if style_paint.names {
                    for seat in &plan_paint.seats {
                        if let Some(((x, y), _)) = cam.project(office::label_anchor(seat), viewport) {
                            let at = (origin.0 + x, origin.1 + y);
                            let state = match seat.mood {
                                Mood::Working => "working",
                                Mood::Idle => "waiting",
                                Mood::Alert => "needs you",
                                Mood::Empty => "free",
                            };
                            let who = seat.agent.map(|a| a.label().to_string()).or_else(|| seat.program.clone());
                            let sub = match who {
                                Some(who) => format!("{who} \u{b7} {state}"),
                                None => state.to_string(),
                            };
                            paint_text(window, cx, &seat.label, (at.0, at.1 - 8.0), 12.0, ink, true, Some(plate));
                            paint_text(window, cx, &sub, (at.0, at.1 + 9.0), 10.5, ink.opacity(0.7), false, None);
                        }
                    }
                }
                *painted_out.borrow_mut() = painted;
            },
        )
        .absolute()
        .size_full();

        let view = cx.entity();
        let mut stage = div()
            .id("office-stage")
            .key_context("Office")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .overflow_hidden()
            .cursor_grab()
            .child(scene)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                if ev.keystroke.key == "escape" {
                    this.close(window, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev, window, _| {
                window.focus(&this.focus);
                this.mouse_down(ev)
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, ev, window, _| {
                window.focus(&this.focus);
                this.mouse_down(ev)
            }))
            .on_mouse_move(cx.listener(|this, ev, _, cx| this.mouse_move(ev, cx)))
            .on_mouse_up(MouseButton::Right, cx.listener(|this, ev, _, cx| this.mouse_up(ev, cx)))
            .on_mouse_up_out(MouseButton::Right, cx.listener(|this, ev, _, cx| this.mouse_up(ev, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, ev, _, cx| this.mouse_up(ev, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, ev, _, cx| this.mouse_up(ev, cx)))
            .on_scroll_wheel(cx.listener(|this, ev, _, cx| this.scroll(ev, cx)));

        if plan.seats.is_empty() {
            stage = stage.child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_foreground)
                    .child("The office is empty. Open a terminal in a workspace and it gets a desk."),
            );
        }

        // Controls over the room, at the top left: leave, stop, move out; then the room itself.
        let (muted, border) = (theme.muted_foreground, theme.border);
        let panel_bg = mix(theme.background, theme.foreground, 0.05).opacity(0.95);
        let mut room = div()
            .absolute()
            .top_3()
            .left_3()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_lg()
            .border_1()
            .border_color(border)
            .bg(panel_bg)
            .text_size(px(12.));

        let mut actions = div().flex().items_center().gap_1();
        if !self.popped {
            let leave = self.state.clone();
            let window_id = match &self.scope {
                Scope::Window(id) => id.clone(),
                Scope::Everywhere => String::new(),
            };
            actions = actions.child(tool_button("office-back", Icon::ArrowLeft, "Terminals", false, &theme, move |cx| {
                let id = window_id.clone();
                leave.update(cx, |s, cx| s.set_view_of(&id, View::Terminals, cx))
            }));
        }
        let paused = style.paused;
        let toggle_pause = self.state.clone();
        actions = actions.child(tool_button(
            "office-pause",
            if paused { Icon::Play } else { Icon::Pause },
            if paused { "Resume" } else { "Pause" },
            paused,
            &theme,
            move |cx| toggle_pause.update(cx, |s, cx| s.update_office(cx, |o| o.paused = !o.paused)),
        ));
        if !self.popped {
            let pop = self.state.clone();
            actions = actions.child(tool_button("office-pop", Icon::ArrowSquareOut, "Own window", false, &theme, move |cx| {
                open_window(cx, &pop);
                // It has moved out: this window goes back to its terminals.
                pop.update(cx, |s, cx| {
                    let id = s.window_id.clone();
                    s.set_view_of(&id, View::Terminals, cx)
                });
            }));
        }
        let open_room = view.clone();
        actions = actions.child(tool_button("office-room", Icon::Cube, "Customize", self.room_open, &theme, move |cx| {
            open_room.update(cx, |v, cx| {
                v.room_open = !v.room_open;
                cx.notify()
            })
        }));
        room = room.child(actions);
        if self.room_open {
            room = room.child(div().text_color(muted).text_size(px(11.)).mt_1().child("Look"));
            let mut themes = div().flex().gap_1();
            for (i, t) in OFFICE_THEMES.iter().enumerate() {
                let (state, t) = (self.state.clone(), *t);
                themes = themes.child(chip(("office-theme", i), t.label(), style.theme == t, &theme, move |cx| {
                    state.update(cx, |s, cx| s.update_office(cx, |o| o.theme = t))
                }));
            }
            let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut crate::model::OfficeStyle)| {
                let state = self.state.clone();
                chip(id, label, on, &theme, move |cx| state.update(cx, |s, cx| s.update_office(cx, f)))
            };
            room = room.child(themes).child(
                div()
                    .flex()
                    .gap_1()
                    .child(toggle("office-plants", "Plants", style.plants, |o| o.plants = !o.plants))
                    .child(toggle("office-windows", "Windows", style.windows, |o| o.windows = !o.windows))
                    .child(toggle("office-names", "Names", style.names, |o| o.names = !o.names))
                    .child(toggle("office-spin", "Spin", style.spin, |o| o.spin = !o.spin)),
            );
            room = room.child(div().text_color(muted).text_size(px(11.)).mt_1().child("Areas")).child(
                div()
                    .flex()
                    .gap_1()
                    .child(toggle("office-lounge", "Lounge", style.lounge, |o| o.lounge = !o.lounge))
                    .child(toggle("office-games", "Games", style.games, |o| o.games = !o.games))
                    .child(toggle("office-meeting", "Meeting room", style.meeting, |o| o.meeting = !o.meeting)),
            );
        }
        if paused {
            room = room.child(div().text_color(muted).text_size(px(11.)).child("Paused: nothing moves and nothing is redrawn."));
        }
        stage = stage.child(room);

        // Zoom and reset, at the bottom left.
        let (zin, zout, reset) = (view.clone(), view.clone(), view.clone());
        stage = stage.child(
            div()
                .absolute()
                .bottom_3()
                .left_3()
                .flex()
                .items_center()
                .gap_1()
                .p_1()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .bg(panel_bg)
                .child(icon_button_sized("office-zoom-in", Icon::Plus, 26., 14., "Come closer", &theme, move |cx| {
                    zin.update(cx, |v, cx| {
                        v.cam.zoom(0.8);
                        cx.notify()
                    })
                }))
                .child(icon_button_sized("office-zoom-out", Icon::Minus, 26., 14., "Step back", &theme, move |cx| {
                    zout.update(cx, |v, cx| {
                        v.cam.zoom(1.25);
                        cx.notify()
                    })
                }))
                .child(icon_button_sized("office-reset", Icon::Refresh, 26., 14., "See the whole room", &theme, move |cx| {
                    reset.update(cx, |v, cx| {
                        v.fitted_to = None;
                        v.needs_fit = true;
                        v.cam.yaw = office::DEFAULT_YAW;
                        v.cam.pitch = office::DEFAULT_PITCH;
                        cx.notify()
                    })
                }))
                .child(div().px_2().text_size(px(11.)).text_color(muted).child("Drag to turn \u{b7} right-drag to move \u{b7} scroll to zoom \u{b7} double-click to open \u{b7} Esc to leave")),
        );

        // The person you clicked: how they look, and a way to their terminal.
        if let Some(pane) = self.selected.clone() {
            if let Some((_, label, agent, program, mood)) = seat_info.iter().find(|s| s.0 == pane).cloned() {
                let default = office::default_look(agent, &pane);
                let current = style.looks.get(&pane).copied().unwrap_or(default);
                let who = agent.map(|a| a.label().to_string()).or(program).unwrap_or_else(|| "Nobody at this desk".to_string());
                let section = |title: &'static str| div().mt_2().text_size(px(11.)).text_color(muted).child(title);
                let swatches = |id: &'static str, colors: Vec<Hsla>, chosen: usize, pick: fn(&mut Look, u8)| {
                    let mut row = div().flex().flex_wrap().gap_1();
                    for (i, c) in colors.into_iter().enumerate() {
                        let (v, p) = (view.clone(), pane.clone());
                        row = row.child(swatch((id, i), c, chosen == i, &theme, move |cx| {
                            v.update(cx, |v, cx| v.set_look(&p, |l| pick(l, i as u8), default, cx))
                        }));
                    }
                    row
                };
                let shirts = swatches("shirt", SHIRTS.iter().map(|c| rgba(*c)).collect(), current.shirt as usize, |l, i| l.shirt = i);
                let hairs = swatches("hair", HAIRS.iter().map(|c| rgba(*c)).collect(), current.hair as usize, |l, i| l.hair = i);
                let skins = swatches("skin", SKINS.iter().map(|c| rgba(*c)).collect(), current.skin as usize, |l, i| l.skin = i);
                let mut cuts = div().flex().flex_wrap().gap_1();
                for (i, name) in HAIR_STYLES.iter().enumerate() {
                    let (v, p) = (view.clone(), pane.clone());
                    cuts = cuts.child(chip(("cut", i), *name, current.style as usize % HAIR_STYLES.len() == i, &theme, move |cx| {
                        v.update(cx, |v, cx| v.set_look(&p, |l| l.style = i as u8, default, cx))
                    }));
                }
                let (v, p) = (view.clone(), pane.clone());
                cuts = cuts.child(chip("glasses", "Glasses", current.glasses, &theme, move |cx| {
                    v.update(cx, |v, cx| v.set_look(&p, |l| l.glasses = !l.glasses, default, cx))
                }));
                let mut hats = div().flex().flex_wrap().gap_1();
                for (i, hat) in HATS.iter().enumerate() {
                    let (v, p, hat): (_, _, Hat) = (view.clone(), pane.clone(), *hat);
                    hats = hats.child(chip(("hat", i), hat.label(), current.hat == hat, &theme, move |cx| {
                        v.update(cx, |v, cx| v.set_look(&p, |l| l.hat = hat, default, cx))
                    }));
                }
                let (go_state, go_pane, reset_state, reset_pane, close_view) =
                    (self.state.clone(), pane.clone(), self.state.clone(), pane.clone(), view.clone());
                let status = match mood {
                    Mood::Working => "Working now",
                    Mood::Idle => "Waiting for you",
                    Mood::Alert => "Rang the bell: it needs you",
                    Mood::Empty => "At the prompt",
                };
                stage = stage.child(
                    div()
                        .id("office-look")
                        .absolute()
                        .top_3()
                        .right_3()
                        .bottom_3()
                        .w(px(262.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .p_3()
                        .gap_1()
                        .rounded_lg()
                        .border_1()
                        .border_color(border)
                        .bg(panel_bg)
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).truncate().child(label))
                                .child(icon_button_sized("office-close-panel", Icon::X, 22., 12., "Close", &theme, move |cx| {
                                    close_view.update(cx, |v, cx| {
                                        v.selected = None;
                                        cx.notify()
                                    })
                                })),
                        )
                        .child(div().text_color(muted).child(format!("{who} \u{b7} {status}")))
                        .child(section("Shirt"))
                        .child(shirts)
                        .child(section("Hair color"))
                        .child(hairs)
                        .child(section("Hair and glasses"))
                        .child(cuts)
                        .child(section("Skin"))
                        .child(skins)
                        .child(section("Hat"))
                        .child(hats)
                        .child(
                            div()
                                .mt_2()
                                .flex()
                                .gap_1()
                                .child(text_button("office-go", "Open terminal", &theme, true, move |cx| {
                                    let pane = go_pane.clone();
                                    go_state.update(cx, |s, cx| {
                                        s.focus_pane_and_select(&pane, cx);
                                        if let Some(window) = s.pane_window(&pane) {
                                            s.reveal_window(&window, cx);
                                        }
                                    })
                                }))
                                .child(text_button("office-reset-look", "Reset look", &theme, false, move |cx| {
                                    let pane = reset_pane.clone();
                                    reset_state.update(cx, |s, cx| s.update_office(cx, |o| {
                                        o.looks.remove(&pane);
                                    }))
                                })),
                        ),
                );
            }
        }

        // A word of advice, every time the office is opened.
        let note = self.note_open.then(|| {
            let dismiss = view.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap_3()
                .px_4()
                .py_2()
                .border_b_1()
                .border_color(border)
                .bg(theme.primary.opacity(0.10))
                .text_size(px(12.))
                .text_color(theme.foreground)
                .child(div().flex_1().min_w(px(0.)).child(NOTE))
                .child(icon_button_sized("office-note-close", Icon::X, 22., 12., "Got it", &theme, move |cx| {
                    dismiss.update(cx, |v, cx| {
                        v.note_open = false;
                        cx.notify()
                    })
                }))
        });

        div().size_full().flex().flex_col().bg(theme.background).children(note).child(div().flex_1().min_h(px(0.)).child(stage))
    }
}

/// What the office says about itself when it opens.
const NOTE: &str = "Want to waste some of your computer's resources for nothing? We recommend switching on this 3D Office mode. \
It is a complete waste of time, but if you want to show it off to your friends on social media, be our guest: we made it just for you!";

/// Opens the office in a window of its own, or brings the one that is open to the front. It shows
/// every workspace, whatever window it is in.
pub fn open_window(cx: &mut gpui::App, state: &Entity<AppState>) {
    if let Some(handle) = state.read(cx).office_window {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let saved = state.read(cx).data.widget_bounds.get("Office").copied();
    let default = Bounds::centered(None, size(px(1180.), px(760.)), cx);
    let options = WindowOptions {
        titlebar: Some(TitlebarOptions { title: Some("sdterm office".into()), appears_transparent: false, traffic_light_position: None }),
        window_bounds: Some(super::opening_bounds(saved, default, cx)),
        window_min_size: Some(size(px(520.), px(360.))),
        ..Default::default()
    };
    let owner = state.clone();
    let opened: Option<AnyWindowHandle> = cx
        .open_window(options, move |window, cx| {
            let bounds_state = owner.clone();
            cx.new(|cx| {
                cx.observe_window_bounds(window, move |_, window, cx| {
                    super::remember_bounds(&bounds_state, true, "Office", window, cx);
                })
                .detach();
                OfficeView::new(owner.clone(), Scope::Everywhere, true, None, window, cx)
            })
        })
        .ok()
        .map(Into::into);
    if let Some(handle) = opened {
        state.update(cx, |s, _| s.office_window = Some(handle));
    }
}

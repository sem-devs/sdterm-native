//! The office: a small 3D room where every terminal is a desk, and a terminal with an agent or a
//! program running has someone sitting at it.
//!
//! This is the whole of the 3D and none of the window: a camera that orbits, the plan of the room, the
//! scene built out of solids (`scene`, `geom`) and the polygons to draw. The view only paints what
//! [`draw`] returns, so all of it can be tested without a screen.
//!
//! The 3D is honest: a real perspective camera, shaded faces and solids sorted far to near. Round
//! things are cut into flat faces, finely when the room is close and coarsely when it is far.

mod geom;
mod scene;

use std::f32::consts::PI;

use crate::activity::Agent;
use crate::model::{Hat, Look, OfficeStyle, OfficeTheme};

pub use geom::{V3, v3};
pub use scene::{ChunkId, build_chunk, chunk_order, is_dynamic};
#[cfg(test)]
pub use scene::{build, chunk_ids};

use geom::Face;

// ---- The camera --------------------------------------------------------------------------------

/// An orbiting camera: it looks at `target` from `distance`, at the angles `yaw` (around) and
/// `pitch` (up).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub target: V3,
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    /// How far out it may go: farther than this, the room would not fill the window any more.
    pub max_distance: f32,
    /// How low it may look: lower than this, the top of a wide window would see the floor so far away
    /// that no room could cover it.
    pub min_pitch: f32,
    /// Vertical field of view in radians.
    pub fov: f32,
}

pub const DEFAULT_YAW: f32 = 0.62;
pub const DEFAULT_PITCH: f32 = 0.74;
pub const MIN_PITCH: f32 = 0.45;
/// How far from the eye the floor seen at the top of the window may be.
const REACH: f32 = 34.0;
/// The most floor added around the desks to fill the window.
const MAX_MARGIN: f32 = 12.0;
pub const MAX_PITCH: f32 = 1.45;

impl Camera {
    /// A camera that sees the whole of a room with the given footprint.
    pub fn fit(min: (f32, f32), max: (f32, f32)) -> Self {
        let (w, d) = (max.0 - min.0, max.1 - min.1);
        Camera {
            target: v3((min.0 + max.0) / 2.0, 0.6, (min.1 + max.1) / 2.0),
            yaw: DEFAULT_YAW,
            pitch: DEFAULT_PITCH,
            distance: (w * w + d * d).sqrt().max(7.0) * 0.92,
            max_distance: (w * w + d * d).sqrt().max(7.0) * 1.0,
            min_pitch: MIN_PITCH,
            fov: 0.72,
        }
    }

    pub fn eye(&self) -> V3 {
        let dir = v3(self.pitch.cos() * self.yaw.sin(), self.pitch.sin(), self.pitch.cos() * self.yaw.cos());
        self.target.add(dir.scale(self.distance))
    }

    fn basis(&self) -> (V3, V3, V3) {
        let forward = self.target.sub(self.eye()).unit();
        let right = forward.cross(v3(0.0, 1.0, 0.0)).unit();
        let up = right.cross(forward).unit();
        (right, up, forward)
    }

    /// Where `p` lands on a screen of `viewport` pixels, and how far in front of the camera it is.
    /// None for a point behind the camera.
    pub fn project(&self, p: V3, viewport: (f32, f32)) -> Option<((f32, f32), f32)> {
        let (right, up, forward) = self.basis();
        let rel = p.sub(self.eye());
        let depth = rel.dot(forward);
        if depth < 0.2 {
            return None;
        }
        let scale = viewport.1 / 2.0 / (self.fov / 2.0).tan();
        Some(((viewport.0 / 2.0 + rel.dot(right) / depth * scale, viewport.1 / 2.0 - rel.dot(up) / depth * scale), depth))
    }

    /// Moves the camera back until the whole room is on a screen of `viewport` pixels, with a little
    /// room around it. The room's corners, floor and walls, are what has to fit.
    pub fn fit_to(&mut self, min: (f32, f32), max: (f32, f32), viewport: (f32, f32)) {
        if viewport.0 < 50.0 || viewport.1 < 50.0 {
            return;
        }
        let corners: Vec<V3> = [min.0, max.0]
            .iter()
            .flat_map(|&x| [min.1, max.1].into_iter().flat_map(move |z| [-0.4f32, 2.9].into_iter().map(move |y| v3(x, y, z))))
            .collect();
        let inside = |cam: &Camera| {
            corners.iter().all(|&c| {
                cam.project(c, viewport).is_some_and(|((x, y), _)| {
                    x > viewport.0 * 0.04 && x < viewport.0 * 0.96 && y > viewport.1 * 0.06 && y < viewport.1 * 0.94
                })
            })
        };
        let mut probe = *self;
        let (mut lo, mut hi) = (3.0f32, 80.0f32);
        probe.distance = hi;
        if !inside(&probe) {
            self.distance = hi;
            return;
        }
        // The nearest distance at which everything fits.
        for _ in 0..24 {
            probe.distance = (lo + hi) / 2.0;
            if inside(&probe) { hi = probe.distance } else { lo = probe.distance }
        }
        self.distance = hi;
        self.max_distance = hi * 1.1;
        self.min_pitch = self.min_pitch_for(viewport);
        self.pitch = self.pitch.max(self.min_pitch);
    }

    /// The lowest the camera may look for the top corners of a window of `viewport` pixels to see the
    /// floor no farther than `REACH` meters from the eye, standing as far out as it may.
    fn min_pitch_for(&self, viewport: (f32, f32)) -> f32 {
        let hy = (self.fov / 2.0).tan();
        let hx = hy * viewport.0 / viewport.1;
        let mut pitch = MIN_PITCH;
        while pitch < 1.2 {
            let (sin, cos) = pitch.sin_cos();
            let drop = sin - hy * cos;
            let height = 0.6 + self.max_distance * sin;
            let run = (hx * hx + (cos + hy * sin).powi(2)).sqrt();
            if drop > 1e-3 && height * run / drop <= REACH {
                break;
            }
            pitch += 0.01;
        }
        pitch
    }

    pub fn orbit(&mut self, dyaw: f32, dpitch: f32) {
        self.yaw = (self.yaw + dyaw).rem_euclid(2.0 * PI);
        self.pitch = (self.pitch + dpitch).clamp(self.min_pitch, MAX_PITCH);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(3.0, self.max_distance.max(3.0));
    }

    /// Slides the view over the floor by `dx` and `dy` screen pixels, without leaving `bounds`.
    pub fn pan(&mut self, dx: f32, dy: f32, bounds: ((f32, f32), (f32, f32))) {
        let (right, _, forward) = self.basis();
        let ground = v3(forward.x, 0.0, forward.z).unit();
        // A pixel is as many meters as the view is far, over the height of the screen's half.
        let per_pixel = 2.0 * self.distance * (self.fov / 2.0).tan() / 800.0;
        let moved = self.target.add(right.scale(-dx * per_pixel)).add(ground.scale(dy * per_pixel));
        self.target = v3(moved.x.clamp(bounds.0.0, bounds.1.0), self.target.y, moved.z.clamp(bounds.0.1, bounds.1.1));
    }
}

// ---- Colors and the parts of a scene -----------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub f32, pub f32, pub f32);

pub const fn hex(c: u32) -> Rgb {
    Rgb(((c >> 16) & 0xFF) as f32 / 255.0, ((c >> 8) & 0xFF) as f32 / 255.0, (c & 0xFF) as f32 / 255.0)
}

impl Rgb {
    pub fn mix(self, o: Rgb, t: f32) -> Rgb {
        Rgb(self.0 + (o.0 - self.0) * t, self.1 + (o.1 - self.1) * t, self.2 + (o.2 - self.2) * t)
    }
    pub fn shade(self, k: f32) -> Rgb {
        Rgb((self.0 * k).clamp(0.0, 1.0), (self.1 * k).clamp(0.0, 1.0), (self.2 * k).clamp(0.0, 1.0))
    }
}

/// What a part is for when sorting: the floor first, then what lies on it, then walls, then everything
/// that stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Layer {
    Floor,
    Decal,
    Wall,
    Thing,
}

/// One solid of the scene: its faces and how to paint them.
#[derive(Clone, Debug)]
pub struct Part {
    pub faces: Vec<Face>,
    pub color: Rgb,
    pub alpha: f32,
    /// Lit from within (a screen, a window, a shadow): no shading.
    pub glow: bool,
    /// Which seat it belongs to, so a click on it picks the seat.
    pub owner: Option<usize>,
    pub layer: Layer,
    /// The order of the flat things on the floor, which have no depth of their own.
    pub rank: i16,
    center: V3,
    reach: f32,
}

impl Part {
    fn new(faces: Vec<Face>, color: Rgb, owner: Option<usize>, layer: Layer) -> Part {
        let (mut lo, mut hi) = (v3(f32::MAX, f32::MAX, f32::MAX), v3(f32::MIN, f32::MIN, f32::MIN));
        for p in faces.iter().flat_map(|f| f.pts.iter()) {
            lo = v3(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
            hi = v3(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
        }
        let (center, reach) = if faces.is_empty() { (v3(0.0, 0.0, 0.0), 0.0) } else { (lo.add(hi).scale(0.5), hi.sub(lo).len() / 2.0) };
        Part { faces, color, alpha: 1.0, glow: false, owner, layer, rank: 0, center, reach }
    }
}

#[derive(Clone, Debug)]
pub struct Poly {
    pub pts: Vec<(f32, f32)>,
    pub color: Rgb,
    pub alpha: f32,
    pub owner: Option<usize>,
}

const KEY: V3 = v3(-0.42, 0.84, 0.34);
const FILL: V3 = v3(0.6, 0.25, -0.7);

/// How much light a face gets: some from everywhere, more from above, most from the key light, a
/// little from the opposite side.
fn light(n: V3) -> f32 {
    let key = n.dot(KEY.unit()).max(0.0);
    let fill = n.dot(FILL.unit()).max(0.0);
    (0.52 + 0.12 * n.y + 0.56 * key + 0.14 * fill).clamp(0.3, 1.2)
}

/// The nearest the camera sees: what is closer is cut off, not dropped.
const NEAR: f32 = 0.25;

/// The polygons of `parts` as seen from `cam`, in the order to paint them: far to near. Faces that
/// look away or are off the screen are left out; faces that cross the camera are cut at its near
/// plane, so the floor under your feet is still there.
pub fn draw(parts: &[Part], cam: &Camera, viewport: (f32, f32)) -> Vec<Poly> {
    let eye = cam.eye();
    let (right, up, forward) = cam.basis();
    let scale = viewport.1 / 2.0 / (cam.fov / 2.0).tan();
    // A solid is as far as its middle and half its reach: what stands on something big comes after it.
    let mut order: Vec<(&Part, f32)> =
        parts.iter().map(|p| (p, p.center.sub(eye).dot(forward) + 0.5 * p.reach)).collect();
    order.sort_by(|a, b| {
        let flat = |p: &Part| matches!(p.layer, Layer::Floor | Layer::Decal);
        a.0.layer
            .cmp(&b.0.layer)
            .then_with(|| if flat(a.0) { a.0.rank.cmp(&b.0.rank) } else { std::cmp::Ordering::Equal })
            .then(b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal))
    });

    let mut polys = Vec::new();
    let mut view: Vec<V3> = Vec::with_capacity(16);
    let mut clipped: Vec<V3> = Vec::with_capacity(16);
    for (part, _) in order {
        for face in &part.faces {
            if face.n.dot(eye.sub(face.pts[0])) <= 0.0 {
                continue;
            }
            // Into the camera's own axes: x to the right, y up, z away from it.
            view.clear();
            view.extend(face.pts.iter().map(|p| {
                let rel = p.sub(eye);
                v3(rel.dot(right), rel.dot(up), rel.dot(forward))
            }));
            clipped.clear();
            for i in 0..view.len() {
                let (a, b) = (view[i], view[(i + 1) % view.len()]);
                let (a_in, b_in) = (a.z >= NEAR, b.z >= NEAR);
                if a_in {
                    clipped.push(a);
                }
                if a_in != b_in {
                    clipped.push(a.lerp(b, (NEAR - a.z) / (b.z - a.z)));
                }
            }
            if clipped.len() < 3 {
                continue;
            }
            let pts: Vec<(f32, f32)> = clipped
                .iter()
                .map(|v| (viewport.0 / 2.0 + v.x / v.z * scale, viewport.1 / 2.0 - v.y / v.z * scale))
                .collect();
            // Off the screen, or too small to see.
            let (lx, hx) = pts.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p.0), h.max(p.0)));
            let (ly, hy) = pts.iter().fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p.1), h.max(p.1)));
            if hx < 0.0 || lx > viewport.0 || hy < 0.0 || ly > viewport.1 || (hx - lx) * (hy - ly) < 0.4 {
                continue;
            }
            let color = if part.glow { part.color } else { part.color.shade(light(face.n)) };
            polys.push(Poly { pts, color, alpha: part.alpha, owner: part.owner });
        }
    }
    polys
}

/// Whether a point is inside a (convex) polygon.
pub fn contains(poly: &[(f32, f32)], point: (f32, f32)) -> bool {
    let mut sign = 0.0f32;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        let cross = (b.0 - a.0) * (point.1 - a.1) - (b.1 - a.1) * (point.0 - a.0);
        if cross.abs() < 1e-6 {
            continue;
        }
        if sign == 0.0 {
            sign = cross.signum();
        } else if cross.signum() != sign {
            return false;
        }
    }
    true
}

/// The seat under a point of the screen: the one that owns the polygon painted last there. A plant
/// in front of a desk hides it from a click, as it does from the eye. Shadows and light on the floor
/// let the click through.
pub fn pick<'a>(chunks: impl DoubleEndedIterator<Item = &'a [Poly]>, point: (f32, f32)) -> Option<usize> {
    chunks
        .rev()
        .flat_map(|polys| polys.iter().rev())
        .filter(|p| p.alpha >= 0.9)
        .find(|p| contains(&p.pts, point))
        .and_then(|p| p.owner)
}

// ---- Looks -------------------------------------------------------------------------------------

pub const SHIRTS: [Rgb; 10] = [
    hex(0xC96442),
    hex(0xF2F2F2),
    hex(0x4C8DF6),
    hex(0x3FB87F),
    hex(0x8E6BF2),
    hex(0xF2B84B),
    hex(0xF2677C),
    hex(0x52E5F1),
    hex(0x4A4A52),
    hex(0x22345C),
];
pub const HAIRS: [Rgb; 6] = [hex(0x1C1A1A), hex(0x5A3A22), hex(0xD8B15A), hex(0xB4492A), hex(0xA0A0A8), hex(0x2AA79B)];
pub const SKINS: [Rgb; 5] = [hex(0xF2CDA8), hex(0xE0AC7E), hex(0xC68642), hex(0x8D5524), hex(0x5C3A21)];
pub const HATS: [Hat; 6] = [Hat::None, Hat::Cap, Hat::Beanie, Hat::Headphones, Hat::Antenna, Hat::Crown];
pub const HAIR_STYLES: [&str; 5] = ["Short", "Long", "Buzz", "Curly", "Bun"];

fn hash(text: &str) -> u32 {
    text.bytes().fold(2166136261u32, |h, b| (h ^ b as u32).wrapping_mul(16777619))
}

/// The look of whoever sits at a seat when nobody chose one: the agent's color for an agent, a mix
/// from the terminal's id for anyone else, the same every time.
pub fn default_look(agent: Option<Agent>, pane: &str) -> Look {
    let h = hash(pane);
    let shirt = match agent {
        Some(Agent::Claude) => 0,
        Some(Agent::Codex) => 1,
        Some(Agent::Gemini) => 2,
        Some(Agent::Aider) => 3,
        Some(Agent::OpenCode) => 4,
        Some(Agent::Goose) => 5,
        Some(Agent::Qwen) => 6,
        Some(Agent::Cursor) => 8,
        Some(Agent::Copilot) => 9,
        None => 4 + (h % 6) as u8,
    };
    Look {
        shirt,
        hair: ((h >> 8) % HAIRS.len() as u32) as u8,
        skin: ((h >> 16) % SKINS.len() as u32) as u8,
        hat: if agent.is_some() { Hat::Antenna } else { Hat::None },
        style: ((h >> 20) % HAIR_STYLES.len() as u32) as u8,
        glasses: (h >> 26) % 4 == 0,
    }
}

// ---- The plan ----------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mood {
    /// Typing: the program wrote something just now.
    Working,
    /// Someone is there and nothing is moving.
    Idle,
    /// The program rang the bell: it wants you.
    Alert,
    /// A shell at its prompt: the chair is empty.
    Empty,
}

pub struct SeatInput {
    pub pane: String,
    pub label: String,
    pub agent: Option<Agent>,
    pub program: Option<String>,
    pub mood: Mood,
}

pub struct ZoneInput {
    pub name: String,
    pub seats: Vec<SeatInput>,
}

pub struct Seat {
    pub pane: String,
    pub label: String,
    pub agent: Option<Agent>,
    pub program: Option<String>,
    pub mood: Mood,
    /// Which area of the floor it is in (the tests check the desks stay inside it).
    #[allow(dead_code)]
    pub zone: usize,
    /// Where the seat's desk stands (on the floor, in the middle of its front edge).
    pub at: V3,
}

pub struct ZoneRect {
    pub name: String,
    pub min: (f32, f32),
    pub max: (f32, f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AreaKind {
    /// Sofas and a coffee table.
    Lounge,
    /// A ping-pong table and arcade machines.
    Games,
    /// A glass room with a table and a whiteboard.
    Meeting,
}

pub struct Area {
    pub kind: AreaKind,
    pub min: (f32, f32),
    pub max: (f32, f32),
}

pub struct Plan {
    pub seats: Vec<Seat>,
    pub zones: Vec<ZoneRect>,
    /// What the desks take: what the camera frames.
    pub content_min: (f32, f32),
    pub content_max: (f32, f32),
    /// The footprint of the whole room, the desks and what is around them.
    pub min: (f32, f32),
    pub max: (f32, f32),
    pub areas: Vec<Area>,
}

const SPACING_X: f32 = 2.7;
const SPACING_Z: f32 = 3.0;
pub(crate) const ZONE_GAP: f32 = 1.6;
const ROW_LIMIT: f32 = 15.0;
const MARGIN: f32 = 1.6;
/// How deep the floor reserved for an area is.
const AREA_DEPTH: f32 = 8.0;

/// Lays the workspaces out as areas of the floor, each with its desks in rows, and the areas side by
/// side until a row is full. The room is just big enough for them until [`furnish`] makes it bigger.
pub fn plan(zones: &[ZoneInput]) -> Plan {
    let mut seats = Vec::new();
    let mut rects = Vec::new();
    let (mut cx, mut cz, mut row_depth) = (0.0f32, 0.0f32, 0.0f32);
    let mut widest = 0.0f32;
    for (zi, zone) in zones.iter().enumerate() {
        let n = zone.seats.len().max(1);
        let cols = n.min(3);
        let rows = n.div_ceil(cols);
        let (w, d) = (cols as f32 * SPACING_X + 0.4, rows as f32 * SPACING_Z + 0.8);
        if cx > 0.0 && cx + w > ROW_LIMIT {
            cx = 0.0;
            cz += row_depth + ZONE_GAP;
            row_depth = 0.0;
        }
        rects.push(ZoneRect { name: zone.name.clone(), min: (cx, cz), max: (cx + w, cz + d) });
        for (i, s) in zone.seats.iter().enumerate() {
            let (col, row) = (i % cols, i / cols);
            seats.push(Seat {
                pane: s.pane.clone(),
                label: s.label.clone(),
                agent: s.agent,
                program: s.program.clone(),
                mood: s.mood,
                zone: zi,
                at: v3(cx + 0.2 + SPACING_X * (col as f32 + 0.5), 0.0, cz + 1.3 + SPACING_Z * row as f32),
            });
        }
        cx += w + ZONE_GAP;
        widest = widest.max(cx - ZONE_GAP);
        row_depth = row_depth.max(d);
    }
    let depth = if rects.is_empty() { 4.0 } else { cz + row_depth };
    let width = if rects.is_empty() { 6.0 } else { widest };
    let (min, max) = ((-MARGIN, -MARGIN), (width + MARGIN, depth + MARGIN));
    Plan { seats, zones: rects, content_min: min, content_max: max, min, max, areas: Vec::new() }
}

/// Makes the room bigger than its desks: `extra` meters of floor on every side, and on the sides that
/// have an area the floor that area needs. The areas are laid out next to the desks.
pub fn furnish(plan: &mut Plan, style: &OfficeStyle, extra: f32) {
    let (cmin, cmax) = (plan.content_min, plan.content_max);
    let (mid_x, mid_z) = ((cmin.0 + cmax.0) / 2.0, (cmin.1 + cmax.1) / 2.0);
    let (mut min, mut max) = ((cmin.0 - extra, cmin.1 - extra), (cmax.0 + extra, cmax.1 + extra));
    plan.areas.clear();
    if style.lounge {
        min.0 -= AREA_DEPTH;
        let half = ((cmax.1 - cmin.1) / 2.0).clamp(3.5, 6.0);
        plan.areas.push(Area { kind: AreaKind::Lounge, min: (cmin.0 - AREA_DEPTH, mid_z - half), max: (cmin.0 - 0.4, mid_z + half) });
    }
    if style.games {
        max.0 += AREA_DEPTH;
        let half = ((cmax.1 - cmin.1) / 2.0).clamp(3.5, 6.0);
        plan.areas.push(Area { kind: AreaKind::Games, min: (cmax.0 + 0.4, mid_z - half), max: (cmax.0 + AREA_DEPTH, mid_z + half) });
    }
    if style.meeting {
        min.1 -= AREA_DEPTH;
        let half = ((cmax.0 - cmin.0) / 2.0).clamp(4.0, 5.0);
        plan.areas.push(Area { kind: AreaKind::Meeting, min: (mid_x - half, cmin.1 - AREA_DEPTH), max: (mid_x + half, cmin.1 - 0.4) });
    }
    plan.min = min;
    plan.max = max;
}

/// How far the floor has to go around the desks for the room to fill a window of `viewport` pixels
/// from every angle the camera can take, so that nothing outside the office is ever on screen.
pub fn cover_margin(plan: &Plan, style: &OfficeStyle, viewport: (f32, f32)) -> f32 {
    if viewport.0 < 50.0 || viewport.1 < 50.0 {
        return 0.0;
    }
    let mut probe = Plan { seats: Vec::new(), zones: Vec::new(), content_min: plan.content_min, content_max: plan.content_max, min: plan.min, max: plan.max, areas: Vec::new() };
    let mut base = Camera::fit(plan.content_min, plan.content_max);
    base.fit_to(plan.content_min, plan.content_max, viewport);
    let mut worst = 0.0f32;
    // The ordinary views: the middle of the desks, from every side, from where the camera starts.
    // Anything stranger (panned to a corner, low and wide) shows more floor, not the outside.
    let (cmin, cmax) = (plan.content_min, plan.content_max);
    let targets = [v3((cmin.0 + cmax.0) / 2.0, 0.6, (cmin.1 + cmax.1) / 2.0)];
    for k in 0..8 {
        for pitch in [DEFAULT_PITCH.max(base.min_pitch), 1.3] {
            for target in targets {
                let mut cam = base;
                cam.yaw = k as f32 * PI / 4.0 + 0.1;
                cam.pitch = pitch;
                cam.target = target;
                cam.distance = base.distance;
                // The smallest extra floor that covers this view.
                let (mut lo, mut hi) = (0.0f32, MAX_MARGIN);
                for _ in 0..14 {
                    let mid = (lo + hi) / 2.0;
                    furnish(&mut probe, style, mid);
                    if room_fills_view(&probe, &cam, viewport) { hi = mid } else { lo = mid }
                }
                worst = worst.max(hi);
            }
        }
    }
    worst
}

/// Whether every ray through the window ends on the floor of the room, on one of its far walls, or
/// above one of them (where the room's own backdrop is).
fn room_fills_view(plan: &Plan, cam: &Camera, viewport: (f32, f32)) -> bool {
    let eye = cam.eye();
    let (right, up, forward) = cam.basis();
    let scale = viewport.1 / 2.0 / (cam.fov / 2.0).tan();
    let (min, max) = (plan.min, plan.max);
    let (mx, mz) = ((min.0 + max.0) / 2.0, (min.1 + max.1) / 2.0);
    for iu in 0..=10 {
        for iv in 0..=8 {
            let (u, v) = (viewport.0 * iu as f32 / 10.0, viewport.1 * iv as f32 / 8.0);
            let dir = forward.add(right.scale((u - viewport.0 / 2.0) / scale)).add(up.scale(-(v - viewport.1 / 2.0) / scale));
            if dir.y >= 0.0 {
                continue; // above the horizon
            }
            let t_floor = -eye.y / dir.y;
            let hit = eye.add(dir.scale(t_floor));
            if hit.x >= min.0 && hit.x <= max.0 && hit.z >= min.1 && hit.z <= max.1 {
                continue;
            }
            // Off the floor: only a wall in front of it can stand where the eye looks.
            let crosses = |plane: f32, from: f32, d: f32| d.abs() > 1e-6 && (plane - from) / d > 0.0 && (plane - from) / d < t_floor;
            let through = (eye.z > mz && crosses(min.1, eye.z, dir.z))
                || (eye.z < mz && crosses(max.1, eye.z, dir.z))
                || (eye.x > mx && crosses(min.0, eye.x, dir.x))
                || (eye.x < mx && crosses(max.0, eye.x, dir.x));
            if !through {
                return false;
            }
        }
    }
    true
}

pub struct Palette {
    pub floor: Rgb,
    pub wall: Rgb,
    pub desk: Rgb,
    pub chair: Rgb,
    pub sky: Rgb,
    pub screen: Rgb,
    pub rugs: [Rgb; 6],
}

pub fn palette(theme: OfficeTheme) -> Palette {
    let rugs = |a: u32, b: u32, c: u32, d: u32, e: u32, f: u32| [hex(a), hex(b), hex(c), hex(d), hex(e), hex(f)];
    match theme {
        OfficeTheme::Loft => Palette {
            floor: hex(0xB98F63),
            wall: hex(0xE8E1D4),
            desk: hex(0xD9C29B),
            chair: hex(0x3B4350),
            sky: hex(0xB4DAF5),
            screen: hex(0x52E5F1),
            rugs: rugs(0x7FA3B8, 0xA8B89A, 0xB9A3C9, 0xD3A58F, 0x8FB4CF, 0xD6BD7E),
        },
        OfficeTheme::Night => Palette {
            floor: hex(0x2A3144),
            wall: hex(0x2C3552),
            desk: hex(0x4A5578),
            chair: hex(0x141824),
            sky: hex(0x1B2A5E),
            screen: hex(0x7DF0FF),
            rugs: rugs(0x4A3F7A, 0x2F5F73, 0x6B3F6E, 0x3F5A8A, 0x2F6B5E, 0x7A4F5A),
        },
        OfficeTheme::Studio => Palette {
            floor: hex(0xD6D6D9),
            wall: hex(0xF7F7F5),
            desk: hex(0xFAFAF8),
            chair: hex(0x2E2E33),
            sky: hex(0xD6E8F7),
            screen: hex(0x4C8DF6),
            rugs: rugs(0x9FB7D6, 0xD6A9A9, 0xA9D6B4, 0xE0C89A, 0xB9A9E0, 0x8FD0CC),
        },
        OfficeTheme::Garden => Palette {
            floor: hex(0x7FA07A),
            wall: hex(0xF2EBD8),
            desk: hex(0xCDAE72),
            chair: hex(0x35483A),
            sky: hex(0xC8EBD7),
            screen: hex(0x3FB87F),
            rugs: rugs(0xE0C27A, 0xC98F7A, 0xA5C6D6, 0xD6B0C9, 0xE0D68F, 0x9FD0B4),
        },
    }
}

/// The color behind the room: what is seen above the walls, where nothing was built. It is the
/// color of a wall in shade, so that nothing looks like the outside.
pub fn backdrop(theme: OfficeTheme) -> Rgb {
    palette(theme).wall.shade(0.55)
}

/// Where a seat's name is written: above the desk, in the room.
pub fn label_anchor(seat: &Seat) -> V3 {
    v3(seat.at.x, 2.3, seat.at.z - 0.45)
}

/// Where an area's name is written: on its rug, near a corner.
pub fn zone_anchor(zone: &ZoneRect) -> V3 {
    v3(zone.min.0 + 0.9, 0.05, zone.max.1 - 0.35)
}

#[cfg(test)]
mod tests;

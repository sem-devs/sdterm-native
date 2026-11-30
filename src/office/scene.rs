//! What is in the room: the floor, the walls and what hangs on them, the areas to rest, play and meet
//! in, the desks with their screens and chairs, and the people. Built out of the solids of `geom`, in
//! chunks (the room, each plant, each station) so that what does not move need not be built or
//! painted again.

use super::geom::{self, Face, M3, V3, v3};
use super::{Area, AreaKind, Camera, Layer, Part, Plan, Rgb, Seat, ZONE_GAP, hash, hex, palette, Palette};
use crate::activity::Agent;
use crate::model::{Hat, Look, OfficeStyle, OfficeTheme};
use std::f32::consts::{FRAC_PI_2, PI};

/// How tall the walls are.
const WALL_H: f32 = 4.0;

/// How finely round things are cut: coarse when the room is seen from far, where it cannot be seen.
#[derive(Clone, Copy)]
pub struct Detail {
    pub sides: usize,
    pub rings: usize,
}

pub fn detail_for(distance: f32) -> Detail {
    if distance < 10.0 {
        Detail { sides: 10, rings: 5 }
    } else if distance < 18.0 {
        Detail { sides: 8, rings: 4 }
    } else {
        Detail { sides: 6, rings: 3 }
    }
}

struct Ctx {
    parts: Vec<Part>,
    det: Detail,
}

impl Ctx {
    fn add(&mut self, faces: Vec<Face>, color: Rgb, owner: Option<usize>, layer: Layer) -> &mut Part {
        self.parts.push(Part::new(faces, color, owner, layer));
        self.parts.last_mut().unwrap()
    }

    /// A box in the room by its middle and its full size, belonging to nobody.
    fn wb(&mut self, c: (f32, f32, f32), size: (f32, f32, f32), color: Rgb) -> &mut Part {
        let faces = geom::box_faces(v3(c.0, c.1, c.2), v3(size.0 / 2.0, size.1 / 2.0, size.2 / 2.0), &M3::I);
        self.add(faces, color, None, Layer::Thing)
    }

    fn wcyl(&mut self, c: (f32, f32, f32), bottom: f32, top: f32, h: f32, color: Rgb) -> &mut Part {
        let sides = self.det.sides.max(8);
        let faces = geom::cylinder(v3(c.0, c.1, c.2), &M3::I, bottom, top, h, sides);
        self.add(faces, color, None, Layer::Thing)
    }

    fn wball(&mut self, c: (f32, f32, f32), radii: (f32, f32, f32), color: Rgb) -> &mut Part {
        let d = self.det;
        let faces = geom::ellipsoid(v3(c.0, c.1, c.2), v3(radii.0, radii.1, radii.2), &M3::I, d.sides, d.rings.max(3));
        self.add(faces, color, None, Layer::Thing)
    }

    /// A single flat face of the room, standing or lying, facing `n`.
    fn wpanel(&mut self, c: (f32, f32, f32), hu: V3, hv: V3, n: V3, color: Rgb) -> &mut Part {
        let part = self.add(geom::panel(v3(c.0, c.1, c.2), hu, hv, n), color, None, Layer::Thing);
        part.glow = true;
        part
    }
}

/// The things of one station, placed relative to where its desk stands.
struct St<'a> {
    cx: &'a mut Ctx,
    base: V3,
    owner: usize,
}

fn oval(cx: f32, cy: f32, rx: f32, ry: f32, sides: usize) -> Vec<(f32, f32)> {
    (0..sides).map(|k| {
        let a = 2.0 * PI * k as f32 / sides as f32;
        (cx + rx * a.cos(), cy + ry * a.sin())
    }).collect()
}

impl St<'_> {
    /// A place of the station in the room. The station is built facing -z and turned half a round, so
    /// the people look toward the camera that opens the office, and the backs of the screens (which
    /// carry the color of their agent) do too.
    fn at(&self, x: f32, y: f32, z: f32) -> V3 {
        self.base.add(v3(-x, y, -z))
    }
    fn turn(&self, r: &M3) -> M3 {
        M3::rot_y(PI).mul(r)
    }
    fn put(&mut self, faces: Vec<Face>, color: Rgb) -> &mut Part {
        let owner = self.owner;
        self.cx.add(faces, color, Some(owner), Layer::Thing)
    }
    /// A box by its middle and its full size.
    fn bx(&mut self, c: (f32, f32, f32), size: (f32, f32, f32), color: Rgb) -> &mut Part {
        self.bxr(c, size, &M3::I, color)
    }
    fn bxr(&mut self, c: (f32, f32, f32), size: (f32, f32, f32), r: &M3, color: Rgb) -> &mut Part {
        let r = self.turn(r);
        let faces = geom::box_faces(self.at(c.0, c.1, c.2), v3(size.0 / 2.0, size.1 / 2.0, size.2 / 2.0), &r);
        self.put(faces, color)
    }
    /// A flat picture on a surface that faces +z of the station (toward the person): a screen's
    /// contents, a drawer front.
    fn panel(&mut self, c: (f32, f32, f32), size: (f32, f32), color: Rgb) -> &mut Part {
        let faces = geom::panel(self.at(c.0, c.1, c.2), v3(size.0 / 2.0, 0.0, 0.0), v3(0.0, size.1 / 2.0, 0.0), v3(0.0, 0.0, -1.0));
        let part = self.put(faces, color);
        part.glow = true;
        part
    }
    /// A flat shape on the front of the face (what the person looks toward): eyes, mouth, cheeks.
    fn mark(&mut self, pts: &[(f32, f32)], z: f32, color: Rgb) -> &mut Part {
        let world: Vec<V3> = pts.iter().map(|&(x, y)| self.at(x, y, z)).collect();
        let n = v3(0.0, 0.0, 1.0);
        self.put(vec![Face { pts: world, n }], color)
    }
    fn ell(&mut self, c: (f32, f32, f32), radii: (f32, f32, f32), r: &M3, color: Rgb) -> &mut Part {
        let d = self.cx.det;
        let r = self.turn(r);
        let faces = geom::ellipsoid(self.at(c.0, c.1, c.2), v3(radii.0, radii.1, radii.2), &r, d.sides, d.rings);
        self.put(faces, color)
    }
    fn ball(&mut self, c: (f32, f32, f32), radius: f32, color: Rgb) -> &mut Part {
        self.ell(c, (radius, radius, radius), &M3::I, color)
    }
    /// A rod with round ends, for a body (smoother) or a limb (cheaper).
    fn rod(&mut self, a: V3, b: V3, radius: f32, color: Rgb) -> &mut Part {
        let d = self.cx.det;
        let faces = geom::capsule(self.at(a.x, a.y, a.z), self.at(b.x, b.y, b.z), radius, d.sides.min(10), 2);
        self.put(faces, color)
    }
    fn limb(&mut self, a: V3, b: V3, radius: f32, color: Rgb) -> &mut Part {
        let d = self.cx.det;
        let faces = geom::capsule(self.at(a.x, a.y, a.z), self.at(b.x, b.y, b.z), radius, d.sides.min(8), 1);
        self.put(faces, color)
    }
    fn cyl(&mut self, c: (f32, f32, f32), r: &M3, bottom: f32, top: f32, h: f32, color: Rgb) -> &mut Part {
        let sides = self.cx.det.sides.max(8).min(10);
        let r = self.turn(r);
        let faces = geom::cylinder(self.at(c.0, c.1, c.2), &r, bottom, top, h, sides);
        self.put(faces, color)
    }
    fn dome(&mut self, c: (f32, f32, f32), radii: (f32, f32, f32), tilt: f32, reach: f32, color: Rgb) -> &mut Part {
        let d = self.cx.det;
        let r = self.turn(&M3::rot_x(tilt));
        let faces = geom::dome(self.at(c.0, c.1, c.2), v3(radii.0, radii.1, radii.2), &r, reach, d.sides, d.rings.max(3).min(4));
        self.put(faces, color)
    }
}

const DARK: Rgb = hex(0x1D2028);
const WHITE: Rgb = hex(0xF4F4F2);

// ---- A desk with what is on it, a chair and, when someone is there, a person -----------------

fn station(cx: &mut Ctx, seat: &Seat, index: usize, look: Look, pal: &Palette, t: f32) {
    let mut s = St { cx, base: seat.at, owner: index };
    let phase = (hash(&seat.pane) % 628) as f32 / 100.0;
    let working = seat.mood == super::Mood::Working;
    let occupied = seat.mood != super::Mood::Empty;
    let wood = pal.desk;
    let h = hash(&seat.pane);

    // Shadows on the floor.
    shadow(s.cx, seat.at, (0.0, 0.45), (1.0, 0.55), 0.20);
    shadow(s.cx, seat.at, (0.0, -0.42), (0.42, 0.42), 0.22);

    // The desk: a top, a panel at the back, a leg at the left, a drawer unit at the right.
    s.bx((0.0, 0.70, -0.45), (1.72, 0.05, 0.82), wood);
    s.bx((0.0, 0.40, -0.80), (1.5, 0.5, 0.025), wood.shade(0.78));
    s.bx((-0.80, 0.34, -0.45), (0.045, 0.68, 0.76), wood.shade(0.84));
    s.bx((0.62, 0.34, -0.45), (0.42, 0.68, 0.74), wood.shade(0.9));
    for i in 0..3 {
        let y = 0.13 + 0.22 * i as f32;
        s.panel((0.62, y + 0.12, -0.0795), (0.38, 0.19), wood.shade(1.1)).glow = false;
    }

    screen(&mut s, seat, pal, t, phase);

    // Keyboard and mouse.
    s.bx((-0.05, 0.738, -0.29), (0.44, 0.024, 0.15), hex(0xC9CDD4));
    s.bx((0.30, 0.736, -0.27), (0.07, 0.025, 0.1), hex(0xC9CDD4));

    // Something of its own on the desk, from the terminal's id.
    match h % 3 {
        0 => {
            s.cyl((-0.72, 0.7335, -0.66), &M3::I, 0.07, 0.07, 0.012, hex(0x3A3F4B));
            s.rod(v3(-0.72, 0.74, -0.66), v3(-0.66, 1.08, -0.62), 0.012, hex(0x3A3F4B));
            s.cyl((-0.62, 1.07, -0.60), &M3::rot_x(0.5), 0.12, 0.04, 0.1, hex(0xF2C14B));
        }
        1 => {
            s.cyl((-0.72, 0.775, -0.62), &M3::I, 0.055, 0.075, 0.08, hex(0xD9D9D2));
            s.ball((-0.72, 0.86, -0.62), 0.085, hex(0x3F8F4F));
        }
        _ => {
            for (k, c) in [hex(0xC9573D), hex(0x4C8DF6), hex(0xF2B84B)].into_iter().enumerate() {
                s.bxr((-0.70, 0.73 + 0.026 * k as f32 + 0.013, -0.62), (0.26 - 0.02 * k as f32, 0.026, 0.19), &M3::rot_y(0.2 * k as f32 - 0.2), c);
            }
        }
    }
    // A mug where the quiet is.
    if seat.mood == super::Mood::Idle {
        s.cyl((0.42, 0.768, -0.64), &M3::I, 0.04, 0.04, 0.09, WHITE);
    }

    chair(&mut s, occupied, h, pal);
    if occupied {
        person(&mut s, seat, look, pal, t, phase, working);
    }
}

fn shadow(cx: &mut Ctx, at: V3, offset: (f32, f32), radii: (f32, f32), alpha: f32) {
    let outline = geom::rounded_rect(
        (at.x + offset.0 - radii.0, at.z + offset.1 - radii.1),
        (at.x + offset.0 + radii.0, at.z + offset.1 + radii.1),
        radii.0.min(radii.1),
        3,
    );
    let part = cx.add(geom::slab(&outline, 0.012, 0.0), Rgb(0.0, 0.0, 0.0), None, Layer::Decal);
    part.alpha = alpha;
    part.rank = 6;
    part.glow = true;
}

/// The screen: a frame and what it shows. Code scrolls by while a program works, stands still
/// while it waits, and a free desk shows a prompt.
fn screen(s: &mut St, seat: &Seat, pal: &Palette, t: f32, phase: f32) {
    let working = seat.mood == super::Mood::Working;
    let occupied = seat.mood != super::Mood::Empty;
    s.cyl((0.0, 0.7255, -0.58), &M3::I, 0.11, 0.11, 0.012, DARK.shade(1.4));
    s.bx((0.0, 0.84, -0.62), (0.05, 0.22, 0.03), DARK.shade(1.5));
    s.bx((0.0, 1.17, -0.62), (0.80, 0.48, 0.04), DARK);
    // The back of the screen, which is what the room sees: the agent's color, or a dim plate.
    let plate = if occupied { agent_color(seat.agent).unwrap_or(pal.screen) } else { DARK.shade(2.2) };
    s.cyl((0.0, 1.17, -0.645), &M3::rot_x(FRAC_PI_2), 0.075, 0.075, 0.012, plate).glow = occupied;
    // The picture on the front, which is only there for whoever looks from the chair.
    let face = if working { pal.screen.shade(0.28) } else { DARK.shade(0.9) };
    let z = -0.5995;
    s.panel((0.0, 1.17, z), (0.76, 0.44), face);
    s.panel((0.34, 0.95, z), (0.014, 0.014), if occupied { hex(0x3FD17F) } else { hex(0xD1453F) });
    if !occupied {
        s.panel((-0.25, 1.28, z + 0.0002), (0.05, 0.012), hex(0x3FB87F));
        return;
    }
    s.panel((0.0, 1.375, z + 0.0002), (0.76, 0.03), DARK.shade(1.7));
    let colors = [hex(0xC792EA), hex(0x82AAFF), hex(0xC3E88D), hex(0xFFCB6B), hex(0x89DDFF)];
    for row in 0..6 {
        let y = 1.32 - 0.058 * row as f32;
        let mut x = -0.34 + 0.05 * ((row * 5 + 1) % 3) as f32;
        for seg in 0..2 {
            let wave = if working { (t * 2.2 + phase + row as f32 * 0.9 + seg as f32 * 1.7).sin() * 0.5 + 0.5 } else { 0.5 };
            let w = 0.1 + 0.16 * (((row * 3 + seg * 7) % 5) as f32 / 4.0) * (0.55 + 0.45 * wave);
            let color = colors[(row + seg * 2) % colors.len()];
            let color = if working { color } else { color.mix(DARK, 0.55) };
            s.panel((x + w / 2.0, y, z + 0.0004), (w, 0.02), color);
            x += w + 0.04;
        }
    }
    if working && (t * 2.0).fract() < 0.6 {
        s.panel((0.2, 1.32 - 0.058 * 5.0, z + 0.0006), (0.02, 0.03), WHITE);
    }
}

fn chair(s: &mut St, occupied: bool, h: u32, pal: &Palette) {
    // Turned a little, and pushed back and swung round when nobody is there.
    let yaw = if occupied { ((h % 7) as f32 - 3.0) * 0.05 } else { 0.7 };
    let (back, pivot_z) = if occupied { (0.0, 0.42) } else { (0.30, 0.42) };
    let turn = M3::rot_y(yaw);
    let p = |x: f32, y: f32, z: f32| {
        let v = turn.apply(v3(x, 0.0, z - pivot_z));
        v3(v.x, y, v.z + pivot_z + back)
    };
    let (c, dark) = (pal.chair, DARK);
    // The star base lies flat on the floor; the stem, the seat and the back stand on it.
    let outline: Vec<(f32, f32)> = (0..10)
        .map(|k| {
            let a = k as f32 * 0.6283 + 0.3;
            let r = if k % 2 == 0 { 0.3 } else { 0.05 };
            let w = s.at(p(r * a.cos(), 0.0, pivot_z + r * a.sin()).x, 0.0, p(r * a.cos(), 0.0, pivot_z + r * a.sin()).z);
            (w.x, w.z)
        })
        .collect();
    let base_y = s.base.y + 0.05;
    let star = geom::slab(&outline, base_y, 0.0);
    s.put(star, dark).glow = false;
    s.cyl((p(0.0, 0.0, pivot_z).x, 0.23, p(0.0, 0.0, pivot_z).z), &M3::I, 0.035, 0.035, 0.36, hex(0x8A8F99));
    let seat_c = p(0.0, 0.44, pivot_z);
    s.cyl((seat_c.x, seat_c.y, seat_c.z), &turn, 0.27, 0.285, 0.075, c);
    let tilt = M3::euler(yaw, 0.2 + if occupied { 0.0 } else { 0.1 }, 0.0);
    let back_c = p(0.0, 0.78, pivot_z + 0.24);
    s.bxr((back_c.x, back_c.y, back_c.z), (0.5, 0.52, 0.07), &tilt, c.shade(1.05));
    for sx in [-1.0, 1.0] {
        let rest = p(sx * 0.29, 0.62, pivot_z + 0.05);
        s.bxr((rest.x, rest.y, rest.z), (0.06, 0.03, 0.34), &turn, dark.shade(1.2));
    }
}

fn person(s: &mut St, seat: &Seat, look: Look, pal: &Palette, t: f32, phase: f32, working: bool) {
    let mood = seat.mood;
    let shirt = super::SHIRTS[(look.shirt as usize) % super::SHIRTS.len()];
    let hair = super::HAIRS[(look.hair as usize) % super::HAIRS.len()];
    let skin = super::SKINS[(look.skin as usize) % super::SKINS.len()];
    let pants = hex(0x2B3040);
    let accent = agent_color(seat.agent).unwrap_or(pal.screen);

    // How the body sits: back while waiting, forward while working, upright when called. Someone
    // waiting sits still: what does not move need not be drawn again.
    let lean = match mood {
        super::Mood::Idle => 0.09,
        super::Mood::Working => -0.03,
        _ => 0.0,
    };
    let bob = if working { (t * 9.0 + phase).sin() } else { 0.0 };
    let nod = if working { 0.012 * (t * 5.0 + phase).sin() } else { 0.0 };

    // Legs: a thigh and a shin each, ending in a shoe.
    for sx in [-1.0f32, 1.0] {
        let knee = v3(sx * 0.12, 0.60, -0.03);
        s.limb(v3(sx * 0.11, 0.57, 0.38), knee, 0.075, pants);
        s.limb(knee, v3(sx * 0.12, 0.09, -0.06), 0.062, pants);
        s.limb(v3(sx * 0.12, 0.05, -0.06), v3(sx * 0.12, 0.05, -0.14), 0.06, hex(0xE9E9E4));
    }
    // The body, with a badge of its own color for an agent.
    let tb = v3(0.0, 0.64, 0.40 + lean * 0.3);
    let tt = v3(0.0, 0.98, 0.34 + lean);
    s.rod(tb, tt, 0.185, shirt);
    if seat.agent.is_some() {
        let c = s.at(0.0, 0.93, 0.34 + lean - 0.186);
        let _ = c;
        s.mark(&oval(0.0, 0.93, 0.045, 0.045, 8), 0.34 + lean - 0.188, accent).glow = true;
    }

    // Arms to the keyboard, short sleeves; the hands take turns while it types.
    for (i, sx) in [-1.0f32, 1.0].into_iter().enumerate() {
        let swing = if i == 0 { bob } else { -bob };
        let shoulder = v3(sx * 0.215, 0.96, 0.34 + lean);
        let elbow = v3(sx * 0.27, 0.74, 0.27 + lean * 0.5);
        let hand = v3(sx * 0.11, 0.775 + 0.018 * swing.max(0.0), -0.12 + 0.02 * swing);
        s.limb(shoulder, elbow, 0.07, shirt);
        s.limb(elbow, hand, 0.055, skin);
    }

    // The head: a big round one, with a face drawn on its front.
    let hc = (0.0, 1.38 + nod, 0.30 + lean * 1.1);
    s.ell(hc, (0.24, 0.25, 0.24), &M3::I, skin);
    let fz = hc.2 - 0.226;
    let wide = if mood == super::Mood::Alert { 1.3 } else { 1.0 };
    for sx in [-1.0f32, 1.0] {
        let (ex, ey) = (sx * 0.088, hc.1 + 0.035);
        s.mark(&oval(sx * 0.13, hc.1 - 0.05, 0.04, 0.026, 6), fz + 0.012, skin.mix(Rgb(0.95, 0.45, 0.45), 0.45));
        s.mark(&oval(ex, ey, 0.032 * wide, 0.046 * wide, 8), fz - 0.001, DARK);
        s.mark(&oval(ex + 0.009, ey + 0.016, 0.011, 0.014, 6), fz - 0.002, WHITE).glow = true;
        let up = if mood == super::Mood::Alert { 0.03 } else { 0.0 };
        let (bx, by) = (ex, ey + 0.07 + up);
        s.mark(&[(bx - 0.034, by - 0.007 * sx), (bx + 0.034, by + 0.007 * sx), (bx + 0.034, by + 0.007 * sx + 0.012), (bx - 0.034, by - 0.007 * sx + 0.012)], fz - 0.001, hair.shade(0.8));
    }
    let my = hc.1 - 0.095;
    let mouth_color = hex(0x7A3030);
    match mood {
        super::Mood::Alert => {
            s.mark(&oval(0.0, my, 0.026, 0.034, 8), fz, mouth_color);
        }
        super::Mood::Working => {
            s.mark(&[(-0.03, my - 0.006), (0.03, my - 0.006), (0.03, my + 0.006), (-0.03, my + 0.006)], fz, mouth_color);
        }
        _ => {
            // A smile: a thin crescent, the corners higher than the middle.
            let pts: Vec<(f32, f32)> = (0..=6)
                .map(|k| {
                    let x = -0.05 + 0.1 * k as f32 / 6.0;
                    (x, my + 0.02 * (x / 0.05) * (x / 0.05) + 0.006)
                })
                .chain((0..=6).rev().map(|k| {
                    let x = -0.05 + 0.1 * k as f32 / 6.0;
                    (x, my + 0.02 * (x / 0.05) * (x / 0.05) - 0.006)
                }))
                .collect();
            s.mark(&pts, fz, mouth_color);
        }
    }
    if look.glasses {
        for sx in [-1.0f32, 1.0] {
            s.mark(&oval(sx * 0.088, hc.1 + 0.035, 0.066, 0.062, 10), fz - 0.003, DARK);
            let lens = s.mark(&oval(sx * 0.088, hc.1 + 0.035, 0.052, 0.048, 10), fz - 0.004, hex(0xBFE3F5));
            lens.glow = true;
            lens.alpha = 0.7;
        }
        s.mark(&[(-0.03, hc.1 + 0.04), (0.03, hc.1 + 0.04), (0.03, hc.1 + 0.052), (-0.03, hc.1 + 0.052)], fz - 0.003, DARK);
    }

    hair_of(s, look, hc, hair);
    hat_of(s, look.hat, hc, shirt, pal, t, phase);

    // Above the head: the thought of a program at work, or the call of one that wants you.
    let top = hc.1 + 0.52;
    match mood {
        super::Mood::Working => {
            for dot in 0..3 {
                let size = 0.035 + 0.025 * dot as f32;
                let rise = ((t * 1.3 + phase + dot as f32 * 0.3).sin() * 0.5 + 0.5) * 0.03;
                s.ball((0.18 + 0.12 * dot as f32, top - 0.12 + 0.1 * dot as f32 + rise, hc.2), size, WHITE).glow = true;
            }
        }
        super::Mood::Alert => {
            let hop = 0.05 * (t * 5.0 + phase).sin().abs();
            let amber = hex(0xF2B84B);
            s.limb(v3(0.0, top + 0.12 + hop, hc.2), v3(0.0, top + 0.3 + hop, hc.2), 0.04, amber).glow = true;
            s.ball((0.0, top + 0.04 + hop, hc.2), 0.045, amber).glow = true;
        }
        _ => {}
    }
}

/// The color an agent is known by, for its badge and its antenna.
pub fn agent_color(agent: Option<Agent>) -> Option<Rgb> {
    Some(match agent? {
        Agent::Claude => hex(0xE07A4F),
        Agent::Codex => hex(0xF4F4F2),
        Agent::Gemini => hex(0x6C8BFF),
        Agent::Aider => hex(0x3FD17F),
        Agent::OpenCode => hex(0xB48CFF),
        Agent::Cursor => hex(0x9AA4B2),
        Agent::Copilot => hex(0x4C8DF6),
        Agent::Goose => hex(0xF2B84B),
        Agent::Qwen => hex(0xF2677C),
    })
}


fn hair_of(s: &mut St, look: Look, hc: (f32, f32, f32), hair: Rgb) {
    let c = (hc.0, hc.1 + 0.01, hc.2 + 0.025);
    let cap = |s: &mut St, grow: f32, reach: f32| {
        s.dome(c, (0.24 + grow, 0.255 + grow, 0.24 + grow), 0.5, reach, hair);
    };
    match look.style % 5 {
        0 => cap(s, 0.016, 1.62),
        1 => {
            cap(s, 0.018, 1.62);
            s.ell((hc.0, hc.1 - 0.14, hc.2 + 0.17), (0.215, 0.27, 0.095), &M3::I, hair);
        }
        2 => cap(s, 0.006, 1.5),
        3 => {
            cap(s, 0.01, 1.45);
            for (x, y, z) in [(0.15, 0.2, 0.1), (-0.15, 0.2, 0.1), (0.0, 0.25, 0.0)] {
                s.ball((hc.0 + x, hc.1 + y, hc.2 + z), 0.095, hair);
            }
        }
        _ => {
            cap(s, 0.016, 1.62);
            s.ball((hc.0, hc.1 + 0.27, hc.2 + 0.13), 0.1, hair);
        }
    }
}

fn hat_of(s: &mut St, hat: Hat, hc: (f32, f32, f32), shirt: Rgb, pal: &Palette, t: f32, phase: f32) {
    let c = (hc.0, hc.1 + 0.025, hc.2 + 0.02);
    match hat {
        Hat::None => {}
        Hat::Cap => {
            s.dome(c, (0.265, 0.275, 0.265), 0.45, 1.55, shirt);
            s.ell((hc.0, hc.1 + 0.1, hc.2 - 0.25), (0.15, 0.014, 0.12), &M3::rot_x(-0.22), shirt.shade(0.82));
        }
        Hat::Beanie => {
            s.dome(c, (0.27, 0.285, 0.27), 0.2, 1.78, shirt);
            s.ball((hc.0, hc.1 + 0.31, hc.2 + 0.03), 0.065, WHITE);
        }
        Hat::Headphones => {
            let dark = DARK.shade(1.2);
            let pts = [(-0.27, 0.0), (-0.2, 0.19), (0.0, 0.275), (0.2, 0.19), (0.27, 0.0)];
            for w in pts.windows(2) {
                s.limb(v3(hc.0 + w[0].0, hc.1 + w[0].1, hc.2 + 0.02), v3(hc.0 + w[1].0, hc.1 + w[1].1, hc.2 + 0.02), 0.02, dark);
            }
            for sx in [-1.0f32, 1.0] {
                s.cyl((hc.0 + sx * 0.262, hc.1 - 0.01, hc.2 + 0.02), &M3::rot_z(FRAC_PI_2), 0.078, 0.078, 0.06, shirt);
            }
        }
        Hat::Antenna => {
            s.cyl((hc.0, hc.1 + 0.27, hc.2 + 0.04), &M3::I, 0.02, 0.012, 0.12, DARK.shade(1.4));
            let pulse = 0.04 + 0.008 * (t * 3.0 + phase).sin();
            s.ball((hc.0, hc.1 + 0.37, hc.2 + 0.04), pulse, pal.screen).glow = true;
        }
        Hat::Crown => {
            let gold = hex(0xF2C14B);
            s.cyl((hc.0, hc.1 + 0.265, hc.2), &M3::rot_x(0.12), 0.2, 0.2, 0.06, gold);
            for k in 0..3 {
                let a = (k as f32 * 2.0 + 0.5) * PI / 3.0 + 0.5;
                s.cyl((hc.0 + 0.15 * a.sin(), hc.1 + 0.34, hc.2 + 0.15 * a.cos()), &M3::I, 0.05, 0.0, 0.11, gold);
            }
        }
    }
}


// ---- The room ------------------------------------------------------------------------------------

fn far_from(p: V3, rect: ((f32, f32), (f32, f32)), limit: f32) -> bool {
    let dx = (rect.0.0 - p.x).max(0.0).max(p.x - rect.1.0);
    let dz = (rect.0.1 - p.z).max(0.0).max(p.z - rect.1.1);
    (dx * dx + dz * dz).sqrt() > limit
}

fn room(cx: &mut Ctx, plan: &Plan, style: &OfficeStyle, cam: &Camera) {
    let pal = palette(style.theme);
    let (min, max) = (plan.min, plan.max);
    let (w, d) = (max.0 - min.0, max.1 - min.1);

    // Floor beyond the room, as far as the eye can see, a little darker: a room is never a model
    // floating in nothing. The room's own floor and walls are laid over it.
    let far = geom::box_faces(v3((min.0 + max.0) / 2.0, -0.6, (min.1 + max.1) / 2.0), v3(900.0, 0.55, 900.0), &M3::I);
    cx.add(far, pal.floor.shade(0.62), None, Layer::Floor).rank = -2;
    // The floor, with planks or tiles on it.
    let base = geom::box_faces(v3((min.0 + max.0) / 2.0, -0.2, (min.1 + max.1) / 2.0), v3(w / 2.0 + 0.1, 0.2, d / 2.0 + 0.1), &M3::I);
    cx.add(base, pal.floor.shade(0.5), None, Layer::Floor).rank = -1;
    let top = geom::box_faces(v3((min.0 + max.0) / 2.0, -0.005, (min.1 + max.1) / 2.0), v3(w / 2.0, 0.005, d / 2.0), &M3::I);
    cx.add(top, pal.floor.shade(0.82), None, Layer::Floor).rank = 1;
    floor_pattern(cx, plan, style.theme, &pal);

    // Rugs under each workspace, with a border.
    for (i, z) in plan.zones.iter().enumerate() {
        let rug = pal.rugs[i % pal.rugs.len()];
        let outer = geom::rounded_rect((z.min.0, z.min.1), (z.max.0, z.max.1), 0.45, 4);
        cx.add(geom::slab(&outer, 0.0, 0.02), rug.shade(0.7), None, Layer::Decal).rank = 3;
        let inner = geom::rounded_rect((z.min.0 + 0.14, z.min.1 + 0.14), (z.max.0 - 0.14, z.max.1 - 0.14), 0.33, 4);
        cx.add(geom::slab(&inner, 0.021, 0.0), rug, None, Layer::Decal).rank = 4;
    }

    // The areas to rest, play and meet in.
    for area in &plan.areas {
        match area.kind {
            AreaKind::Lounge => lounge(cx, area, &pal),
            AreaKind::Games => games(cx, area, &pal),
            AreaKind::Meeting => meeting(cx, area, &pal),
        }
    }

    // Walls on the far sides only, with what hangs on them.
    let eye = cam.eye();
    let (mx, mz) = ((min.0 + max.0) / 2.0, (min.1 + max.1) / 2.0);
    let walls = [
        (eye.z > mz, WallFrame { origin: v3(min.0, 0.0, min.1), rot: M3::I, len: w }),
        (eye.x < mx, WallFrame { origin: v3(max.0, 0.0, min.1), rot: M3::rot_y(-FRAC_PI_2), len: d }),
        (eye.z < mz, WallFrame { origin: v3(max.0, 0.0, max.1), rot: M3::rot_y(PI), len: w }),
        (eye.x > mx, WallFrame { origin: v3(min.0, 0.0, max.1), rot: M3::rot_y(FRAC_PI_2), len: d }),
    ];
    let focus = ((plan.content_min.0 - 3.0, plan.content_min.1 - 3.0), (plan.content_max.0 + 3.0, plan.content_max.1 + 3.0));
    for (i, (shown, wall)) in walls.iter().enumerate() {
        if *shown {
            wall_with_decor(cx, wall, i, style, &pal, focus);
        }
    }
}

/// A wall seen from inside: where it starts, how it is turned, how long it is.
struct WallFrame {
    origin: V3,
    rot: M3,
    len: f32,
}

impl WallFrame {
    fn at(&self, u: f32, v: f32, w: f32) -> V3 {
        self.origin.add(self.rot.apply(v3(u, v, w)))
    }
}

fn floor_pattern(cx: &mut Ctx, plan: &Plan, theme: OfficeTheme, pal: &Palette) {
    let (min, max) = (plan.min, plan.max);
    match theme {
        OfficeTheme::Studio => {
            // Large tiles in two tones, like a studio floor.
            let step = (1.4f32).max((max.0 - min.0).max(max.1 - min.1) / 36.0);
            let (nx, nz) = (((max.0 - min.0) / step).ceil() as usize, ((max.1 - min.1) / step).ceil() as usize);
            for ix in 0..nx {
                for iz in 0..nz {
                    let (x0, z0) = (min.0 + ix as f32 * step, min.1 + iz as f32 * step);
                    let (x1, z1) = ((x0 + step).min(max.0), (z0 + step).min(max.1));
                    let tone = if (ix + iz) % 2 == 0 { 1.0 } else { 0.94 };
                    let tile = geom::slab(&[(x0 + 0.012, z0 + 0.012), (x1 - 0.012, z0 + 0.012), (x1 - 0.012, z1 - 0.012), (x0 + 0.012, z1 - 0.012)], 0.0, 0.0);
                    cx.add(tile, pal.floor.shade(tone), None, Layer::Decal).rank = 2;
                }
            }
        }
        _ => {
            // Planks along the room, each a little different.
            let width = (0.55f32).max((max.0 - min.0) / 150.0);
            let n = ((max.0 - min.0) / width).ceil() as usize;
            for i in 0..n {
                let (x0, x1) = (min.0 + i as f32 * width, (min.0 + (i + 1) as f32 * width).min(max.0));
                let tone = 0.93 + 0.07 * ((hash(&format!("p{i}")) % 100) as f32 / 100.0);
                let plank = geom::slab(&[(x0 + 0.01, min.1), (x1 - 0.01, min.1), (x1 - 0.01, max.1), (x0 + 0.01, max.1)], 0.0, 0.0);
                cx.add(plank, pal.floor.shade(tone), None, Layer::Decal).rank = 2;
            }
        }
    }
}

fn wall_with_decor(cx: &mut Ctx, wall: &WallFrame, index: usize, style: &OfficeStyle, pal: &Palette, focus: ((f32, f32), (f32, f32))) {
    let (len, h, th) = (wall.len, WALL_H, 0.18);
    let r = &wall.rot;
    let wall_c = pal.wall;
    let put = |cx: &mut Ctx, u: f32, v: f32, w: f32, size: (f32, f32, f32), color: Rgb| -> usize {
        let faces = geom::box_faces(wall.at(u, v, w), v3(size.0 / 2.0, size.1 / 2.0, size.2 / 2.0), r);
        cx.add(faces, color, None, Layer::Wall);
        cx.parts.len() - 1
    };
    // The wall itself (a little longer at each end, so corners close), its skirting and its cap.
    put(cx, len / 2.0, h / 2.0, -th / 2.0, (len + 2.0 * th, h, th), wall_c);
    put(cx, len / 2.0, 0.07, 0.03, (len, 0.14, 0.06), wall_c.shade(0.72));
    put(cx, len / 2.0, h + 0.02, -th / 2.0, (len + 2.0 * th, 0.05, th + 0.04), wall_c.shade(1.12));

    // Windows, with gaps between them for what else the wall holds.
    let window_w = 2.3;
    let mut gaps: Vec<f32> = Vec::new();
    let mut u = 2.5;
    let mut windows = Vec::new();
    while u + window_w / 2.0 + 0.3 < len {
        windows.push(u);
        gaps.push(u + 2.15);
        u += 4.3;
    }
    if style.windows {
        for &cu in &windows {
            if far_from(wall.at(cu, 0.0, 0.0), focus, 12.0) {
                continue;
            }
            let (vc, wh) = (1.95, 1.5);
            let frame = pal.wall.shade(1.15);
            put(cx, cu, vc, 0.02, (window_w + 0.16, wh + 0.16, 0.05), frame);
            let glass = put(cx, cu, vc, 0.05, (window_w, wh, 0.02), pal.sky);
            cx.parts[glass].glow = true;
            put(cx, cu, vc, 0.07, (0.05, wh, 0.03), frame);
            put(cx, cu, vc, 0.07, (window_w, 0.05, 0.03), frame);
            put(cx, cu, vc - wh / 2.0 - 0.1, 0.12, (window_w + 0.3, 0.05, 0.2), frame.shade(0.96));
            if style.theme == OfficeTheme::Night {
                for k in 0..4 {
                    let star = put(cx, cu - 0.8 + 0.45 * k as f32, vc + 0.3 - 0.18 * (k % 3) as f32, 0.07, (0.03, 0.03, 0.01), WHITE);
                    cx.parts[star].glow = true;
                }
            }
            // The light it throws on the floor.
            let beam = [wall.at(cu - window_w / 2.0, 0.03, 0.06), wall.at(cu + window_w / 2.0, 0.03, 0.06), wall.at(cu + window_w / 2.0 + 1.5, 0.03, 3.6), wall.at(cu - window_w / 2.0 + 1.5, 0.03, 3.6)];
            let beam_faces = vec![Face { pts: beam.iter().map(|p| v3(p.x, 0.024, p.z)).collect(), n: v3(0.0, 1.0, 0.0) }];
            let part = cx.add(beam_faces, if style.theme == OfficeTheme::Night { hex(0x7DA2FF) } else { hex(0xFFF3CF) }, None, Layer::Decal);
            part.alpha = if style.theme == OfficeTheme::Night { 0.08 } else { 0.16 };
            part.rank = 8;
            part.glow = true;
        }
    }

    // What hangs and stands along each wall.
    let kinds: [&[Decor]; 4] = [
        &[Decor::Poster, Decor::Bookcase, Decor::Poster],
        &[Decor::Kitchen, Decor::Clock, Decor::Poster],
        &[Decor::Poster, Decor::Clock, Decor::Poster],
        &[Decor::Bookcase, Decor::Poster, Decor::Clock],
    ];
    let slots: Vec<f32> = if gaps.is_empty() { vec![len / 2.0] } else { gaps };
    for (k, &su) in slots.iter().enumerate() {
        if su > len - 0.8 || far_from(wall.at(su, 0.0, 0.0), focus, 9.0) {
            continue;
        }
        let kind = kinds[index % 4][k % 3];
        let seed = hash(&format!("{index}-{k}"));
        match kind {
            Decor::Poster => poster(cx, wall, su, seed, pal),
            Decor::Clock => clock(cx, wall, su, pal),
            Decor::Bookcase => bookcase(cx, wall, su, seed, pal),
            Decor::Kitchen => kitchen(cx, wall, su, pal),
        }
    }
}

#[derive(Clone, Copy)]
enum Decor {
    Poster,
    Clock,
    Bookcase,
    Kitchen,
}

fn wall_box(cx: &mut Ctx, wall: &WallFrame, u: f32, v: f32, w: f32, size: (f32, f32, f32), color: Rgb) -> usize {
    let faces = geom::box_faces(wall.at(u, v, w), v3(size.0 / 2.0, size.1 / 2.0, size.2 / 2.0), &wall.rot);
    cx.add(faces, color, None, Layer::Wall);
    cx.parts.len() - 1
}

fn poster(cx: &mut Ctx, wall: &WallFrame, u: f32, seed: u32, pal: &Palette) {
    let (pw, ph) = (0.95, 1.25);
    wall_box(cx, wall, u, 1.55, 0.03, (pw + 0.08, ph + 0.08, 0.04), DARK.shade(1.6));
    wall_box(cx, wall, u, 1.55, 0.05, (pw, ph, 0.02), WHITE.mix(pal.wall, 0.3));
    let colors = [hex(0xE07A4F), hex(0x4C8DF6), hex(0xF2B84B), hex(0x3FB87F), hex(0x8E6BF2)];
    // An abstract picture: blocks of color.
    let a = colors[(seed % 5) as usize];
    let b = colors[((seed >> 3) % 5) as usize];
    wall_box(cx, wall, u - 0.15, 1.78, 0.065, (0.5, 0.42, 0.01), a);
    wall_box(cx, wall, u + 0.18, 1.45, 0.068, (0.42, 0.5, 0.01), b);
    wall_box(cx, wall, u, 1.17, 0.066, (0.7, 0.07, 0.01), DARK.shade(1.8));
}

fn clock(cx: &mut Ctx, wall: &WallFrame, u: f32, pal: &Palette) {
    let m = wall.rot.mul(&M3::rot_x(FRAC_PI_2));
    let at = wall.at(u, 1.95, 0.05);
    cx.add(geom::cylinder(at, &m, 0.33, 0.33, 0.06, 18), DARK.shade(1.5), None, Layer::Wall);
    cx.add(geom::cylinder(wall.at(u, 1.95, 0.085), &m, 0.29, 0.29, 0.02, 18), WHITE, None, Layer::Wall);
    for (len, ang, wdt) in [(0.19, 0.9, 0.025), (0.26, -1.7, 0.016)] {
        let tip = wall.at(u + len * f32::sin(ang), 1.95 + len * f32::cos(ang), 0.1);
        let mid = wall.at(u, 1.95, 0.1);
        cx.add(geom::capsule(mid, tip, wdt / 2.0, 6, 2), DARK, None, Layer::Wall);
    }
    let _ = pal;
}

fn bookcase(cx: &mut Ctx, wall: &WallFrame, u: f32, seed: u32, pal: &Palette) {
    let (bw, bh, bd) = (1.9, 2.2, 0.42);
    let wood = pal.desk.shade(0.78);
    wall_box(cx, wall, u, bh / 2.0, bd / 2.0, (bw, bh, bd - 0.02), wood.shade(0.7));
    for shelf in 0..4 {
        let y = 0.1 + shelf as f32 * 0.56;
        wall_box(cx, wall, u, y, bd / 2.0 + 0.01, (bw, 0.04, bd), wood);
        let mut x = u - bw / 2.0 + 0.1;
        let mut k = 0;
        while x < u + bw / 2.0 - 0.15 && k < 14 {
            let hh = 0.26 + 0.12 * (((seed >> (k % 16)) & 3) as f32 / 3.0);
            let ww = 0.06 + 0.05 * (((seed >> ((k + 5) % 16)) & 1) as f32);
            let colors = [hex(0xC9573D), hex(0x4C8DF6), hex(0xF2B84B), hex(0x3FB87F), hex(0x8E6BF2), hex(0xE9E4D8)];
            wall_box(cx, wall, x + ww / 2.0, y + 0.02 + hh / 2.0, bd / 2.0 + 0.02, (ww, hh, 0.26), colors[(k + shelf + seed as usize) % colors.len()]);
            x += ww + 0.012;
            k += 1;
        }
    }
}

fn kitchen(cx: &mut Ctx, wall: &WallFrame, u: f32, pal: &Palette) {
    let wood = pal.desk;
    wall_box(cx, wall, u, 0.46, 0.34, (2.1, 0.88, 0.62), wood.shade(0.8));
    wall_box(cx, wall, u, 0.91, 0.34, (2.16, 0.05, 0.68), WHITE.mix(wood, 0.15));
    for k in 0..3 {
        wall_box(cx, wall, u - 0.65 + 0.65 * k as f32, 0.46, 0.665, (0.58, 0.78, 0.012), wood.shade(0.95));
    }
    // A coffee machine and its cups.
    wall_box(cx, wall, u - 0.55, 1.14, 0.3, (0.34, 0.42, 0.34), DARK.shade(1.3));
    let lamp = wall_box(cx, wall, u - 0.55, 1.2, 0.48, (0.05, 0.05, 0.01), hex(0xE5564B));
    cx.parts[lamp].glow = true;
    for k in 0..3 {
        let m = wall.rot;
        let at = wall.at(u + 0.1 + 0.2 * k as f32, 0.99, 0.4);
        cx.add(geom::cylinder(at, &m, 0.045, 0.045, 0.09, 8), [hex(0xE07A4F), WHITE, hex(0x4C8DF6)][k], None, Layer::Wall);
    }
    // A water cooler beside it.
    let at = wall.at(u + 0.85, 0.5, 0.3);
    cx.add(geom::cylinder(at, &wall.rot, 0.16, 0.16, 1.0, 10), hex(0xE9EEF2), None, Layer::Wall);
    let bottle = geom::ellipsoid(wall.at(u + 0.85, 1.28, 0.3), v3(0.15, 0.2, 0.15), &wall.rot, 10, 5);
    let part = cx.add(bottle, hex(0x8EC7F2), None, Layer::Wall);
    part.alpha = 0.8;
}


// ---- Somewhere to rest, somewhere to play, somewhere to meet -----------------------------------

fn rug(cx: &mut Ctx, min: (f32, f32), max: (f32, f32), color: Rgb) {
    let outer = geom::rounded_rect(min, max, 0.8, 5);
    cx.add(geom::slab(&outer, 0.0, 0.02), color.shade(0.7), None, Layer::Decal).rank = 3;
    let inner = geom::rounded_rect((min.0 + 0.16, min.1 + 0.16), (max.0 - 0.16, max.1 - 0.16), 0.65, 5);
    cx.add(geom::slab(&inner, 0.021, 0.0), color, None, Layer::Decal).rank = 4;
}

fn lounge(cx: &mut Ctx, a: &Area, pal: &Palette) {
    let zc = (a.min.1 + a.max.1) / 2.0;
    let (d, sx) = (a.max.1 - a.min.1, a.min.0 + 1.5);
    rug(cx, (a.min.0 + 0.5, zc - d / 2.0 + 0.6), (a.max.0 - 0.3, zc + d / 2.0 - 0.6), pal.rugs[2]);
    let sofa = pal.rugs[0].shade(0.8);
    // A sofa along the wall side, facing the room.
    cx.wb((sx, 0.27, zc), (1.0, 0.34, 3.6), sofa);
    cx.wb((sx - 0.5, 0.64, zc), (0.2, 0.95, 3.6), sofa.shade(0.9));
    for side in [-1.0f32, 1.0] {
        cx.wb((sx, 0.42, zc + side * 1.7), (1.0, 0.68, 0.22), sofa.shade(0.85));
    }
    for k in 0..3 {
        cx.wb((sx + 0.05, 0.5, zc - 1.1 + 1.1 * k as f32), (0.8, 0.14, 1.0), sofa.shade(1.15));
    }
    shadow(cx, v3(sx, 0.0, zc), (0.0, 0.0), (0.9, 1.9), 0.2);
    // A coffee table with a few things on it.
    let tx = sx + 2.4;
    cx.wcyl((tx, 0.2, zc), 0.5, 0.5, 0.4, pal.desk.shade(0.85));
    cx.wcyl((tx, 0.42, zc), 0.62, 0.62, 0.04, hex(0xBFE3F5)).alpha = 0.7;
    cx.wcyl((tx + 0.15, 0.52, zc + 0.15), 0.045, 0.045, 0.1, WHITE);
    cx.wb((tx - 0.2, 0.46, zc - 0.1), (0.3, 0.03, 0.22), hex(0xC9573D));
    shadow(cx, v3(tx, 0.0, zc), (0.0, 0.0), (0.8, 0.8), 0.2);
    // Two armchairs on the other side of it.
    for side in [-1.0f32, 1.0] {
        let (x, z) = (tx + 1.5, zc + side * 2.0);
        cx.wb((x, 0.25, z), (0.95, 0.32, 0.95), sofa.shade(1.05));
        cx.wb((x + 0.45, 0.62, z), (0.14, 0.82, 0.95), sofa.shade(0.9));
        for arm in [-1.0f32, 1.0] {
            cx.wb((x, 0.4, z + arm * 0.45), (0.95, 0.5, 0.12), sofa.shade(0.85));
        }
    }
    // A floor lamp and two bean bags.
    cx.wcyl((sx - 0.2, 0.9, zc - 2.5), 0.03, 0.03, 1.8, hex(0x3A3F4B));
    cx.wcyl((sx - 0.2, 1.85, zc - 2.5), 0.28, 0.16, 0.34, hex(0xFFE9A8)).glow = true;
    cx.wball((tx + 0.4, 0.32, zc + 3.2), (0.55, 0.36, 0.55), hex(0xE07A4F));
    cx.wball((tx + 1.4, 0.32, zc + 3.6), (0.5, 0.33, 0.5), hex(0x2AA79B));
    shadow(cx, v3(tx + 0.4, 0.0, zc + 3.2), (0.0, 0.0), (0.7, 0.7), 0.2);
    shadow(cx, v3(tx + 1.4, 0.0, zc + 3.6), (0.0, 0.0), (0.65, 0.65), 0.2);
}

fn games(cx: &mut Ctx, a: &Area, pal: &Palette) {
    let zc = (a.min.1 + a.max.1) / 2.0;
    let d = a.max.1 - a.min.1;
    rug(cx, (a.min.0 + 0.4, zc - d / 2.0 + 0.6), (a.max.0 - 1.9, zc + d / 2.0 - 0.6), pal.rugs[4]);
    // A ping-pong table.
    let (px, pz) = (a.min.0 + 3.3, zc - 1.0);
    cx.wb((px, 0.76, pz), (2.74, 0.05, 1.52), hex(0x2F7D5A));
    cx.wpanel((px, 0.7875, pz), v3(1.3, 0.0, 0.0), v3(0.0, 0.0, 0.014), v3(0.0, 1.0, 0.0), WHITE);
    cx.wpanel((px, 0.7875, pz), v3(0.014, 0.0, 0.0), v3(0.0, 0.0, 0.72), v3(0.0, 1.0, 0.0), WHITE);
    for (sx, sz) in [(-1.2, -0.6), (1.2, -0.6), (-1.2, 0.6), (1.2, 0.6)] {
        cx.wb((px + sx, 0.37, pz + sz), (0.07, 0.74, 0.07), DARK.shade(1.3));
    }
    let net = cx.wb((px, 0.87, pz), (0.015, 0.14, 1.66), WHITE);
    net.alpha = 0.7;
    cx.wcyl((px - 1.0, 0.795, pz + 0.3), 0.09, 0.09, 0.012, hex(0xD1453F));
    cx.wcyl((px + 1.0, 0.795, pz - 0.3), 0.09, 0.09, 0.012, hex(0x4C8DF6));
    cx.wball((px + 0.4, 0.81, pz), (0.02, 0.02, 0.02), hex(0xF2B84B));
    shadow(cx, v3(px, 0.0, pz), (0.0, 0.0), (1.5, 0.9), 0.2);
    // A table football.
    let (fx, fz) = (a.min.0 + 3.3, zc + 2.4);
    cx.wb((fx, 0.8, fz), (1.4, 0.2, 0.78), hex(0x8A5A3A));
    for (sx, sz) in [(-0.62, -0.32), (0.62, -0.32), (-0.62, 0.32), (0.62, 0.32)] {
        cx.wb((fx + sx, 0.36, fz + sz), (0.07, 0.72, 0.07), DARK.shade(1.3));
    }
    cx.wpanel((fx, 0.9015, fz), v3(0.62, 0.0, 0.0), v3(0.0, 0.0, 0.33), v3(0.0, 1.0, 0.0), hex(0x3F9F5F));
    for k in 0..3 {
        cx.wb((fx - 0.35 + 0.35 * k as f32, 0.94, fz), (0.03, 0.03, 1.0), hex(0xB9BEC6));
        cx.wb((fx - 0.35 + 0.35 * k as f32, 0.95, fz + 0.1), (0.05, 0.1, 0.07), if k % 2 == 0 { hex(0xD1453F) } else { hex(0x4C8DF6) });
    }
    shadow(cx, v3(fx, 0.0, fz), (0.0, 0.0), (1.0, 0.6), 0.2);
    // Two arcade machines against the far side.
    for (k, z) in [zc - 1.6, zc + 0.2].into_iter().enumerate() {
        let x = a.max.0 - 1.0;
        let body = [hex(0x2A2F6B), hex(0x6B2A4A)][k];
        cx.wb((x, 0.95, z), (0.9, 1.9, 0.8), body);
        cx.wb((x - 0.1, 1.84, z), (0.9, 0.22, 0.8), body.shade(1.5)).glow = true;
        cx.wpanel((x - 0.451, 1.42, z), v3(0.0, 0.0, 0.31), v3(0.0, 0.24, 0.0), v3(-1.0, 0.0, 0.0), [hex(0x52E5F1), hex(0xF2B84B)][k]);
        cx.wb((x - 0.4, 1.0, z), (0.5, 0.06, 0.7), body.shade(0.8));
        cx.wcyl((x - 0.4, 1.1, z - 0.1), 0.02, 0.02, 0.14, DARK);
        cx.wball((x - 0.4, 1.2, z - 0.1), (0.04, 0.04, 0.04), hex(0xD1453F));
        shadow(cx, v3(x, 0.0, z), (0.0, 0.0), (0.7, 0.7), 0.2);
    }
    cx.wball((a.min.0 + 1.2, 0.32, zc + 3.0), (0.55, 0.36, 0.55), hex(0x8E6BF2));
    cx.wball((a.min.0 + 2.2, 0.32, zc + 3.6), (0.5, 0.33, 0.5), hex(0xF2B84B));
}

fn meeting(cx: &mut Ctx, a: &Area, pal: &Palette) {
    let (xc, zc) = ((a.min.0 + a.max.0) / 2.0, (a.min.1 + a.max.1) / 2.0);
    let (w, d) = (a.max.0 - a.min.0, a.max.1 - a.min.1);
    rug(cx, (a.min.0 + 0.4, a.min.1 + 0.8), (a.max.0 - 0.4, a.max.1 - 0.4), pal.rugs[1]);
    // Glass walls on the three open sides, with posts.
    let glass = hex(0xBFE3F5);
    cx.wb((a.min.0, 1.3, zc), (0.04, 2.6, d), glass).alpha = 0.18;
    cx.wb((a.max.0, 1.3, zc), (0.04, 2.6, d), glass).alpha = 0.18;
    cx.wb((xc, 1.3, a.max.1), (w, 2.6, 0.04), glass).alpha = 0.18;
    for k in 0..=4 {
        let x = a.min.0 + w * k as f32 / 4.0;
        cx.wb((x, 1.35, a.max.1), (0.08, 2.7, 0.08), DARK.shade(1.4));
    }
    for z in [a.min.1, a.max.1] {
        for x in [a.min.0, a.max.0] {
            cx.wb((x, 1.35, z), (0.08, 2.7, 0.08), DARK.shade(1.4));
        }
    }
    cx.wb((xc, 2.66, a.max.1), (w, 0.07, 0.07), DARK.shade(1.4));
    // A long table and chairs around it.
    let tz = zc + 0.4;
    cx.wb((xc, 0.76, tz), (4.4, 0.08, 1.5), pal.desk);
    for sx in [-1.6f32, 1.6] {
        cx.wb((xc + sx, 0.36, tz), (0.14, 0.72, 1.0), pal.desk.shade(0.8));
    }
    shadow(cx, v3(xc, 0.0, tz), (0.0, 0.0), (2.4, 1.1), 0.2);
    for k in 0..4 {
        for side in [-1.0f32, 1.0] {
            let (x, z) = (xc - 1.5 + k as f32 * 1.0, tz + side * 1.2);
            cx.wb((x, 0.45, z), (0.5, 0.07, 0.5), pal.chair);
            cx.wb((x, 0.78, z + side * 0.24), (0.5, 0.6, 0.06), pal.chair.shade(1.1));
            cx.wb((x, 0.22, z), (0.06, 0.4, 0.06), hex(0x8A8F99));
        }
    }
    // A whiteboard on a stand at the far end, with scribbles on it.
    let bz = a.min.1 + 1.0;
    cx.wb((xc, 1.55, bz), (2.8, 1.4, 0.06), WHITE);
    cx.wb((xc, 1.55, bz - 0.04), (2.9, 1.5, 0.03), DARK.shade(1.6));
    for sx in [-1.2f32, 1.2] {
        cx.wb((xc + sx, 0.45, bz), (0.06, 0.9, 0.3), DARK.shade(1.3));
    }
    let marks = [hex(0xD1453F), hex(0x4C8DF6), hex(0x3FB87F), hex(0xF2B84B)];
    for k in 0..6 {
        cx.wpanel((xc - 0.7 + 0.2 * (k % 3) as f32, 1.95 - 0.25 * (k / 3) as f32 - 0.1 * (k % 2) as f32, bz + 0.032), v3(0.28 - 0.04 * (k % 3) as f32, 0.0, 0.0), v3(0.0, 0.025, 0.0), v3(0.0, 0.0, 1.0), marks[k % 4]);
    }
}

fn plant(cx: &mut Ctx, x: f32, z: f32, scale: f32) {
    let mut s = St { cx, base: v3(x, 0.0, z), owner: usize::MAX };
    let owned = |p: &mut Part| p.owner = None;
    owned(s.cyl((0.0, 0.2 * scale, 0.0), &M3::I, 0.17 * scale, 0.25 * scale, 0.4 * scale, hex(0xC0654A)));
    owned(s.cyl((0.0, 0.405 * scale, 0.0), &M3::I, 0.24 * scale, 0.24 * scale, 0.02, hex(0x3A2A20)));
    owned(s.cyl((0.0, 0.43 * scale, 0.0), &M3::I, 0.215 * scale, 0.215 * scale, 0.03, hex(0x4A3526)));
    let greens = [hex(0x2F7D45), hex(0x3F8F4F), hex(0x57A55F), hex(0x2A6E3F)];
    for k in 0..7 {
        let a = k as f32 * 0.9 + (x + z) * 0.3;
        let r = 0.17 * scale;
        let (px, pz) = (r * a.cos(), r * a.sin());
        let h = (0.62 + 0.22 * ((k % 3) as f32)) * scale;
        owned(s.ell((px, h, pz), (0.17 * scale, 0.15 * scale, 0.17 * scale), &M3::I, greens[k % greens.len()]));
    }
    for k in 0..4 {
        let a = k as f32 * 1.6 + 0.5;
        owned(s.ell((0.07 * scale * a.cos(), 1.0 * scale, 0.07 * scale * a.sin()), (0.07 * scale, 0.27 * scale, 0.025 * scale), &M3::euler(a, 0.0, 0.5 * (if k % 2 == 0 { 1.0 } else { -1.0 })), greens[(k + 1) % greens.len()]));
    }
    shadow(s.cx, v3(x, 0.0, z), (0.0, 0.0), (0.3 * scale, 0.3 * scale), 0.2);
}


/// Where the plants stand, and how big they are: the corners of the room, between the workspaces,
/// and around the areas.
fn plant_spots(plan: &Plan, style: &OfficeStyle) -> Vec<(f32, f32, f32)> {
    if !style.plants {
        return Vec::new();
    }
    let (min, max) = (plan.min, plan.max);
    let mut spots = vec![(min.0 + 0.7, min.1 + 0.7, 1.0), (max.0 - 0.7, min.1 + 0.7, 1.0), (min.0 + 0.7, max.1 - 0.7, 1.0), (max.0 - 0.7, max.1 - 0.7, 1.0)];
    for pair in plan.zones.windows(2) {
        spots.push((pair[0].max.0 + ZONE_GAP / 2.0, pair[0].min.1 + 0.8, 0.8));
    }
    for a in &plan.areas {
        spots.push((a.min.0 + 0.5, a.max.1 - 0.5, 0.9));
        spots.push((a.max.0 - 0.5, a.min.1 + 0.5, 0.9));
    }
    spots
}

/// A piece of the scene that is built and painted on its own, so that one that has not changed since
/// the last frame can be reused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChunkId {
    /// The floor, the walls with what hangs on them, the rugs and the areas.
    Room,
    Plant(usize),
    Station(usize),
}

pub struct Chunk {
    #[allow(dead_code)]
    pub id: ChunkId,
    pub parts: Vec<Part>,
}

pub fn chunk_ids(plan: &Plan, style: &OfficeStyle) -> Vec<ChunkId> {
    let mut ids = vec![ChunkId::Room];
    ids.extend((0..plant_spots(plan, style).len()).map(ChunkId::Plant));
    ids.extend((0..plan.seats.len()).map(ChunkId::Station));
    ids
}

/// A chunk that moves: someone typing, someone waving. The others only change when the camera does.
pub fn is_dynamic(plan: &Plan, id: ChunkId) -> bool {
    matches!(id, ChunkId::Station(i) if plan.seats.get(i).is_some_and(|s| matches!(s.mood, super::Mood::Working | super::Mood::Alert)))
}

fn chunk_center(plan: &Plan, style: &OfficeStyle, id: ChunkId) -> V3 {
    match id {
        ChunkId::Room => v3((plan.min.0 + plan.max.0) / 2.0, 0.0, (plan.min.1 + plan.max.1) / 2.0),
        ChunkId::Plant(i) => plant_spots(plan, style).get(i).map_or(v3(0.0, 0.5, 0.0), |p| v3(p.0, 0.6, p.1)),
        ChunkId::Station(i) => plan.seats.get(i).map_or(v3(0.0, 0.5, 0.0), |s| s.at.add(v3(0.0, 0.8, 0.0))),
    }
}

/// The chunks from the farthest to the nearest, the room under all of them: the order to paint in.
pub fn chunk_order(plan: &Plan, style: &OfficeStyle, cam: &Camera) -> Vec<ChunkId> {
    let eye = cam.eye();
    let forward = cam.target.sub(eye).unit();
    let mut keyed: Vec<(ChunkId, f32)> = chunk_ids(plan, style)
        .into_iter()
        .filter(|id| *id != ChunkId::Room)
        .map(|id| (id, chunk_center(plan, style, id).sub(eye).dot(forward)))
        .collect();
    keyed.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    std::iter::once(ChunkId::Room).chain(keyed.into_iter().map(|k| k.0)).collect()
}

pub fn build_chunk(plan: &Plan, style: &OfficeStyle, cam: &Camera, t: f32, id: ChunkId) -> Chunk {
    let pal = palette(style.theme);
    let mut cx = Ctx { parts: Vec::new(), det: detail_for(cam.distance) };
    match id {
        ChunkId::Room => room(&mut cx, plan, style, cam),
        ChunkId::Plant(i) => {
            if let Some(&(x, z, scale)) = plant_spots(plan, style).get(i) {
                plant(&mut cx, x, z, scale);
            }
        }
        ChunkId::Station(i) => {
            if let Some(seat) = plan.seats.get(i) {
                let look = style.looks.get(&seat.pane).copied().unwrap_or_else(|| super::default_look(seat.agent, &seat.pane));
                station(&mut cx, seat, i, look, &pal, t);
            }
        }
    }
    Chunk { id, parts: cx.parts }
}

/// Every part of the scene together (the pieces a window paints one by one; the tests want the
/// whole room at once).
#[cfg(test)]
pub fn build(plan: &Plan, style: &OfficeStyle, cam: &Camera, t: f32) -> Vec<Part> {
    chunk_ids(plan, style).into_iter().flat_map(|id| build_chunk(plan, style, cam, t, id).parts).collect()
}

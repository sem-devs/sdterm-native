//! The geometry under the office: vectors, rotations, and the solids it is built from. Every solid is
//! a list of flat faces, each with its outward normal, so the scene can cull and shade them without
//! knowing what shape they came from.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

pub const fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

impl V3 {
    pub fn add(self, o: V3) -> V3 {
        v3(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    pub fn sub(self, o: V3) -> V3 {
        v3(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    pub fn scale(self, k: f32) -> V3 {
        v3(self.x * k, self.y * k, self.z * k)
    }
    pub fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub fn cross(self, o: V3) -> V3 {
        v3(self.y * o.z - self.z * o.y, self.z * o.x - self.x * o.z, self.x * o.y - self.y * o.x)
    }
    pub fn len(self) -> f32 {
        self.dot(self).sqrt()
    }
    pub fn unit(self) -> V3 {
        let len = self.len();
        if len < 1e-6 { self } else { self.scale(1.0 / len) }
    }
    pub fn lerp(self, o: V3, t: f32) -> V3 {
        self.add(o.sub(self).scale(t))
    }
}

/// A rotation. Rows of the matrix; `apply` turns a vector the way the solid is turned.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct M3(pub [[f32; 3]; 3]);

impl M3 {
    pub const I: M3 = M3([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    pub fn rot_y(a: f32) -> M3 {
        let (s, c) = a.sin_cos();
        M3([[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]])
    }
    pub fn rot_x(a: f32) -> M3 {
        let (s, c) = a.sin_cos();
        M3([[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]])
    }
    pub fn rot_z(a: f32) -> M3 {
        let (s, c) = a.sin_cos();
        M3([[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]])
    }
    pub fn mul(&self, o: &M3) -> M3 {
        let mut m = [[0.0; 3]; 3];
        for (i, row) in m.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = (0..3).map(|k| self.0[i][k] * o.0[k][j]).sum();
            }
        }
        M3(m)
    }
    /// Turn around the vertical, then tilt forward or back, then lean sideways.
    pub fn euler(yaw: f32, pitch: f32, roll: f32) -> M3 {
        M3::rot_y(yaw).mul(&M3::rot_x(pitch)).mul(&M3::rot_z(roll))
    }
    pub fn apply(&self, v: V3) -> V3 {
        let m = &self.0;
        v3(
            m[0][0] * v.x + m[0][1] * v.y + m[0][2] * v.z,
            m[1][0] * v.x + m[1][1] * v.y + m[1][2] * v.z,
            m[2][0] * v.x + m[2][1] * v.y + m[2][2] * v.z,
        )
    }
    /// The rotation that takes the up axis to `axis`: for a solid that is built standing and has to
    /// lie along something.
    pub fn along(axis: V3) -> M3 {
        let y = axis.unit();
        let helper = if y.y.abs() < 0.99 { v3(0.0, 1.0, 0.0) } else { v3(1.0, 0.0, 0.0) };
        let x = helper.cross(y).unit();
        let z = x.cross(y);
        M3([[x.x, y.x, z.x], [x.y, y.y, z.y], [x.z, y.z, z.z]])
    }
}

/// One flat polygon of a solid, with the direction it faces.
#[derive(Clone, Debug)]
pub struct Face {
    pub pts: Vec<V3>,
    pub n: V3,
}

/// The normal of a polygon (Newell's method, so it holds for any number of corners).
fn newell(pts: &[V3]) -> V3 {
    let mut n = v3(0.0, 0.0, 0.0);
    for i in 0..pts.len() {
        let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    n.unit()
}

/// A face whose normal is made to point away from `inside`.
fn facing_away(mut pts: Vec<V3>, inside: V3) -> Option<Face> {
    // Corners that coincide (the tip of a sphere) make a triangle out of a quad.
    pts.dedup_by(|a, b| a.sub(*b).len() < 1e-5);
    if pts.len() > 1 && pts[0].sub(pts[pts.len() - 1]).len() < 1e-5 {
        pts.pop();
    }
    if pts.len() < 3 {
        return None;
    }
    let mut n = newell(&pts);
    if n.len() < 0.5 {
        return None;
    }
    let mid = pts.iter().fold(v3(0.0, 0.0, 0.0), |a, p| a.add(*p)).scale(1.0 / pts.len() as f32);
    if n.dot(mid.sub(inside)) < 0.0 {
        n = n.scale(-1.0);
    }
    Some(Face { pts, n })
}

/// A box of half-extents `half` around `c`, turned by `r`.
pub fn box_faces(c: V3, half: V3, r: &M3) -> Vec<Face> {
    // (normal, the four corners as signs)
    const SIDES: [([f32; 3], [[f32; 3]; 4]); 6] = [
        ([0., 1., 0.], [[-1., 1., -1.], [1., 1., -1.], [1., 1., 1.], [-1., 1., 1.]]),
        ([0., -1., 0.], [[-1., -1., -1.], [-1., -1., 1.], [1., -1., 1.], [1., -1., -1.]]),
        ([0., 0., 1.], [[-1., -1., 1.], [-1., 1., 1.], [1., 1., 1.], [1., -1., 1.]]),
        ([0., 0., -1.], [[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., -1.]]),
        ([1., 0., 0.], [[1., -1., -1.], [1., -1., 1.], [1., 1., 1.], [1., 1., -1.]]),
        ([-1., 0., 0.], [[-1., -1., -1.], [-1., 1., -1.], [-1., 1., 1.], [-1., -1., 1.]]),
    ];
    SIDES
        .iter()
        .map(|(n, corners)| Face {
            pts: corners
                .iter()
                .map(|s| c.add(r.apply(v3(s[0] * half.x, s[1] * half.y, s[2] * half.z))))
                .collect(),
            n: r.apply(v3(n[0], n[1], n[2])),
        })
        .collect()
}

/// A solid made by turning a profile around the up axis: sphere, ellipsoid, cylinder, cone, pot,
/// capsule. `profile` is (height, radius) from the bottom up, in a unit-less local space that `scale`
/// stretches; `r` turns the whole thing and `c` is where its local origin goes. With `caps` the open
/// ends are closed by a flat polygon.
pub fn revolve(c: V3, r: &M3, scale: V3, profile: &[(f32, f32)], sides: usize, caps: bool) -> Vec<Face> {
    let sides = sides.max(3);
    let point = |y: f32, rho: f32, k: usize| {
        let a = TAU * k as f32 / sides as f32;
        c.add(r.apply(v3(rho * a.cos() * scale.x, y * scale.y, rho * a.sin() * scale.z)))
    };
    let on_axis = |y: f32| c.add(r.apply(v3(0.0, y * scale.y, 0.0)));
    let mut faces = Vec::new();
    for pair in profile.windows(2) {
        let ((y0, r0), (y1, r1)) = (pair[0], pair[1]);
        let inside = on_axis((y0 + y1) / 2.0);
        for k in 0..sides {
            let quad = vec![point(y0, r0, k), point(y0, r0, k + 1), point(y1, r1, k + 1), point(y1, r1, k)];
            if let Some(f) = facing_away(quad, inside) {
                faces.push(f);
            }
        }
    }
    if caps {
        let up = r.apply(v3(0.0, 1.0, 0.0));
        if let Some(&(y, rho)) = profile.first().filter(|p| p.1 > 1e-4) {
            faces.push(Face { pts: (0..sides).rev().map(|k| point(y, rho, k)).collect(), n: up.scale(-1.0) });
        }
        if let Some(&(y, rho)) = profile.last().filter(|p| p.1 > 1e-4) {
            faces.push(Face { pts: (0..sides).map(|k| point(y, rho, k)).collect(), n: up });
        }
    }
    faces
}

/// The profile of a unit sphere with `rings` bands, bottom to top.
pub fn sphere_profile(rings: usize) -> Vec<(f32, f32)> {
    let rings = rings.max(2);
    (0..=rings)
        .map(|j| {
            let a = -FRAC_PI_2 + PI * j as f32 / rings as f32;
            (a.sin(), a.cos().max(0.0))
        })
        .collect()
}

pub fn ellipsoid(c: V3, radii: V3, r: &M3, sides: usize, rings: usize) -> Vec<Face> {
    revolve(c, r, radii, &sphere_profile(rings), sides, false)
}

#[cfg(test)]
pub fn sphere(c: V3, radius: f32, sides: usize, rings: usize) -> Vec<Face> {
    ellipsoid(c, v3(radius, radius, radius), &M3::I, sides, rings)
}

/// A cylinder (or, with different radii, a cone or a pot) standing on its bottom, `h` tall.
pub fn cylinder(c: V3, r: &M3, bottom: f32, top: f32, h: f32, sides: usize) -> Vec<Face> {
    revolve(c, r, v3(1.0, 1.0, 1.0), &[(-h / 2.0, bottom), (h / 2.0, top)], sides, true)
}

/// The part of a sphere from its pole down to `reach` radians: a dome, for hair and hats. Its pole
/// points up in the local space, so `r` tilts it.
pub fn dome(c: V3, radii: V3, r: &M3, reach: f32, sides: usize, rings: usize) -> Vec<Face> {
    let rings = rings.max(2);
    let profile: Vec<(f32, f32)> = (0..=rings)
        .map(|j| {
            let a = reach * (1.0 - j as f32 / rings as f32);
            (a.cos(), a.sin())
        })
        .collect();
    revolve(c, r, radii, &profile, sides, false)
}

/// A rod with round ends from `a` to `b`: limbs, torsos, a lamp's arm.
pub fn capsule(a: V3, b: V3, radius: f32, sides: usize, rings: usize) -> Vec<Face> {
    let axis = b.sub(a);
    let length = axis.len();
    let r = M3::along(if length < 1e-5 { v3(0.0, 1.0, 0.0) } else { axis });
    let rings = rings.max(2);
    let mut profile = Vec::new();
    for j in 0..=rings {
        let ang = FRAC_PI_2 * j as f32 / rings as f32;
        profile.push((-radius * ang.cos(), radius * ang.sin()));
    }
    for j in 0..=rings {
        let ang = FRAC_PI_2 * j as f32 / rings as f32;
        profile.push((length + radius * ang.sin(), radius * ang.cos()));
    }
    revolve(a, &r, v3(1.0, 1.0, 1.0), &profile, sides, false)
}

/// One flat face: a rectangle in the plane with normal `n`, `hu` and `hv` its half-sides. For what is
/// stuck on a surface (a screen's picture, a drawer front): seen from behind it is not there.
pub fn panel(c: V3, hu: V3, hv: V3, n: V3) -> Vec<Face> {
    vec![Face { pts: vec![c.sub(hu).sub(hv), c.add(hu).sub(hv), c.add(hu).add(hv), c.sub(hu).add(hv)], n: n.unit() }]
}

/// A rectangle with rounded corners, as the points of its outline on the floor plane.
pub fn rounded_rect(min: (f32, f32), max: (f32, f32), radius: f32, steps: usize) -> Vec<(f32, f32)> {
    let radius = radius.min((max.0 - min.0) / 2.0).min((max.1 - min.1) / 2.0).max(0.0);
    let steps = steps.max(1);
    let mut out = Vec::new();
    let corners = [
        ((max.0 - radius, min.1 + radius), -FRAC_PI_2),
        ((max.0 - radius, max.1 - radius), 0.0),
        ((min.0 + radius, max.1 - radius), FRAC_PI_2),
        ((min.0 + radius, min.1 + radius), PI),
    ];
    for ((cx, cz), start) in corners {
        for i in 0..=steps {
            let a = start + FRAC_PI_2 * i as f32 / steps as f32;
            out.push((cx + radius * a.cos(), cz + radius * a.sin()));
        }
    }
    out
}

/// A flat slab: the outline `outline` (x, z) lifted from `y` to `y + height`. Only the top and sides
/// are made: nobody looks at the bottom.
pub fn slab(outline: &[(f32, f32)], y: f32, height: f32) -> Vec<Face> {
    let top: Vec<V3> = outline.iter().map(|&(x, z)| v3(x, y + height, z)).collect();
    let mut faces = vec![Face { pts: top.clone(), n: v3(0.0, 1.0, 0.0) }];
    let center = {
        let n = outline.len() as f32;
        v3(outline.iter().map(|p| p.0).sum::<f32>() / n, y, outline.iter().map(|p| p.1).sum::<f32>() / n)
    };
    if height > 0.004 {
        for i in 0..outline.len() {
            let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
            let quad = vec![v3(a.0, y, a.1), v3(b.0, y, b.1), v3(b.0, y + height, b.1), v3(a.0, y + height, a.1)];
            if let Some(f) = facing_away(quad, center.add(v3(0.0, height / 2.0, 0.0))) {
                faces.push(f);
            }
        }
    }
    faces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn center_of(faces: &[Face]) -> V3 {
        let all: Vec<V3> = faces.iter().flat_map(|f| f.pts.iter().copied()).collect();
        all.iter().fold(v3(0.0, 0.0, 0.0), |a, p| a.add(*p)).scale(1.0 / all.len() as f32)
    }

    #[test]
    fn rotations_keep_lengths_and_axes_line_up() {
        let r = M3::euler(0.7, -0.4, 0.2);
        let v = v3(1.0, 2.0, -3.0);
        assert!((r.apply(v).len() - v.len()).abs() < 1e-4);
        let axis = v3(1.0, 1.0, 0.0).unit();
        let up = M3::along(axis).apply(v3(0.0, 1.0, 0.0));
        assert!(up.sub(axis).len() < 1e-4);
        // Straight up and straight down do not break it.
        for a in [v3(0.0, 1.0, 0.0), v3(0.0, -1.0, 0.0)] {
            assert!(M3::along(a).apply(v3(0.0, 1.0, 0.0)).sub(a).len() < 1e-4);
        }
    }

    #[test]
    fn a_box_has_six_faces_that_face_away_from_it() {
        let faces = box_faces(v3(1.0, 2.0, 3.0), v3(0.5, 1.0, 0.25), &M3::rot_y(0.6));
        assert_eq!(faces.len(), 6);
        for f in &faces {
            assert!((f.n.len() - 1.0).abs() < 1e-4);
            let mid = f.pts.iter().fold(v3(0.0, 0.0, 0.0), |a, p| a.add(*p)).scale(0.25);
            assert!(f.n.dot(mid.sub(v3(1.0, 2.0, 3.0))) > 0.0);
        }
    }

    #[test]
    fn solids_of_revolution_face_outward_everywhere() {
        let c = v3(0.0, 1.0, 0.0);
        let solids = [
            sphere(c, 0.5, 10, 6),
            ellipsoid(c, v3(0.3, 0.6, 0.2), &M3::euler(0.3, 0.5, 0.0), 10, 6),
            cylinder(c, &M3::I, 0.3, 0.3, 1.0, 10),
            cylinder(c, &M3::I, 0.3, 0.0, 1.0, 10),
            dome(c, v3(0.5, 0.5, 0.5), &M3::rot_x(0.4), 1.9, 10, 5),
        ];
        for faces in solids.iter() {
            assert!(faces.len() > 10);
            let center = center_of(faces);
            for f in faces {
                let mid = f.pts.iter().fold(v3(0.0, 0.0, 0.0), |a, p| a.add(*p)).scale(1.0 / f.pts.len() as f32);
                assert!((f.n.len() - 1.0).abs() < 1e-3, "normal is not a unit vector");
                // Seen from the middle of the solid, the face looks away: its normal points out.
                assert!(f.n.dot(mid.sub(c)) > -0.35 || f.n.dot(mid.sub(center)) > -0.2, "a face of a solid faces inward");
            }
        }
    }

    #[test]
    fn a_capsule_runs_from_one_end_to_the_other_and_is_round_all_the_way() {
        let (a, b) = (v3(0.0, 0.0, 0.0), v3(0.0, 0.0, 2.0));
        let faces = capsule(a, b, 0.25, 8, 4);
        let pts: Vec<V3> = faces.iter().flat_map(|f| f.pts.iter().copied()).collect();
        let (zmin, zmax) = pts.iter().fold((f32::MAX, f32::MIN), |(lo, hi), p| (lo.min(p.z), hi.max(p.z)));
        assert!((zmin + 0.25).abs() < 1e-3 && (zmax - 2.25).abs() < 1e-3, "{zmin}..{zmax}");
        for p in &pts {
            // Never farther from the rod than its radius.
            let on_rod = v3(0.0, 0.0, p.z.clamp(0.0, 2.0));
            assert!(p.sub(on_rod).len() < 0.2501);
        }
        for f in &faces {
            let mid = f.pts.iter().fold(v3(0.0, 0.0, 0.0), |s, p| s.add(*p)).scale(1.0 / f.pts.len() as f32);
            let on_rod = v3(0.0, 0.0, mid.z.clamp(0.0, 2.0));
            assert!(f.n.dot(mid.sub(on_rod)) > 0.0, "a capsule face faces inward");
        }
        // A rod with no length is a ball, not a crash.
        assert!(!capsule(a, a, 0.2, 8, 4).is_empty());
    }

    #[test]
    fn a_panel_is_seen_from_its_front_only() {
        let faces = panel(v3(0.0, 1.0, 0.0), v3(0.5, 0.0, 0.0), v3(0.0, 0.25, 0.0), v3(0.0, 0.0, 1.0));
        assert_eq!(faces.len(), 1);
        let f = &faces[0];
        assert_eq!(f.pts.len(), 4);
        assert!(f.pts.iter().all(|p| (p.z).abs() < 1e-6));
        assert!((f.pts[0].sub(f.pts[2]).len() - (1.0f32 + 0.25).sqrt()).abs() < 1e-4, "half-sides 0.5 and 0.25");
    }

    #[test]
    fn a_rounded_slab_has_a_top_that_faces_up() {
        let outline = rounded_rect((0.0, 0.0), (4.0, 2.0), 0.5, 4);
        assert_eq!(outline.len(), 20);
        assert!(outline.iter().all(|p| p.0 >= -1e-4 && p.0 <= 4.0001 && p.1 >= -1e-4 && p.1 <= 2.0001));
        let faces = slab(&outline, 0.0, 0.05);
        assert_eq!(faces[0].n, v3(0.0, 1.0, 0.0));
        assert!(faces[1..].iter().all(|f| f.n.y.abs() < 1e-3), "the sides stand up");
        assert_eq!(slab(&outline, 0.0, 0.0).len(), 1, "a decal has only a top");
    }
}

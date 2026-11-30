use super::*;
use crate::model::OfficeStyle;
use geom::{Face, M3};

fn seat(pane: &str, mood: Mood) -> SeatInput {
    SeatInput { pane: pane.into(), label: pane.into(), agent: None, program: None, mood }
}

fn two_zones() -> Vec<ZoneInput> {
    vec![
        ZoneInput { name: "api".into(), seats: vec![seat("a", Mood::Working), seat("b", Mood::Empty), seat("c", Mood::Idle)] },
        ZoneInput { name: "web".into(), seats: vec![seat("d", Mood::Alert)] },
    ]
}

fn one(mood: Mood) -> Plan {
    plan(&[ZoneInput { name: "z".into(), seats: vec![seat("a", mood)] }])
}

fn part_of(faces: Vec<Face>, color: Rgb, owner: Option<usize>, layer: Layer) -> Part {
    Part::new(faces, color, owner, layer)
}

#[test]
fn the_target_is_in_the_middle_of_the_screen_and_behind_points_are_not_drawn() {
    let cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let ((x, y), depth) = cam.project(cam.target, (800.0, 600.0)).unwrap();
    assert!((x - 400.0).abs() < 0.01 && (y - 300.0).abs() < 0.01);
    assert!((depth - cam.distance).abs() < 0.01);
    let behind = cam.eye().add(cam.eye().sub(cam.target));
    assert!(cam.project(behind, (800.0, 600.0)).is_none());
}

#[test]
fn fitting_shows_the_whole_room_on_any_screen_shape() {
    let (min, max) = ((-1.6, -1.6), (20.0, 8.0));
    for viewport in [(1100.0, 700.0), (700.0, 900.0), (1900.0, 500.0)] {
        let mut cam = Camera::fit(min, max);
        cam.fit_to(min, max, viewport);
        for (x, z) in [(min.0, min.1), (max.0, min.1), (min.0, max.1), (max.0, max.1)] {
            let ((px, py), _) = cam.project(v3(x, 0.0, z), viewport).expect("in front of the camera");
            assert!(px > 0.0 && px < viewport.0 && py > 0.0 && py < viewport.1, "{viewport:?}: corner at {px},{py}");
        }
        let mut small = Camera::fit((-1.6, -1.6), (5.0, 5.0));
        small.fit_to((-1.6, -1.6), (5.0, 5.0), viewport);
        assert!(small.distance < cam.distance);
    }
}

#[test]
fn orbiting_turns_the_view_and_never_goes_over_the_top() {
    let mut cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let before = cam.eye();
    cam.orbit(1.0, 0.0);
    assert!((cam.eye().x - before.x).abs() > 0.5);
    cam.orbit(0.0, 10.0);
    assert!(cam.pitch <= MAX_PITCH);
    cam.orbit(0.0, -10.0);
    assert!(cam.pitch >= MIN_PITCH && cam.pitch >= cam.min_pitch);
    cam.zoom(1e-6);
    assert!(cam.distance >= 3.0);
    cam.zoom(1e9);
    assert!(cam.distance <= 80.0);
}

fn cube(x: f32, y: f32, z: f32, owner: usize, layer: Layer) -> Part {
    part_of(geom::box_faces(v3(x, y, z), v3(0.5, 0.5, 0.5), &M3::I), Rgb(0.5, 0.5, 0.5), Some(owner), layer)
}

#[test]
fn a_box_shows_three_faces_at_most_and_the_far_one_is_painted_first() {
    let cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let polys = draw(&[cube(4.0, 0.5, 4.0, 1, Layer::Thing)], &cam, (800.0, 600.0));
    assert!((1..=3).contains(&polys.len()), "{} faces", polys.len());
    // The camera looks from +z: the box at z=2 is farther than the one at z=6.
    let polys = draw(&[cube(4.0, 0.5, 6.0, 2, Layer::Thing), cube(4.0, 0.5, 2.0, 1, Layer::Thing)], &cam, (800.0, 600.0));
    assert_eq!(polys.first().and_then(|p| p.owner), Some(1));
    assert_eq!(polys.last().and_then(|p| p.owner), Some(2));
}

#[test]
fn flat_things_are_under_everything_whatever_their_distance() {
    let cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let floor = part_of(geom::box_faces(v3(5.0, -0.2, 5.0), v3(5.0, 0.2, 5.0), &M3::I), Rgb(0.4, 0.3, 0.2), None, Layer::Floor);
    let rug = part_of(geom::slab(&[(1.0, 1.0), (9.0, 1.0), (9.0, 9.0), (1.0, 9.0)], 0.0, 0.0), Rgb(0.2, 0.3, 0.4), None, Layer::Decal);
    let thing = cube(6.0, 0.5, 6.0, 7, Layer::Thing);
    let polys = draw(&[thing, rug, floor], &cam, (800.0, 600.0));
    assert_eq!(polys.last().and_then(|p| p.owner), Some(7));
    assert!(polys.iter().take_while(|p| p.owner.is_none()).count() >= 2, "floor and rug come first");
}

#[test]
fn a_decal_is_painted_in_its_rank_and_a_translucent_one_keeps_what_is_under_it() {
    let cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let quad = |x: f32, rank: i16, alpha: f32| {
        let mut p = part_of(geom::slab(&[(x, 3.0), (x + 4.0, 3.0), (x + 4.0, 7.0), (x, 7.0)], 0.0, 0.0), Rgb(rank as f32 / 10.0, 0.0, 0.0), None, Layer::Decal);
        p.rank = rank;
        p.alpha = alpha;
        p
    };
    let polys = draw(&[quad(3.0, 5, 0.3), quad(2.0, 1, 1.0)], &cam, (800.0, 600.0));
    let first = polys.first().unwrap();
    assert!(first.alpha > 0.9, "the opaque rug is painted before the shadow over it");
    assert!((polys.last().unwrap().alpha - 0.3).abs() < 1e-6);
}

#[test]
fn a_click_picks_what_is_on_top() {
    let square = |o: f32| vec![(o, o), (o + 10.0, o), (o + 10.0, o + 10.0), (o, o + 10.0)];
    assert!(contains(&square(0.0), (5.0, 5.0)));
    assert!(!contains(&square(0.0), (15.0, 5.0)));
    let poly = |o: f32, owner, alpha| Poly { pts: square(o), color: Rgb(0.0, 0.0, 0.0), alpha, owner };
    let polys = vec![poly(0.0, None, 1.0), poly(0.0, Some(1), 1.0), poly(2.0, Some(2), 1.0)];
    let one = |p: &[Poly], at| pick(std::iter::once(p), at);
    assert_eq!(one(&polys, (5.0, 5.0)), Some(2));
    assert_eq!(one(&polys, (1.0, 1.0)), Some(1));
    assert_eq!(one(&polys, (50.0, 50.0)), None);
    // Chunks are looked through from the last painted to the first.
    assert_eq!(pick([&polys[..2], &polys[2..]].into_iter(), (5.0, 5.0)), Some(2));
    assert_eq!(pick([&polys[2..], &polys[..2]].into_iter(), (5.0, 5.0)), Some(1));
    // Something opaque that belongs to nobody, painted over a desk, hides it.
    assert_eq!(one(&[poly(0.0, Some(1), 1.0), poly(0.0, None, 1.0)], (5.0, 5.0)), None);
    // A shadow or a patch of light over a desk does not.
    assert_eq!(one(&[poly(0.0, Some(1), 1.0), poly(0.0, None, 0.2)], (5.0, 5.0)), Some(1));
}

#[test]
fn every_seat_has_its_own_place_inside_the_floor() {
    let plan = plan(&two_zones());
    assert_eq!(plan.seats.len(), 4);
    for (i, a) in plan.seats.iter().enumerate() {
        assert!(a.at.x > plan.min.0 && a.at.x < plan.max.0 && a.at.z > plan.min.1 && a.at.z < plan.max.1, "{}", a.pane);
        for b in &plan.seats[i + 1..] {
            let apart = (a.at.x - b.at.x).abs() >= SPACING_X - 0.01 || (a.at.z - b.at.z).abs() >= SPACING_Z - 0.01;
            assert!(apart, "{} and {} are on top of each other", a.pane, b.pane);
        }
    }
    for s in &plan.seats {
        let z = &plan.zones[s.zone];
        assert!(s.at.x >= z.min.0 && s.at.x <= z.max.0 && s.at.z >= z.min.1 && s.at.z <= z.max.1);
    }
}

#[test]
fn many_areas_wrap_to_a_new_row() {
    let zones: Vec<ZoneInput> = (0..6)
        .map(|i| ZoneInput { name: format!("z{i}"), seats: (0..3).map(|j| seat(&format!("{i}{j}"), Mood::Idle)).collect() })
        .collect();
    let plan = plan(&zones);
    assert!(plan.max.0 - plan.min.0 < ROW_LIMIT + 2.0 * MARGIN + 1.0, "the room is {} wide", plan.max.0);
    assert!(plan.zones.iter().any(|z| z.min.1 > 0.0));
    for (i, a) in plan.zones.iter().enumerate() {
        for b in &plan.zones[i + 1..] {
            let apart = a.max.0 <= b.min.0 || b.max.0 <= a.min.0 || a.max.1 <= b.min.1 || b.max.1 <= a.min.1;
            assert!(apart, "{} overlaps {}", a.name, b.name);
        }
    }
}

#[test]
fn an_empty_office_is_still_a_room() {
    let plan = plan(&[]);
    assert!(plan.seats.is_empty());
    assert!(plan.max.0 > plan.min.0 && plan.max.1 > plan.min.1);
    let cam = Camera::fit(plan.min, plan.max);
    assert!(!draw(&build(&plan, &OfficeStyle::default(), &cam, 0.0), &cam, (800.0, 600.0)).is_empty());
}

fn seat_parts(plan: &Plan, style: &OfficeStyle, cam: &Camera, t: f32) -> usize {
    build(plan, style, cam, t).iter().filter(|p| p.owner == Some(0)).count()
}

#[test]
fn someone_at_work_adds_a_person_and_an_empty_chair_does_not() {
    let cam = Camera::fit((0.0, 0.0), (10.0, 10.0));
    let style = OfficeStyle::default();
    let empty = seat_parts(&one(Mood::Empty), &style, &cam, 1.0);
    for mood in [Mood::Working, Mood::Idle, Mood::Alert] {
        assert!(seat_parts(&one(mood), &style, &cam, 1.0) > empty + 20, "{mood:?}");
    }
}

fn digest(parts: &[Part]) -> f32 {
    parts.iter().filter(|p| p.owner == Some(0)).flat_map(|p| p.faces.iter()).flat_map(|f| f.pts.iter()).map(|p| p.x + 2.0 * p.y + 3.0 * p.z).sum()
}

#[test]
fn the_work_moves_the_scene_and_waiting_is_calm() {
    let (working, idle) = (one(Mood::Working), one(Mood::Idle));
    let cam = Camera::fit(working.min, working.max);
    let style = OfficeStyle::default();
    assert!((digest(&build(&working, &style, &cam, 0.0)) - digest(&build(&working, &style, &cam, 0.17))).abs() > 1e-3);
    // Someone waiting only breathes, and the same instant is the same picture.
    assert_eq!(digest(&build(&idle, &style, &cam, 0.5)), digest(&build(&idle, &style, &cam, 0.5)));
}

#[test]
fn walls_are_only_where_they_do_not_hide_the_desks() {
    let plan = plan(&two_zones());
    let mut cam = Camera::fit(plan.min, plan.max);
    let style = OfficeStyle::default();
    let walls = |cam: &Camera| build(&plan, &style, cam, 0.0).iter().filter(|p| p.layer == Layer::Wall).count();
    cam.yaw = 0.0;
    let front = walls(&cam);
    cam.yaw = 0.7;
    let corner = walls(&cam);
    assert!(front > 0 && corner > front, "from the front one wall ({front} parts), from a corner two ({corner})");
    // And from anywhere, never more than two of them.
    for k in 0..16 {
        cam.yaw = 0.05 + k as f32 * PI / 8.0;
        assert!(walls(&cam) < front * 3, "yaw {}", cam.yaw);
    }
}

#[test]
fn the_room_follows_the_style() {
    let plan = plan(&two_zones());
    let cam = Camera::fit(plan.min, plan.max);
    let count = |s: &OfficeStyle| build(&plan, s, &cam, 0.0).len();
    let mut style = OfficeStyle::default();
    let full = count(&style);
    style.plants = false;
    assert!(count(&style) < full, "no plants, fewer things");
    style.windows = false;
    let bare = count(&style);
    assert!(bare < full);
    style.theme = OfficeTheme::Studio;
    assert_ne!(count(&style), bare, "another floor, another room");
}

#[test]
fn every_seat_is_in_the_scene_and_can_be_clicked() {
    let plan = plan(&two_zones());
    let cam = Camera::fit(plan.min, plan.max);
    let parts = build(&plan, &OfficeStyle::default(), &cam, 0.3);
    let polys = draw(&parts, &cam, (1200.0, 800.0));
    for i in 0..plan.seats.len() {
        assert!(parts.iter().any(|p| p.owner == Some(i)), "seat {i} has nothing in the scene");
        assert!(polys.iter().any(|p| p.owner == Some(i)), "seat {i} cannot be seen");
    }
}

#[test]
fn a_busy_room_stays_within_what_can_be_painted_every_frame() {
    let zones: Vec<ZoneInput> = (0..3)
        .map(|i| ZoneInput { name: format!("z{i}"), seats: (0..3).map(|j| seat(&format!("{i}{j}"), if j == 0 { Mood::Working } else { Mood::Idle })).collect() })
        .collect();
    let plan = plan(&zones);
    let mut cam = Camera::fit(plan.min, plan.max);
    let style = OfficeStyle::default();
    let drawn = |cam: &Camera| draw(&build(&plan, &style, cam, 0.0), cam, (1200.0, 800.0)).len();
    let far = drawn(&cam);
    assert!(far < 4500, "{far} polygons from far away");
    cam.distance = 10.0;
    let near = drawn(&cam);
    assert!(near < 7000, "{near} polygons up close");
}

#[test]
fn far_away_things_are_cut_more_coarsely() {
    let (near, mid, far) = (scene::detail_for(8.0), scene::detail_for(15.0), scene::detail_for(30.0));
    assert!(near.sides > mid.sides && mid.sides > far.sides);
    assert!(near.rings >= mid.rings && mid.rings >= far.rings);
}

#[test]
fn a_look_is_the_same_every_time_and_an_agent_has_its_color() {
    assert_eq!(default_look(None, "p1"), default_look(None, "p1"));
    assert_eq!(default_look(Some(Agent::Claude), "p1").shirt, 0);
    assert_eq!(default_look(Some(Agent::Claude), "p1").hat, Hat::Antenna);
    assert_eq!(default_look(None, "p1").hat, Hat::None);
    let l = default_look(None, "anything");
    assert!((l.hair as usize) < HAIRS.len() && (l.skin as usize) < SKINS.len() && (l.shirt as usize) < SHIRTS.len());
    assert!((l.style as usize) < HAIR_STYLES.len());
    assert!(scene::agent_color(Some(Agent::Claude)).is_some() && scene::agent_color(None).is_none());
}

#[test]
fn what_the_user_chose_wins_and_every_choice_changes_the_picture() {
    let plan = one(Mood::Idle);
    let cam = Camera::fit(plan.min, plan.max);
    let base_look = Look { shirt: 5, hair: 1, skin: 2, hat: Hat::None, style: 0, glasses: false };
    let with = |look: Look| {
        let mut style = OfficeStyle::default();
        style.looks.insert("a".into(), look);
        build(&plan, &style, &cam, 0.0)
    };
    let plain = digest(&with(base_look));
    for look in [
        Look { hat: Hat::Crown, ..base_look },
        Look { hat: Hat::Cap, ..base_look },
        Look { hat: Hat::Beanie, ..base_look },
        Look { hat: Hat::Headphones, ..base_look },
        Look { hat: Hat::Antenna, ..base_look },
        Look { style: 1, ..base_look },
        Look { style: 3, ..base_look },
        Look { style: 4, ..base_look },
        Look { glasses: true, ..base_look },
    ] {
        assert_ne!(digest(&with(look)), plain, "{look:?} looks like the plain one");
    }
    // A shirt of the palette is in the picture.
    assert!(with(base_look).iter().any(|p| p.color == SHIRTS[5]));
}

/// Draws the office to pictures with the same polygons the window paints. With
/// `SDTERM_OFFICE_PNG=/some/folder` it writes them there to be looked at.
#[test]
fn the_office_can_be_seen() {
    use resvg::tiny_skia::{Color, FillRule, Paint, PathBuilder, Pixmap, Transform};
    let seat = |p: &str, agent: Option<Agent>, mood| SeatInput { pane: p.into(), label: p.into(), agent, program: agent.map(|a| a.label().into()), mood };
    let zones = vec![
        ZoneInput { name: "api".into(), seats: vec![seat("claude", Some(Agent::Claude), Mood::Working), seat("codex", Some(Agent::Codex), Mood::Idle), seat("shell", None, Mood::Empty)] },
        ZoneInput { name: "web".into(), seats: vec![seat("gemini", Some(Agent::Gemini), Mood::Alert), seat("server", None, Mood::Working)] },
    ];
    let (w, h) = (1280u32, 800u32);
    let mut style = OfficeStyle::default();
    let plan = furnished(&zones, &style, (w as f32, h as f32));
    style.looks.insert("server".into(), Look { shirt: 7, hair: 0, skin: 3, hat: Hat::Headphones, style: 1, glasses: true });
    let views: [(&str, OfficeTheme, f32, f32, f32); 10] = [
        ("loft", OfficeTheme::Loft, DEFAULT_YAW, DEFAULT_PITCH, 1.0),
        ("night", OfficeTheme::Night, 2.4, 0.6, 1.0),
        ("studio", OfficeTheme::Studio, -0.5, 0.74, 1.0),
        ("garden", OfficeTheme::Garden, 0.62, 0.74, 1.0),
        ("close", OfficeTheme::Loft, 0.35, 0.5, 0.42),
        ("closer", OfficeTheme::Loft, -0.35, 0.42, 0.3),
        ("face", OfficeTheme::Loft, 0.2, 0.3, 0.1),
        ("lounge", OfficeTheme::Loft, -0.9, 0.62, 0.5),
        ("games", OfficeTheme::Studio, 0.9, 0.62, 0.5),
        ("meeting", OfficeTheme::Garden, 0.2, 0.62, 0.5),
    ];
    for (name, theme, yaw, pitch, zoom) in views {
        style.theme = theme;
        let mut cam = Camera::fit(plan.content_min, plan.content_max);
        cam.fit_to(plan.content_min, plan.content_max, (w as f32, h as f32));
        cam.yaw = yaw;
        cam.pitch = pitch;
        if !matches!(name, "lounge" | "games" | "meeting") {
            cam.zoom(zoom);
        }
        if name == "lounge" || name == "games" || name == "meeting" {
            let a = plan.areas.iter().find(|a| match name { "lounge" => a.kind == AreaKind::Lounge, "games" => a.kind == AreaKind::Games, _ => a.kind == AreaKind::Meeting }).unwrap();
            cam.target = v3((a.min.0 + a.max.0) / 2.0, 0.5, (a.min.1 + a.max.1) / 2.0);
            cam.distance = 9.5;
        } else if zoom < 0.2 {
            // A face, from the front.
            cam.yaw = 0.25;
            cam.pitch = 0.12;
            cam.target = plan.seats[1].at.add(v3(0.0, 1.35, -0.3));
        } else if zoom < 0.9 {
            cam.target = plan.seats[0].at.add(v3(1.2, 0.9, 0.3));
        }
        let mut polys = Vec::new();
        for id in chunk_order(&plan, &style, &cam) {
            polys.extend(draw(&build_chunk(&plan, &style, &cam, 0.4, id).parts, &cam, (w as f32, h as f32)));
        }
        let mut pix = Pixmap::new(w, h).unwrap();
        let back = backdrop(style.theme);
        let back8 = ((back.0 * 255.0) as u8, (back.1 * 255.0) as u8, (back.2 * 255.0) as u8);
        pix.fill(Color::from_rgba8(back8.0, back8.1, back8.2, 255));
        for poly in &polys {
            let mut pb = PathBuilder::new();
            pb.move_to(poly.pts[0].0, poly.pts[0].1);
            for p in &poly.pts[1..] {
                pb.line_to(p.0, p.1);
            }
            pb.close();
            let mut paint = Paint::default();
            paint.set_color_rgba8((poly.color.0 * 255.0) as u8, (poly.color.1 * 255.0) as u8, (poly.color.2 * 255.0) as u8, (poly.alpha * 255.0) as u8);
            paint.anti_alias = true;
            if let Some(path) = pb.finish() {
                pix.fill_path(&path, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        let painted = pix.pixels().iter().filter(|p| (p.red(), p.green(), p.blue()) != back8).count();
        assert!(painted > (w * h) as usize / 2, "{name}: only {painted} of {} pixels are room", w * h);
        if let Some(dir) = std::env::var_os("SDTERM_OFFICE_PNG") {
            pix.save_png(std::path::Path::new(&dir).join(format!("office-{name}.png"))).unwrap();
        }
    }
}

/// How long a frame takes to make. Run with `cargo test --release frame_cost -- --nocapture`.
#[test]
fn frame_cost() {
    let seat = |p: &str, mood| SeatInput { pane: p.into(), label: p.into(), agent: Some(Agent::Claude), program: Some("claude".into()), mood };
    let zones = vec![
        ZoneInput { name: "api".into(), seats: vec![seat("a", Mood::Working), seat("b", Mood::Idle), seat("c", Mood::Empty)] },
        ZoneInput { name: "web".into(), seats: vec![seat("d", Mood::Working), seat("e", Mood::Idle)] },
    ];
    let plan = plan(&zones);
    let mut cam = Camera::fit(plan.min, plan.max);
    cam.fit_to(plan.min, plan.max, (1000.0, 760.0));
    let style = OfficeStyle::default();
    let n = 20;
    let (mut t_build, mut t_draw, mut faces, mut polys_n, mut parts_n) = (0.0, 0.0, 0, 0, 0);
    for i in 0..n {
        let t0 = std::time::Instant::now();
        let parts = build(&plan, &style, &cam, i as f32 * 0.05);
        let t1 = std::time::Instant::now();
        let polys = draw(&parts, &cam, (1000.0, 760.0));
        let t2 = std::time::Instant::now();
        t_build += (t1 - t0).as_secs_f64() * 1000.0;
        t_draw += (t2 - t1).as_secs_f64() * 1000.0;
        faces = parts.iter().map(|p| p.faces.len()).sum();
        polys_n = polys.len();
        parts_n = parts.len();
    }
    println!("parts {parts_n}, faces {faces}, painted polygons {polys_n}; build {:.2} ms, draw {:.2} ms per frame", t_build / n as f64, t_draw / n as f64);
}

fn furnished(zones: &[ZoneInput], style: &OfficeStyle, viewport: (f32, f32)) -> Plan {
    let mut p = plan(zones);
    let extra = cover_margin(&p, style, viewport);
    furnish(&mut p, style, extra);
    p
}

#[test]
fn the_areas_sit_beside_the_desks_inside_the_room_and_follow_the_style() {
    let zones = two_zones();
    let style = OfficeStyle::default();
    let p = furnished(&zones, &style, (1280.0, 800.0));
    assert_eq!(p.areas.len(), 3);
    for a in &p.areas {
        assert!(a.min.0 >= p.min.0 - 1e-3 && a.max.0 <= p.max.0 + 1e-3 && a.min.1 >= p.min.1 - 1e-3 && a.max.1 <= p.max.1 + 1e-3, "{:?} is outside the room", a.kind);
        let (cmin, cmax) = (p.content_min, p.content_max);
        let apart = a.max.0 <= cmin.0 || a.min.0 >= cmax.0 || a.max.1 <= cmin.1 || a.min.1 >= cmax.1;
        assert!(apart, "{:?} is on top of the desks", a.kind);
    }
    for (i, a) in p.areas.iter().enumerate() {
        for b in &p.areas[i + 1..] {
            let apart = a.max.0 <= b.min.0 || b.max.0 <= a.min.0 || a.max.1 <= b.min.1 || b.max.1 <= a.min.1;
            assert!(apart, "{:?} overlaps {:?}", a.kind, b.kind);
        }
    }
    let mut none = OfficeStyle::default();
    (none.lounge, none.games, none.meeting) = (false, false, false);
    let bare = furnished(&zones, &none, (1280.0, 800.0));
    assert!(bare.areas.is_empty());
    assert!(bare.max.0 - bare.min.0 < p.max.0 - p.min.0, "no areas, a smaller room");
    // And the scene has more in it with them.
    let cam = Camera::fit(p.content_min, p.content_max);
    assert!(build(&p, &style, &cam, 0.0).len() > build(&bare, &none, &cam, 0.0).len());
}

#[test]
fn no_view_ever_looks_past_the_floor() {
    let style = OfficeStyle::default();
    for viewport in [(1280.0, 800.0), (2560.0, 900.0), (600.0, 900.0)] {
        let p = furnished(&two_zones(), &style, viewport);
        let extra = p.min.0 - (p.content_min.0 - AREA_DEPTH);
        assert!(extra.abs() <= MAX_MARGIN + 1e-3, "{viewport:?}: {extra} meters of margin is more than the most");
        let mut base = Camera::fit(p.content_min, p.content_max);
        base.fit_to(p.content_min, p.content_max, viewport);
        let (right, up, forward) = (base.basis().0, base.basis().1, base.basis().2);
        let _ = (right, up, forward);
        for k in 0..8 {
            for pitch in [base.min_pitch, DEFAULT_PITCH.max(base.min_pitch), 1.3] {
                let mut cam = base;
                cam.yaw = k as f32 * PI / 4.0 + 0.1;
                cam.pitch = pitch;
                cam.distance = base.max_distance;
                // Every ray through the window points at the floor: there is no horizon to see.
                let (r, u, f) = cam.basis();
                let scale = viewport.1 / 2.0 / (cam.fov / 2.0).tan();
                for (px, py) in [(0.0, 0.0), (viewport.0, 0.0), (0.0, viewport.1), (viewport.0, viewport.1), (viewport.0 / 2.0, 0.0)] {
                    let dir = f.add(r.scale((px - viewport.0 / 2.0) / scale)).add(u.scale(-(py - viewport.1 / 2.0) / scale));
                    assert!(dir.y < -0.01, "{viewport:?}: a ray at the top of the window sees the horizon (yaw {}, pitch {pitch})", cam.yaw);
                }
            }
        }
        // And under the room there is floor as far as the eye can see, so that a ray that leaves the
        // room lands on more floor, not on nothing.
        let cam = base;
        let room = build_chunk(&p, &style, &cam, 0.0, ChunkId::Room);
        let widest = room.parts.iter().filter(|part| part.layer == Layer::Floor).flat_map(|part| part.faces.iter()).flat_map(|f| f.pts.iter()).map(|pt| pt.x.abs().max(pt.z.abs())).fold(0.0, f32::max);
        assert!(widest > 500.0, "{viewport:?}: the floor ends {widest} meters out");
    }
}

#[test]
fn zooming_out_stops_where_the_room_would_stop_filling_the_window() {
    let p = plan(&two_zones());
    let mut cam = Camera::fit(p.content_min, p.content_max);
    cam.fit_to(p.content_min, p.content_max, (1280.0, 800.0));
    let limit = cam.max_distance;
    assert!(limit > cam.distance);
    cam.zoom(100.0);
    assert!((cam.distance - limit).abs() < 1e-3);
    cam.zoom(1e-6);
    assert!(cam.distance >= 3.0);
}

#[test]
fn panning_slides_the_view_and_stays_over_the_room() {
    let p = plan(&two_zones());
    let mut cam = Camera::fit(p.content_min, p.content_max);
    let before = cam.target;
    cam.pan(120.0, 0.0, (p.min, p.max));
    assert!((cam.target.x - before.x).abs() + (cam.target.z - before.z).abs() > 0.1);
    for _ in 0..200 {
        cam.pan(500.0, -500.0, (p.min, p.max));
    }
    assert!(cam.target.x >= p.min.0 && cam.target.x <= p.max.0 && cam.target.z >= p.min.1 && cam.target.z <= p.max.1);
    assert!((cam.target.y - before.y).abs() < 1e-6, "panning never lifts the view");
}

#[test]
fn chunks_are_ordered_far_to_near_with_the_room_first_and_only_work_moves() {
    let p = plan(&two_zones());
    let style = OfficeStyle::default();
    let cam = Camera::fit(p.content_min, p.content_max);
    let order = chunk_order(&p, &style, &cam);
    assert_eq!(order[0], ChunkId::Room);
    assert_eq!(order.len(), chunk_ids(&p, &style).len());
    let eye = cam.eye();
    let forward = cam.target.sub(eye).unit();
    let depth = |id: &ChunkId| match id {
        ChunkId::Station(i) => p.seats[*i].at.sub(eye).dot(forward),
        _ => f32::MAX,
    };
    let stations: Vec<f32> = order.iter().filter(|c| matches!(c, ChunkId::Station(_))).map(depth).collect();
    assert!(stations.windows(2).all(|w| w[0] >= w[1]), "stations come far to near: {stations:?}");
    // Seats a (working) and d (calling) move; b, c do not.
    let moving: Vec<usize> = (0..p.seats.len()).filter(|i| is_dynamic(&p, ChunkId::Station(*i))).collect();
    assert_eq!(moving, vec![0, 3]);
    assert!(!is_dynamic(&p, ChunkId::Room) && !is_dynamic(&p, ChunkId::Plant(0)));
    // Building them one by one is the same as building them all.
    let one_by_one: usize = order.iter().map(|id| build_chunk(&p, &style, &cam, 0.3, *id).parts.len()).sum();
    assert_eq!(one_by_one, build(&p, &style, &cam, 0.3).len());
}

#[test]
fn a_station_that_does_not_move_is_the_same_picture_each_time() {
    let p = plan(&two_zones());
    let style = OfficeStyle::default();
    let cam = Camera::fit(p.content_min, p.content_max);
    let calm = ChunkId::Station(2); // idle
    let digest = |t: f32| digest_chunk(&build_chunk(&p, &style, &cam, t, calm));
    assert_eq!(digest(0.0), digest(1.7));
    let busy = ChunkId::Station(0);
    assert_ne!(digest_chunk(&build_chunk(&p, &style, &cam, 0.0, busy)), digest_chunk(&build_chunk(&p, &style, &cam, 0.17, busy)));
}

fn digest_chunk(c: &scene::Chunk) -> f32 {
    c.parts.iter().flat_map(|p| p.faces.iter()).flat_map(|f| f.pts.iter()).map(|p| p.x + 2.0 * p.y + 3.0 * p.z).sum()
}

#[test]
fn a_wide_window_may_not_look_too_low() {
    let p = plan(&two_zones());
    let min_pitch = |viewport: (f32, f32)| {
        let mut cam = Camera::fit(p.content_min, p.content_max);
        cam.fit_to(p.content_min, p.content_max, viewport);
        cam.min_pitch
    };
    let (normal, wide) = (min_pitch((1280.0, 800.0)), min_pitch((2560.0, 900.0)));
    assert!(wide >= normal, "a wider window needs the camera higher: {normal} against {wide}");
    assert!(normal >= MIN_PITCH && wide < MAX_PITCH);
}

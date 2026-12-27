//! Builds what only the grand rotunda at the root of the filesystem has
//! (see `layout::Grand`; the rest of it is a round room's, see
//! `rotunda.rs`):
//!
//! * the dome, a steep one, coffered: rings of sunk panels between ribs,
//!   smaller towards the top, each with a gilt rosette in it, over a
//!   cornice, closed at the top by a gilt boss;
//! * with several floors, the arcades the galleries stand on: columns
//!   round the open middle of every floor, with arches from one to the
//!   next, the highest of which carry the dome;
//! * the grand staircases: two broad flights from the edge of the first
//!   gallery down towards the middle of the room, one from the east and
//!   one from the west;
//! * the fountain in the middle: a basin, two bowls one above the other
//!   on a stem, and water falling from each to the next;
//! * its lamps: lanterns on brackets round the open middle, and a ring of
//!   them hanging from the top of the dome.
//!
//! All of it is part of the room's own meshes but the drops of water,
//! which are entities of their own, since they move.

use std::f32::consts::{PI, TAU};

use super::*;

/// Coffers round the dome in each ring, and the angles up the dome (from
/// its foot, as seen from the middle of its base) at which the rings of
/// them start and end: they get lower as they get narrower.
const COFFERS: usize = 32;
const COFFER_RINGS: [f32; 7] = [0.09, 0.28, 0.47, 0.655, 0.83, 0.995, 1.15];
/// The angle at which the gilt boss at the top of the dome starts.
const BOSS_AT: f32 = 1.5;
/// How much of a coffer's width and height, on each side, is rib, and how
/// much is the slope down to its sunk panel; how deep that is sunk, for
/// the coffer's width.
const COFFER_RIB: f32 = 0.13;
const COFFER_SLOPE: f32 = 0.3;
const COFFER_DEPTH: f32 = 0.22;

/// Pieces round what is round: the fountain's parts, the cornice.
const ROUND_SIDES: usize = 32;
/// Thickness of the wall over the arches of an arcade, and how much of it
/// there is over the top of an arch.
const ARCADE_T: f32 = 0.4;
const ARCH_CROWN: f32 = 0.3;
/// The most an arch of an arcade rises from where it springs.
const ARCH_RISE: f32 = 1.5;
/// Flat pieces an arch of an arcade is made of.
const ARCH_PIECES: usize = 12;
/// Radius of a column's shaft, and the sides it has.
const SHAFT_R: f32 = 0.2;
const SHAFT_SIDES: usize = 12;

/// Steps of a flight of the grand staircases.
const GRAND_STEPS: usize = 24;
/// How far in from the side of a flight its balustrade is.
const BALUSTRADE_INSET: f32 = 0.12;

/// How the water falls: faster than it would, slowed down, looks.
const GRAVITY: f32 = 6.0;

/// The point on the dome's inside at `bearing`, the angle `up` it from its
/// foot, and which way the dome faces there (inwards).
fn dome_at(round: &Round, floors: usize, bearing: f32, up: f32) -> (Vec3, Vec3) {
    let (radius, height) = (round.dome_radius(floors), round.dome);
    let (sin, cos) = up.sin_cos();
    let out = bearing_dir(bearing);
    let at = round.centre + out * (radius * cos) + Vec3::Y * (room_height(floors) + height * sin);
    (at, -(out * (cos * height) + Vec3::Y * (sin * radius)).normalize())
}

/// A face of four corners, each facing its own way.
fn smooth(b: &mut Builder, mat: &Mat, face: [(Vec3, Vec3); 4]) {
    b.quads.push((Quad { corners: face.map(|(at, _)| at), normals: face.map(|(_, n)| n) }, mat.clone()));
}

/// A flat face of four corners that is seen from the side `towards` is on.
fn flat(b: &mut Builder, mat: &Mat, corners: [Vec3; 4], towards: Vec3) {
    let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]).normalize_or_zero();
    b.quad(mat, corners, if normal.dot(towards) < 0.0 { -normal } else { normal });
}

/// What turning `profile` about the upright line through `centre` sweeps
/// out: the profile is points (how far out, how high), and the face
/// between two of them is seen from its right as one goes along them (so
/// up the outside of a thing, inwards over its top, down its inside).
fn lathe(b: &mut Builder, mat: &Mat, centre: Vec3, profile: &[(f32, f32)], sides: usize) {
    for pair in profile.windows(2) {
        let ((r0, y0), (r1, y1)) = (pair[0], pair[1]);
        let n = Vec2::new(y1 - y0, r0 - r1).normalize_or_zero();
        for i in 0..sides {
            let (from, to) = (i as f32 * TAU / sides as f32, (i + 1) as f32 * TAU / sides as f32);
            let corner = |bearing: f32, r: f32, y: f32| {
                let out = bearing_dir(bearing);
                (centre + out * r + Vec3::Y * y, out * n.x + Vec3::Y * n.y)
            };
            smooth(b, mat, [corner(from, r0, y0), corner(to, r0, y0), corner(to, r1, y1), corner(from, r1, y1)]);
        }
    }
}

/// The dome, with its cornice and its boss, and the ceiling over the
/// highest gallery, between the wall and the arcade the dome stands on.
pub(super) fn dome(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize) {
    let top = room_height(floors);
    let radius = round.dome_radius(floors);
    let centre = round.centre;
    let (plaster, coffer, umber, gilt) = (&assets.plaster, &assets.coffer, &assets.umber, &assets.gilt);
    let step = TAU / COFFERS as f32;
    let at = |bearing: f32, up: f32| dome_at(round, floors, bearing, up);

    // The plain bands: under the coffers, and from them to the top.
    let last = COFFER_RINGS[COFFER_RINGS.len() - 1];
    for (from, to) in [(0.0, COFFER_RINGS[0]), (last, (last + BOSS_AT) / 2.0), ((last + BOSS_AT) / 2.0, BOSS_AT)] {
        for i in 0..COFFERS {
            let (b0, b1) = (i as f32 * step, (i + 1) as f32 * step);
            smooth(b, plaster, [at(b0, from), at(b1, from), at(b1, to), at(b0, to)]);
        }
    }
    // The coffers, ring by ring.
    for ring in COFFER_RINGS.windows(2) {
        let (u0, u1) = (ring[0], ring[1]);
        for i in 0..COFFERS {
            let (b0, b1) = (i as f32 * step, (i + 1) as f32 * step);
            // A point of the coffer: `x` and `y` from 0 to 1 across and up
            // it, sunk by `depth`.
            let point = |x: f32, y: f32, depth: f32| {
                let (p, n) = at(b0 + (b1 - b0) * x, u0 + (u1 - u0) * y);
                (p - n * depth, n)
            };
            // Its four corners, `inset` in from its edges.
            let corners = |inset: f32, depth: f32| {
                [(inset, inset), (1.0 - inset, inset), (1.0 - inset, 1.0 - inset), (inset, 1.0 - inset)]
                    .map(|(x, y)| point(x, y, depth))
            };
            let width = point(0.0, 0.5, 0.0).0.distance(point(1.0, 0.5, 0.0).0);
            let depth = COFFER_DEPTH * width;
            let (edge, mouth, panel) = (corners(0.0, 0.0), corners(COFFER_RIB, 0.0), corners(COFFER_SLOPE, depth));
            let middle = point(0.5, 0.5, 0.0);
            for side in 0..4 {
                let next = (side + 1) % 4;
                // The rib, and the slope from it down to the panel.
                smooth(b, plaster, [edge[side], edge[next], mouth[next], mouth[side]]);
                flat(b, coffer, [mouth[side].0, mouth[next].0, panel[next].0, panel[side].0], middle.1);
            }
            smooth(b, umber, panel);
            // The rosette: a low gilt point on the panel.
            let (rose, tip) = (corners(0.39, depth * 0.96), point(0.5, 0.5, depth * 0.5).0);
            for side in 0..4 {
                let next = (side + 1) % 4;
                flat(b, &assets.rosette, [rose[side].0, rose[next].0, tip, tip], middle.1);
            }
        }
    }
    // The boss that closes the top: gilt, with a knob the chains of the
    // lamps hang from.
    let (boss_r, boss_y) = (radius * BOSS_AT.cos(), top + round.dome * BOSS_AT.sin());
    let boss = [(0.0, boss_y - 0.45), (0.12, boss_y - 0.45), (0.2, boss_y - 0.3), (boss_r * 0.5, boss_y - 0.14), (boss_r, boss_y - 0.1), (boss_r + 0.1, boss_y)];
    lathe(b, &assets.rosette, centre, &boss, COFFERS);

    // The cornice the dome rises from: a moulding, a gilt band under it,
    // and a frieze.
    let r = radius;
    lathe(b, plaster, centre, &[(r - 0.04, top + 0.42), (r - 0.46, top + 0.34), (r - 0.46, top + 0.2), (r - 0.27, top + 0.12)], COFFERS);
    lathe(b, gilt, centre, &[(r - 0.27, top + 0.12), (r - 0.27, top + 0.02)], COFFERS);
    lathe(b, plaster, centre, &[(r - 0.27, top + 0.02), (r - 0.2, top - 0.02), (r - 0.2, top - 0.3), (r + 0.12, top - 0.3)], COFFERS);

    // Over the highest gallery, a flat ceiling.
    if radius < round.radius {
        let up = Vec3::Y * top;
        for f in &round.facets {
            let inner = |bearing: f32| centre + bearing_dir(bearing) * (radius + 0.1) + up;
            b.quad(&assets.ceiling, [inner(f.from), inner(f.to), round.corner(f.to) + up, round.corner(f.from) + up], Vec3::NEG_Y);
        }
    }
}

/// The arcades: on every floor, columns round the open middle and arches
/// between them, up to the gallery above or to the dome.
pub(super) fn arcades(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize) {
    let Some(grand) = round.grand.filter(|g| g.columns > 0 && floors > 1) else {
        return;
    };
    let (marble, wall) = (&assets.marble, &assets.wall);
    let ring = round.atrium() + COLUMN_INSET;
    let step = TAU / grand.columns as f32;
    // Between two columns: half the way from the middle of one to that of
    // the next, how far the middle of that way is from the middle of the
    // room, and half the width of the arch.
    let (half, mid) = (ring * (step / 2.0).sin(), ring * (step / 2.0).cos());
    let span = half - COLUMN_HALF + 0.04;
    let rise = span.min(ARCH_RISE);
    let t = ARCADE_T / 2.0;
    for level in 0..floors {
        let y0 = level as f32 * FLOOR_H;
        let y1 = if level + 1 < floors { y0 + FLOOR_H - SLAB_T } else { room_height(floors) };
        // Where the arches spring from.
        let spring = y1 - ARCH_CROWN - rise;
        for bearing in round.column_bearings() {
            // The column: a base, a round shaft, a capital, and the pier
            // over it that the arches on either side spring from.
            let frame = round.frame(bearing, ring);
            let (c, base, cap) = (COLUMN_HALF, 0.16, 0.14);
            b.block_in(frame, Vec3::new(-c, y0, -c), Vec3::new(c, y0 + base, c), marble, false);
            b.block_in(frame, Vec3::new(-c + 0.03, spring - cap, -c + 0.03), Vec3::new(c - 0.03, spring, c - 0.03), marble, false);
            b.block_in(frame, Vec3::new(-c, spring, -t - 0.002), Vec3::new(c, y1, t + 0.002), wall, false);
            b.solid_in(frame, Vec3::new(-c, y0, -c), Vec3::new(c, y1, c));
            for side in 0..SHAFT_SIDES {
                let corner = |i: usize, y: f32| {
                    let out = bearing_dir(i as f32 * TAU / SHAFT_SIDES as f32);
                    (frame.pos + out * SHAFT_R + Vec3::Y * y, out)
                };
                let (lo, hi) = (y0 + base, spring - cap);
                smooth(b, marble, [corner(side, lo), corner(side + 1, lo), corner(side + 1, hi), corner(side, hi)]);
            }

            // The arch from this column to the next: the wall over it, on
            // both faces, and its underside.
            let frame = round.frame(bearing + step / 2.0, mid);
            let curve = |i: usize| {
                let (sin, cos) = (i as f32 * PI / ARCH_PIECES as f32).sin_cos();
                Vec2::new(-span * cos, spring + rise * sin)
            };
            for i in 0..ARCH_PIECES {
                let (p, q) = (curve(i), curve(i + 1));
                for face in [-t, t] {
                    let corners = [(p.x, p.y), (q.x, q.y), (q.x, y1), (p.x, y1)].map(|(x, y)| frame.apply(Vec3::new(x, y, face)));
                    b.quad(wall, corners, frame.rotate(Vec3::Z * face.signum()));
                }
                let under = [(p, -t), (q, -t), (q, t), (p, t)].map(|(at, z)| frame.apply(Vec3::new(at.x, at.y, z)));
                let m = (p + q) / 2.0;
                let down = -Vec3::new(m.x / (span * span), (m.y - spring) / (rise * rise), 0.0).normalize_or_zero();
                b.quad(wall, under, frame.rotate(down));
            }
        }
    }
}

/// The grand staircases: each flight a block of marble steps with a
/// runner down the middle of it, between balustrades. Walking uses a
/// smooth ramp through the steps (see `RoomLayout::surfaces_local`).
pub(super) fn stairs(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize) {
    let Some(grand) = round.grand else { return };
    let (marble, gilt, carpet) = (&assets.marble, &assets.gilt, &assets.leather);
    let hw = grand.flight_w / 2.0;
    let (riser, tread) = (FLOOR_H / GRAND_STEPS as f32, GRAND_RUN / GRAND_STEPS as f32);
    for frame in round.grand_flights(floors) {
        for step in 0..GRAND_STEPS {
            // From the foot up. The last step is the edge of the gallery,
            // a hair under its floor, which reaches over it at the sides.
            let (z1, y) = (GRAND_RUN - step as f32 * tread, riser * (step + 1) as f32);
            let (z0, y) = (z1 - tread, if step + 1 == GRAND_STEPS { y - 0.004 } else { y });
            b.block_in(frame, Vec3::new(-hw, 0.0, z0), Vec3::new(hw, y, z1), marble, false);
            // The runner: on the tread and down the riser.
            let half = hw * 0.45;
            b.block_in(frame, Vec3::new(-half, y, z0), Vec3::new(half, y + 0.008, z1 + 0.008), carpet, false);
            b.block_in(frame, Vec3::new(-half, y - riser, z1), Vec3::new(half, y, z1 + 0.008), carpet, false);
            // A baluster on either side.
            let rail = riser * (step as f32 + 0.5) + RAIL_H;
            let z = (z0 + z1) / 2.0;
            for side in [-1.0, 1.0] {
                let x = side * (hw - BALUSTRADE_INSET);
                b.block_in(frame, Vec3::new(x - 0.045, y, z - 0.045), Vec3::new(x + 0.045, rail - 0.05, z + 0.045), marble, false);
            }
        }
        for side in [-1.0, 1.0] {
            let x = side * (hw - BALUSTRADE_INSET);
            // The handrail, and a newel at its foot with a gilt knob.
            let line = |f: f32| frame.apply(Vec3::new(x, FLOOR_H * f + RAIL_H, GRAND_RUN * (1.0 - f)));
            b.beam(marble, line(0.0), line(1.0), 0.12, 0.2);
            let (n, z) = (0.17, GRAND_RUN + 0.1);
            b.block_in(frame, Vec3::new(x - n, 0.0, z - n), Vec3::new(x + n, RAIL_H + 0.25, z + n), marble, true);
            b.block_in(frame, Vec3::new(x - 0.1, RAIL_H + 0.25, z - 0.1), Vec3::new(x + 0.1, RAIL_H + 0.43, z + 0.1), gilt, false);
            // Nothing can be walked through at the sides of the flight,
            // at any height.
            let (x0, x1) = (x.min(side * hw), x.max(side * hw));
            b.solid_in(frame, Vec3::new(x0 - 0.05, 0.0, 0.0), Vec3::new(x1 + 0.05, FLOOR_H + RAIL_H, GRAND_RUN));
        }
        // Nor into the back of it, from under the gallery.
        b.solid_in(frame, Vec3::new(-hw, 0.0, 0.0), Vec3::new(hw, FLOOR_H - 1.0, 0.15));
    }
}

/// Where the edge of the first gallery is open, for the grand staircases
/// to come up to it: stretches of bearings, in order.
pub(super) fn gallery_gaps(round: &Round, floors: usize) -> Vec<(f32, f32)> {
    let Some(grand) = round.grand.filter(|_| floors > 1) else {
        return Vec::new();
    };
    let half = (grand.flight_w / 2.0 / round.atrium()).asin();
    vec![(PI / 2.0 - half, PI / 2.0 + half), (1.5 * PI - half, 1.5 * PI + half)]
}

/// Heights of the water in the fountain's basin and in its two bowls, and
/// how far out the rims of the bowls are, where the water runs over.
const WATER: [f32; 3] = [0.5, 1.9, 2.76];
const BOWL_RIMS: [f32; 2] = [1.22, 0.66];
/// Height of the top of the fountain, which the water rises from.
const FOUNTAIN_TOP: f32 = 3.2;

/// The fountain, in the middle of the room.
pub(super) fn fountain(b: &mut Builder, assets: &Assets3d, round: &Round) {
    let (marble, water) = (&assets.marble, &assets.water);
    let c = round.centre;
    let r = FOUNTAIN_R;
    // A step round the basin, the basin's wall with its coping, and the
    // water in it.
    lathe(b, marble, c, &[(r + 0.4, 0.0), (r + 0.4, 0.1), (r - 0.02, 0.1)], ROUND_SIDES);
    lathe(b, marble, c, &[(r, 0.1), (r - 0.06, 0.54), (r + 0.04, 0.6), (r + 0.04, 0.68), (r - 0.34, 0.68), (r - 0.34, 0.3)], ROUND_SIDES);
    lathe(b, water, c, &[(r - 0.34, WATER[0]), (0.0, WATER[0])], ROUND_SIDES);
    // The foot and the stem, the great bowl, the stem above it, the small
    // bowl, and what the water rises from.
    let sides = ROUND_SIDES / 2;
    let stem = [(0.62, 0.3), (0.56, 0.72), (0.3, 0.84), (0.22, 1.5)];
    let great = [(0.22, 1.5), (1.14, 1.84), (1.2, 1.9), (1.2, 1.95), (1.1, 1.95), (0.2, 1.8)];
    let upper = [(0.17, 1.8), (0.13, 2.48)];
    let small = [(0.13, 2.48), (0.6, 2.72), (0.64, 2.77), (0.64, 2.81), (0.56, 2.81), (0.12, 2.7)];
    let finial = [(0.1, 2.7), (0.08, 3.02), (0.13, 3.08), (0.07, FOUNTAIN_TOP), (0.0, FOUNTAIN_TOP)];
    for profile in [&stem[..], &great, &upper, &small, &finial] {
        lathe(b, marble, c, profile, sides);
    }
    lathe(b, water, c, &[(1.12, WATER[1]), (0.0, WATER[1])], sides);
    lathe(b, water, c, &[(0.57, WATER[2]), (0.0, WATER[2])], sides);

    // It can't be walked into: boxes that together are as good as round.
    let reach = r + 0.1;
    let (hx, hz) = (reach * (PI / 8.0).cos(), reach * (PI / 8.0).sin());
    for turn in 0..4 {
        let frame = Place::turned(c, turn as f32 * PI / 4.0);
        b.solid_in(frame, Vec3::new(-hx, 0.0, -hz), Vec3::new(hx, 1.2, hz));
    }
}

/// A drop of the fountain's water: an entity of its own, which falls
/// again and again (see [`animate`]).
#[derive(Component, Clone, Copy)]
pub(super) struct Droplet {
    /// Where it starts (room space) and how fast it is going there.
    from: Vec3,
    speed: Vec3,
    /// How long it is on its way, and how far along it is when time
    /// starts, from 0 to 1.
    time: f32,
    phase: f32,
}

impl Droplet {
    /// One that leaves `from` at `speed` and falls to the height `to`.
    fn falling(from: Vec3, speed: Vec3, to: f32, phase: f32) -> Droplet {
        // When it is down there: up first, if that is the way it starts.
        let time = (speed.y + (speed.y * speed.y + 2.0 * GRAVITY * (from.y - to)).max(0.0).sqrt()) / GRAVITY;
        Droplet { from, speed, time, phase }
    }

    /// Where it is at `secs`, and which way it is going.
    fn at(&self, secs: f32) -> (Vec3, Vec3) {
        let t = (secs / self.time + self.phase).fract() * self.time;
        (self.from + self.speed * t - Vec3::Y * (GRAVITY * t * t / 2.0), self.speed - Vec3::Y * (GRAVITY * t))
    }
}

/// The drops of the fountain of a room that has one: a jet from the top
/// of it into the small bowl, and what runs over the rim of each bowl into
/// what is under it.
fn drops(round: &Round) -> Vec<Droplet> {
    let c = round.centre;
    let mut out = Vec::new();
    let mut streams = |count: usize, each: usize, drop: &dyn Fn(Vec3, f32) -> Droplet| {
        for stream in 0..count {
            let dir = bearing_dir((stream as f32 + 0.5) * TAU / count as f32);
            for i in 0..each {
                // Out of step with the streams beside it.
                out.push(drop(dir, (i as f32 + (stream * 7 % 5) as f32 * 0.2) / each as f32));
            }
        }
    };
    let top = c + Vec3::Y * FOUNTAIN_TOP;
    streams(6, 4, &|dir, phase| Droplet::falling(top, dir * 0.28 + Vec3::Y * 2.6, WATER[2], phase));
    streams(8, 3, &|dir, phase| {
        Droplet::falling(c + dir * BOWL_RIMS[1] + Vec3::Y * WATER[2], dir * 0.35, WATER[1], phase)
    });
    streams(16, 4, &|dir, phase| {
        Droplet::falling(c + dir * BOWL_RIMS[0] + Vec3::Y * WATER[1], dir * 0.45, WATER[0], phase)
    });
    out
}

/// Spawns the drops of the room's fountain, if it has one.
pub(super) fn spawn(commands: &mut Commands, assets: &Assets3d, l: &RoomLayout, meshes: Entity, slot: u32) {
    let Some(round) = l.round.as_ref().filter(|r| r.grand.is_some()) else {
        return;
    };
    commands.entity(meshes).with_children(|p| {
        for drop in drops(round) {
            p.spawn((
                Mesh3d(assets.puff.clone()),
                MeshMaterial3d(assets.spray.clone()),
                MeshTag::new(slot),
                Transform::from_translation(drop.from).with_scale(Vec3::ZERO),
                drop,
            ));
        }
    });
}

/// Moves the water of the fountains.
pub(super) fn animate(time: Res<Time>, mut drops: Query<(&Droplet, &mut Transform)>) {
    let secs = time.elapsed_secs();
    for (drop, mut tf) in &mut drops {
        let (at, going) = drop.at(secs);
        tf.translation = at;
        // Drawn out along its way, the more the faster it goes.
        tf.rotation = Quat::from_rotation_arc(Vec3::Y, going.normalize_or(Vec3::Y));
        tf.scale = Vec3::new(0.04, 0.1 + 0.05 * going.length(), 0.04);
    }
}

/// A lantern hanging at `at`, by a rod `rod` long.
fn lantern(b: &mut Builder, assets: &Assets3d, at: Vec3, rod: f32) {
    let (lamp, iron) = (&assets.lamp, &assets.iron);
    b.block(at + Vec3::new(-0.13, -0.02, -0.13), at + Vec3::new(0.13, 0.32, 0.13), lamp, false);
    for (y, half, thick) in [(-0.05, 0.16, 0.03), (0.32, 0.17, 0.04), (0.36, 0.09, 0.05)] {
        b.block(at + Vec3::new(-half, y, -half), at + Vec3::new(half, y + thick, half), iron, false);
    }
    b.block(at + Vec3::new(-0.015, 0.41, -0.015), at + Vec3::new(0.015, 0.41 + rod, 0.015), iron, false);
}

/// The lamps: lanterns on brackets round the open middle, under the edge
/// of a gallery (or round the wall, where there are no galleries), and a
/// ring of lanterns that hangs from the top of the dome over the fountain.
pub(super) fn lamps(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize) -> (RingLight, RingLight) {
    const MOST: usize = 16;
    let top = room_height(floors);
    let centre = round.centre;
    let columns = round.grand.map_or(0, |g| g.columns);
    let brackets = if floors > 1 && columns > 0 {
        // On every column, or every second or fourth, as many as the
        // shader goes through.
        let every = [1, 2, 4, 8].into_iter().find(|every| columns / every <= MOST).unwrap_or(16);
        RingLight {
            centre,
            count: columns / every,
            radius: round.atrium() - 0.5,
            height: (floors / 2).max(1) as f32 * FLOOR_H - 0.95,
            first: PI / columns as f32,
        }
    } else {
        let radius = round.radius - 0.75;
        RingLight { centre, count: ((TAU * radius / 6.0).round() as usize).clamp(4, MOST), radius, height: top - 0.75, first: 0.0 }
    };
    for i in 0..brackets.count {
        let at = brackets.at(i);
        lantern(b, assets, at, 0.12);
        // The bracket, from the pier over the column, or from the wall.
        let off = (at - centre).xz().length();
        let frame = round.frame(brackets.first + i as f32 * TAU / brackets.count as f32, off);
        let back = if columns > 0 { COLUMN_INSET + 0.5 - ARCADE_T / 2.0 } else { 0.78 };
        b.block_in(frame, Vec3::new(-0.025, at.y + 0.53, -back), Vec3::new(0.025, at.y + 0.59, 0.06), &assets.iron, false);
    }

    // The ring of lanterns: on an iron hoop, which hangs by chains from
    // the top of the dome.
    let crown = RingLight {
        centre,
        count: 12,
        radius: (FOUNTAIN_R + 1.4).max(0.3 * round.dome_radius(floors)),
        height: (top - 1.0).clamp(6.0, 9.5),
        first: PI / 12.0,
    };
    let hub = centre + Vec3::Y * (top + round.dome * BOSS_AT.sin() - 0.45);
    for i in 0..crown.count {
        let (at, next) = (crown.at(i), crown.at((i + 1) % crown.count));
        lantern(b, assets, at, 0.1);
        let lift = Vec3::Y * 0.52;
        b.beam(&assets.iron, at + lift, next + lift, 0.06, 0.06);
        if i % 3 == 0 {
            b.beam(&assets.iron, at + lift, hub, 0.03, 0.03);
        }
    }
    (brackets, crown)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A drop is back where it started when its time is up, having fallen
    /// to where it was sent.
    #[test]
    fn drops_fall_to_the_water() {
        for (speed, to) in [(Vec3::new(0.3, 2.6, 0.0), 2.7), (Vec3::new(0.4, 0.0, 0.1), 0.5)] {
            let drop = Droplet::falling(Vec3::new(1.0, 3.0, -2.0), speed, to, 0.0);
            assert!(drop.time > 0.0);
            let (start, _) = drop.at(0.0);
            assert!(start.abs_diff_eq(drop.from, 1e-3));
            let (end, going) = drop.at(drop.time * 0.9999);
            assert!((end.y - to).abs() < 0.02 && going.y < 0.0, "ends at {}", end.y);
        }
    }
}

//! Builds what only the round rooms of git repositories have (see
//! `layout::round_room`): the wall, a ring of flat stretches with the
//! doorways in it, the dome over it, the galleries and the curved stairs of
//! the upper floors, the lamps and the spotlights on the pile of commits,
//! and the statues of the authors. The grand rotunda at the root of the
//! filesystem is one of them too; what only that has is in `grand.rs`.

use std::f32::consts::TAU;

use super::*;

/// Rings of faces the dome is made of, from the wall up to its top.
const DOME_RINGS: usize = 8;
/// Longest stretch of a gallery's edge, of its railing and of the wall
/// beside the stairs that is still straight.
const ARC_STEP: f32 = 0.9;
/// How far inside the wall the lamps hang, where the room is large enough.
const LAMPS_FROM_WALL: f32 = 4.5;
/// Spacing of the lamps round their ring, and the most there are (the
/// shader goes through all of them).
const LAMP_PITCH: f32 = 9.0;
const MAX_RING_LIGHTS: usize = 16;
/// How far outside the pile's edge the spotlights hang, and how bright they
/// are where they are aimed.
const SPOTS_FROM_PILE: f32 = 3.0;
const SPOT_LIGHT: f32 = 9000.0;

/// The bearings from `from` to `to` in equal steps, none of them longer
/// than [`ARC_STEP`] at `radius`.
pub(super) fn arc(from: f32, to: f32, radius: f32) -> Vec<f32> {
    let steps = (((to - from) * radius / ARC_STEP).ceil() as usize).max(1);
    (0..=steps).map(|i| from + (to - from) * i as f32 / steps as f32).collect()
}

/// Height of the dome's inside above the floor, `r` from the room's
/// centre: part of a sphere that meets the top of the wall (at `top`).
fn dome_height(round: &Round, top: f32, r: f32) -> f32 {
    let sphere = (round.radius * round.radius + round.dome * round.dome) / (2.0 * round.dome);
    top + round.dome - sphere + (sphere * sphere - r * r).max(0.0).sqrt()
}

/// The shell of a round room and what hangs from it.
pub(super) fn shell(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, round: &Round, floors: usize) {
    let top = room_height(floors);
    let t = WALL_T;
    let (wall, trim, floor) = (assets.wall.clone(), assets.trim.clone(), assets.floor.clone());
    let centre = round.centre;
    let up = |y: f32| Vec3::Y * y;

    // Whether the facet has a doorway on `level`: the entrance is in the
    // last one.
    let last = round.facets.len() - 1;
    let door_at = |i: usize, level: usize| {
        let f = &round.facets[i];
        if !f.door || level >= floors {
            return false;
        }
        if i == last {
            return level == 0 && l.has_corridor();
        }
        let at = round.facet_frame(f).pos;
        l.doors.iter().any(|d| d.floor == level && (d.point - at).xz().length() < 0.01)
    };

    for (i, f) in round.facets.iter().enumerate() {
        let frame = round.facet_frame(f);
        let (half, _) = round.chord(f);
        // A hair longer than the facet, so no crack shows where two meet.
        let half = half + 0.004;
        let (c0, c1) = (round.corner(f.from), round.corner(f.to));

        // The floor: a wedge from the centre, and a strip under the wall,
        // which is the threshold of a doorway on the ground floor.
        b.quad(&floor, [centre, c0, c1, c1], Vec3::Y);
        b.block_in(frame, Vec3::new(-half, -0.1, -t), Vec3::new(half, 0.0, 0.0), &floor, false);

        // The wall, one band per floor: whole, or around a doorway. Under
        // a doorway of the floor above, the top of the band is that
        // doorway's threshold instead.
        let dw = DOOR_W / 2.0;
        for level in 0..floors {
            let y0 = level as f32 * FLOOR_H;
            let y1 = if level + 1 == floors { top } else { y0 + FLOOR_H };
            if !f.door {
                b.block_in(frame, Vec3::new(-half, y0, -t), Vec3::new(half, y1, 0.0), &wall, true);
                // Skirting.
                b.block_in(frame, Vec3::new(-half, y0, 0.0), Vec3::new(half, y0 + 0.12, 0.03), &trim, false);
                continue;
            }
            let (here, above) = (door_at(i, level), door_at(i, level + 1));
            let y_top = if above { y1 - SLAB_T } else { y1 };
            b.block_in(frame, Vec3::new(-half, y0, -t), Vec3::new(-dw, y1, 0.0), &wall, true);
            b.block_in(frame, Vec3::new(dw, y0, -t), Vec3::new(half, y1, 0.0), &wall, true);
            let y_from = if here { y0 + DOOR_H } else { y0 };
            b.block_in(frame, Vec3::new(-dw, y_from, -t), Vec3::new(dw, y_top, 0.0), &wall, !here);
            if above {
                b.block_in(frame, Vec3::new(-dw, y_top, -t), Vec3::new(dw, y1, 0.0), &floor, false);
            }
            // Skirting, up to the door frame.
            for side in [-1.0, 1.0] {
                let (x0, x1) = (dw + FRAME_W / 2.0, half);
                let (x0, x1) = if here { (x0, x1) } else { (0.0, x1) };
                b.block_in(
                    frame,
                    Vec3::new((side * x0).min(side * x1), y0, 0.0),
                    Vec3::new((side * x0).max(side * x1), y0 + 0.12, 0.03),
                    &trim,
                    false,
                );
            }
        }

        // The dome over this facet: a strip of faces from the top of the
        // wall to the top of the dome, shaded as the round thing it is.
        // (A grand rotunda has a dome of its own.)
        if round.grand.is_some() {
            continue;
        }
        let sphere = (round.radius * round.radius + round.dome * round.dome) / (2.0 * round.dome);
        let middle = centre + up(top + round.dome - sphere);
        let at = |bearing: f32, ring: usize| {
            let r = round.radius * (1.0 - ring as f32 / DOME_RINGS as f32);
            centre + bearing_dir(bearing) * r + up(dome_height(round, top, r))
        };
        for ring in 0..DOME_RINGS {
            let corners = [at(f.from, ring), at(f.to, ring), at(f.to, ring + 1), at(f.from, ring + 1)];
            let normals = corners.map(|c| (middle - c).normalize());
            b.quads.push((Quad { corners, normals }, assets.ceiling.clone()));
        }
    }
    // Door frames, for the subfolders and for the entrance.
    let entrance = l.has_corridor().then(|| (Place::new(Vec3::ZERO, 2), Vec3::Z, l.arched));
    let subfolders = l.doors.iter().filter(|d| d.floor < floors).map(|d| (d.frame(), d.outward, d.arched));
    for (frame, outward, arched) in subfolders.chain(entrance) {
        // An arch's posts stop where its round top springs from.
        let post_h = if arched { DOOR_H - ARCH_R } else { DOOR_H };
        for side in [-1.0, 1.0] {
            let x = side * (DOOR_W / 2.0 + FRAME_W / 2.0);
            b.block_in(
                frame,
                Vec3::new(x - FRAME_W / 2.0, 0.0, 0.0),
                Vec3::new(x + FRAME_W / 2.0, post_h, 0.12),
                &trim,
                false,
            );
        }
        if arched {
            b.arch(&trim, frame.pos, outward, -0.12, 0.0, ArchKind::Frame);
            b.arch(&wall, frame.pos, outward, 0.002, WALL_T - 0.002, ArchKind::Fill);
        } else {
            let reach = DOOR_W / 2.0 + 0.14;
            b.block_in(frame, Vec3::new(-reach, DOOR_H, 0.0), Vec3::new(reach, DOOR_H + 0.14, 0.12), &trim, false);
        }
    }

    galleries(b, assets, round, floors);
    if let Some((low, high)) = round.stairs {
        stairs(b, assets, round, floors, top, low, high);
    }
    if round.grand.is_some() {
        grand::dome(b, assets, round, floors);
        grand::arcades(b, assets, round, floors);
        grand::stairs(b, assets, round, floors);
        grand::fountain(b, assets, round);
        let (ring, crown) = grand::lamps(b, assets, round, floors);
        (b.ring, b.crown) = (Some(ring), Some(crown));
        return;
    }

    // Lamps on rods from the dome, in a ring: as high as the lamps of
    // other rooms, or, with several floors, halfway up the open middle, so
    // the ground floor isn't left in the dark.
    let radius = (0.62 * round.radius).max(round.radius - LAMPS_FROM_WALL);
    let lamp_height = if floors > 1 { top / 2.0 + 1.7 } else { top - 0.4 };
    let lamps = RingLight {
        centre,
        count: ((TAU * radius / LAMP_PITCH).round() as usize).clamp(4, MAX_RING_LIGHTS),
        radius,
        height: lamp_height,
        first: 0.0,
    };
    for i in 0..lamps.count {
        let at = lamps.at(i);
        let fitting = at + up(0.4);
        b.block(fitting - Vec3::new(0.35, 0.08, 0.35), fitting + Vec3::new(0.35, 0.0, 0.35), &assets.lamp, false);
        let rod = Vec3::new(0.03, 0.0, 0.03);
        b.block(fitting - rod, fitting + rod + up(dome_height(round, top, radius) - fitting.y), &assets.iron, false);
    }
    b.ring = Some(lamps);

    // Spotlights in the dome, here and there round the pile and aimed at
    // it.
    if let Some(pile) = &l.pile {
        let radius = (pile.radius + SPOTS_FROM_PILE).min(round.radius - 2.0);
        let height = dome_height(round, top, radius) - 0.3;
        let target = pile.centre + up(pile.height * 0.45);
        let distance = radius.hypot(height - target.y);
        // Wide enough for all of the pile.
        let angle = ((pile.radius + 0.6) / distance).atan();
        let outer = (angle * 1.3).min(1.4);
        for &bearing in pile.spots.iter().take(MAX_SPOTS) {
            let at = pile.centre + bearing_dir(bearing) * radius + up(height);
            // A can, with the light in its mouth, tipped towards the pile.
            let aim = (target - at).normalize();
            let rotation = Quat::from_rotation_arc(Vec3::NEG_Y, aim);
            b.meshes.push((
                Transform::from_translation(at - aim * 0.24).with_rotation(rotation).with_scale(Vec3::new(0.3, 0.42, 0.3)),
                assets.iron.clone(),
            ));
            b.meshes.push((
                Transform::from_translation(at - aim * 0.02).with_rotation(rotation).with_scale(Vec3::new(0.22, 0.03, 0.22)),
                assets.lamp.clone(),
            ));
            let rod = Vec3::new(0.02, 0.0, 0.02);
            b.block(at - rod, at + rod + up(0.3), &assets.iron, false);
            b.spots.push(Spot {
                at,
                target,
                outer,
                inner: angle * 0.85,
                // As bright at the pile however far from it.
                light: SPOT_LIGHT * distance * distance,
                // The map takes in all of the light, and a little more.
                tan: outer.tan() * 1.05,
                far: 3.0 * distance,
            });
        }
    }
}

/// A railing from one point to another on the same floor (room space):
/// a top rail, which also stands for the whole railing in collisions, and
/// a post at its first end.
fn railing(b: &mut Builder, mat: &Mat, from: Vec3, to: Vec3) {
    let along = to - from;
    let half = along.length() / 2.0;
    let frame = Place::turned((from + to) / 2.0, (-along.z).atan2(along.x));
    b.block_in(frame, Vec3::new(-half, RAIL_H - 0.07, -0.05), Vec3::new(half, RAIL_H, 0.05), mat, false);
    b.block_in(frame, Vec3::new(-half - 0.03, 0.0, -0.03), Vec3::new(-half + 0.03, RAIL_H - 0.07, 0.03), mat, false);
    b.solid_in(frame, Vec3::new(-half, 0.0, -0.05), Vec3::new(half, RAIL_H, 0.05));
}

/// The galleries of the upper floors: a ring along the wall, narrower
/// where the stairs are, with a railing round the open middle.
fn galleries(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize) {
    let floor = &assets.floor;
    let inner = round.atrium();
    let centre = round.centre;
    for level in 1..floors {
        let y = level as f32 * FLOOR_H;
        let at = |bearing: f32, r: f32, y: f32| centre + bearing_dir(bearing) * r + Vec3::Y * y;
        for f in &round.facets {
            let (_, mid) = round.chord(f);
            // The facet in pieces: where the stairs are, the gallery stops
            // short of them, elsewhere it reaches the wall.
            let mut cuts = vec![f.from, f.to];
            let stairs = round.stairs.unwrap_or((0.0, 0.0));
            cuts.extend([stairs.0, stairs.1].into_iter().filter(|c| *c > f.from && *c < f.to));
            cuts.sort_by(f32::total_cmp);
            for pair in cuts.windows(2) {
                let (b0, b1) = (pair[0], pair[1]);
                let beside_stairs = (b0 + b1) / 2.0 > stairs.0 && (b0 + b1) / 2.0 < stairs.1;
                let outer = |bearing: f32| {
                    if beside_stairs { round.radius - STAIR_W } else { mid / (bearing - f.bearing()).cos() }
                };
                let (o0, o1) = (outer(b0), outer(b1));
                let ring = |y: f32| [at(b0, inner, y), at(b1, inner, y), at(b1, o1, y), at(b0, o0, y)];
                b.quad(floor, ring(y), Vec3::Y);
                b.quad(floor, ring(y - SLAB_T), Vec3::NEG_Y);
                let towards = -bearing_dir((b0 + b1) / 2.0);
                b.quad(floor, [at(b0, inner, y - SLAB_T), at(b1, inner, y - SLAB_T), at(b1, inner, y), at(b0, inner, y)], towards);
                if beside_stairs {
                    b.quad(floor, [at(b0, o0, y - SLAB_T), at(b1, o1, y - SLAB_T), at(b1, o1, y), at(b0, o0, y)], -towards);
                }
            }
        }
        // Its ends at the stairs.
        if let Some((low, high)) = round.stairs {
            for (bearing, facing) in [(low, 1.0), (high, -1.0)] {
                let (r0, r1) = (round.radius - STAIR_W, round.radius);
                let normal = Vec3::new(bearing.cos(), 0.0, bearing.sin()) * facing;
                b.quad(
                    floor,
                    [at(bearing, r0, y - SLAB_T), at(bearing, r1, y - SLAB_T), at(bearing, r1, y), at(bearing, r0, y)],
                    normal,
                );
            }
        }
        // The railing round the open middle, but for where a grand
        // rotunda's staircases come up to the first gallery.
        let gaps = if level == 1 { grand::gallery_gaps(round, floors) } else { Vec::new() };
        let mut from = gaps.last().map_or(0.0, |gap| gap.1 - TAU);
        for to in gaps.iter().map(|gap| gap.0).chain(gaps.is_empty().then_some(TAU)) {
            for pair in arc(from, to, inner).windows(2) {
                railing(b, &assets.trim, at(pair[0], inner, y), at(pair[1], inner, y));
            }
            from = gaps.iter().find(|gap| gap.0 == to).map_or(to, |gap| gap.1);
        }
    }
}

/// The staircase of a round room with several floors: flights curving
/// along the wall from the bearing `low` up to `high`, one above the other,
/// open to the gallery that passes beside them, each with a stringer and a
/// balustrade on that side. Like the straight one of other rooms (see
/// `build_stairwell`), bent.
fn stairs(b: &mut Builder, assets: &Assets3d, round: &Round, floors: usize, top: f32, low: f32, high: f32) {
    const STRINGER: f32 = 0.45;
    let (wood, trim) = (assets.wood.clone(), assets.trim.clone());
    let centre = round.centre;
    let (r0, r1) = (round.radius - STAIR_W, round.radius);
    // The strip between the stairs and the gallery, which holds the
    // balustrades.
    let strip = r0 - STAIR_RAIL_T / 2.0;
    let span = high - low;
    let steps = (FLOOR_H / 0.2).round() as usize;
    let riser = FLOOR_H / steps as f32;
    let rail = riser + RAIL_H - 0.04;
    let at = |bearing: f32, r: f32, y: f32| centre + bearing_dir(bearing) * r + Vec3::Y * y;
    let bearing_at = |f: f32| low + span * f;

    // Nothing can be walked through between the stairs and the gallery
    // beside them, at any height, nor into the back of the first flight.
    let side = arc(low, high, strip);
    for pair in side.windows(2) {
        let (from, to) = (at(pair[0], strip, 0.0), at(pair[1], strip, 0.0));
        let half = (to - from).length() / 2.0;
        let frame = round.frame((pair[0] + pair[1]) / 2.0, ((from + to) / 2.0 - centre).length());
        b.solid_in(frame, Vec3::new(-half, 0.0, -STAIR_RAIL_T / 2.0), Vec3::new(half, top, STAIR_RAIL_T / 2.0));
    }
    let back = round.frame(high, (r0 + r1) / 2.0);
    b.solid_in(back, Vec3::new(-0.15, 0.0, -STAIR_W / 2.0), Vec3::new(0.0, FLOOR_H - 1.0, STAIR_W / 2.0));

    for flight in 0..floors - 1 {
        let base = flight as f32 * FLOOR_H;
        // The steps: each as long as it is at the wall, so they lap over
        // one another towards the middle of the room. Walking uses a
        // smooth ramp through them (see `RoomLayout::surfaces_local`).
        let run = span / steps as f32 * r1 / 2.0;
        for i in 0..steps {
            let y = base + riser * (i + 1) as f32;
            let frame = round.frame(bearing_at((i as f32 + 0.5) / steps as f32), (r0 + r1) / 2.0);
            // The first flight is solid down to the floor; the others are
            // open underneath.
            let bottom = if flight == 0 { base } else { (y - 0.3).max(base) };
            b.block_in(frame, Vec3::new(-run, bottom, -STAIR_W / 2.0), Vec3::new(run, y, STAIR_W / 2.0), &wood, false);
        }

        // The line through the steps' inner corners, along the strip.
        let line = |f: f32| at(bearing_at(f), strip, base + FLOOR_H * f);
        let ceiling = base + FLOOR_H - SLAB_T;
        // A newel at the foot.
        let newel = round.frame(low, strip);
        b.block_in(
            newel,
            Vec3::new(0.0, base, -STAIR_RAIL_T / 2.0),
            Vec3::new(STAIR_RAIL_T, base + rail + 0.14, STAIR_RAIL_T / 2.0),
            &trim,
            false,
        );
        for i in 0..steps {
            let (f0, f1) = (i as f32 / steps as f32, (i + 1) as f32 / steps as f32);
            let mid = line((f0 + f1) / 2.0);
            // The stringer, from where it is clear of the floor the flight
            // stands on.
            if FLOOR_H * f0 >= STRINGER - SLAB_T {
                let drop = Vec3::Y * (STRINGER / 2.0);
                b.beam(&trim, line(f0) - drop, line(f1) - drop, STRINGER * 0.9, STAIR_RAIL_T);
            }
            // The handrail, until it meets the underside of the floor
            // above, and a baluster on every step, cut off by that floor
            // too.
            if FLOOR_H * f1 + rail <= FLOOR_H - SLAB_T {
                let lift = Vec3::Y * rail;
                b.beam(&trim, line(f0) + lift, line(f1) + lift, 0.07, 0.08);
            }
            let post_top = (mid.y + rail).min(ceiling);
            if post_top - mid.y > 0.1 {
                let p = Vec3::new(0.02, 0.0, 0.02);
                b.block(Vec3::new(mid.x, mid.y - 0.03, mid.z) - p, Vec3::new(mid.x, post_top, mid.z) + p, &trim, false);
            }
            // The gallery's railing on this flight's lower floor, in front
            // of the drop onto the flight below: balusters under the
            // stringer, and a top rail from where the stringer has risen
            // above it.
            if flight == 0 {
                continue;
            }
            let under = (FLOOR_H * (f0 + f1) / 2.0 - STRINGER + 0.03).min(RAIL_H - 0.07);
            if under > 0.1 && i % 2 == 0 {
                let p = Vec3::new(0.03, 0.0, 0.03);
                b.block(Vec3::new(mid.x, base, mid.z) - p, Vec3::new(mid.x, base + under, mid.z) + p, &trim, false);
            }
            if FLOOR_H * f0 - STRINGER >= RAIL_H - 0.07 {
                let level = |f: f32| at(bearing_at(f), strip, base + RAIL_H - 0.035);
                b.beam(&trim, level(f0), level(f1), 0.07, 0.08);
            }
        }
    }

    // On the top floor nothing covers the last flight: railings along it
    // and across its low end.
    let top_floor = (floors - 1) as f32 * FLOOR_H;
    for pair in side.windows(2) {
        railing(b, &trim, at(pair[0], strip, top_floor), at(pair[1], strip, top_floor));
    }
    railing(b, &trim, at(low, r1, top_floor), at(low, strip, top_floor));
}

/// A statue of an author on its plinth: a figure of a few blocks, one arm
/// up with a hammer in its hand. A bot has an antenna on its head.
pub(super) fn statue(b: &mut Builder, assets: &Assets3d, statue: &Statue) {
    let frame = statue.place;
    let (stone, marble) = (&assets.stone, &assets.marble);
    let half = STATUE_PLINTH / 2.0;
    let p = statue.plinth;
    b.block_in(frame, Vec3::new(-half, 0.0, -half), Vec3::new(half, p, half), stone, true);
    b.block_in(frame, Vec3::new(-half - 0.04, p, -half - 0.04), Vec3::new(half + 0.04, p + 0.05, half + 0.04), stone, false);

    // The figure, in its own frame: standing on the plinth, facing +z.
    let y0 = p + 0.05;
    let mut part = |min: Vec3, max: Vec3| {
        b.block_in(frame, min + Vec3::Y * y0, max + Vec3::Y * y0, marble, false);
    };
    for side in [-1.0, 1.0] {
        let x = side * 0.12;
        part(Vec3::new(x - 0.08, 0.0, -0.09), Vec3::new(x + 0.08, 0.82, 0.09));
    }
    part(Vec3::new(-0.24, 0.82, -0.13), Vec3::new(0.24, 1.4, 0.13));
    part(Vec3::new(-0.06, 1.4, -0.06), Vec3::new(0.06, 1.47, 0.06));
    part(Vec3::new(-0.11, 1.47, -0.12), Vec3::new(0.11, 1.72, 0.12));
    // One arm hangs, the other is up, a hammer in its hand: the shaft
    // through the fist and square to the arm, pointing forwards, the head
    // across the end of it. All of a piece with the figure.
    part(Vec3::new(-0.34, 0.82, -0.07), Vec3::new(-0.25, 1.38, 0.07));
    part(Vec3::new(0.25, 1.26, -0.07), Vec3::new(0.34, 1.9, 0.07));
    let (x, y) = (0.295, 1.83);
    part(Vec3::new(x - 0.02, y - 0.02, -0.14), Vec3::new(x + 0.02, y + 0.02, 0.44));
    part(Vec3::new(x - 0.055, y - 0.13, 0.36), Vec3::new(x + 0.055, y + 0.12, 0.48));
    if statue.bot {
        // An antenna on the side of the head away from the hammer: a rod
        // with a knob on its tip.
        let foot = Vec3::new(-0.06, 1.72, 0.0);
        part(foot - Vec3::new(0.012, 0.0, 0.012), foot + Vec3::new(0.012, 0.2, 0.012));
        part(foot + Vec3::new(-0.035, 0.2, -0.035), foot + Vec3::new(0.035, 0.27, 0.035));
    }
}

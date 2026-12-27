//! The machines on the floors of the halls of machinery (`/dev`, `/boot`
//! and `/sys`; see `plant.rs`, which says which there are and where).
//!
//! * A disk is a cabinet with a stack of platters turning on top, under
//!   the arm that reads them.
//! * A teletype stands on a pedestal, a sheet of paper in its roller.
//! * The pit (`/dev/null`) is a square shaft through the floor, railed
//!   off, with nothing to be seen at the bottom of it.
//! * A kernel's engine has four cylinders, a flywheel and an exhaust.
//!   That of the kernel that is running runs: its rods go up and down,
//!   its flywheel turns, its lamp is lit and its exhaust smokes.
//! * The boiler lies on two saddles with its fire door towards the
//!   entrance, and lights the room in front of it as a fire does. A pipe
//!   rises from its dome to the ceiling, runs down the room there and
//!   branches off to drop to every doorway in the side walls.
//! * The gauges are dials on a board, each with a needle that follows
//!   what its sensor reads and a label that says it in figures.
//!
//! What is made of boxes and never moves is part of the room's own
//! meshes. What is round (made of one cylinder, the "drum", stretched
//! to fit) or moves is an entity of its own among them.

use std::f32::consts::{FRAC_PI_2, PI};
use std::path::PathBuf;

use super::*;
use crate::plant::{self, Fixture, FixtureKind, SensorKind};

/// How deep the pit's shaft goes below the floor.
const PIT_DEPTH: f32 = 2.6;
/// Height of the kerb round the pit, and of the rail on its posts.
const KERB_H: f32 = 0.28;
const RAIL_Y: f32 = 0.9;
/// How far below the ceiling the boiler's pipes run, and their radius.
const PIPE_DROP: f32 = 0.55;
const PIPE_R: f32 = 0.09;
/// Height above the floor of the pipe that feeds the gauges.
const FEED_Y: f32 = 2.75;
/// Radians a second a disk's platters and a running engine's flywheel
/// turn by: slow enough to be seen turning.
const PLATTER_RATE: f32 = 2.6;
const ENGINE_RATE: f32 = 4.0;
/// Where an engine's cylinders are along it, and the radius of its
/// flywheel.
const CYLINDERS: [f32; 4] = [-0.45, -0.15, 0.15, 0.45];
const FLYWHEEL_R: f32 = 0.42;
/// A gauge's needle sweeps this far to either side of straight up.
const SWEEP: f32 = 120.0 * PI / 180.0;
/// How fast a needle closes in on what it should show.
const NEEDLE_RATE: f32 = 3.0;

/// How a part of a machine moves. Its meshes are its children.
#[derive(Component, Clone, Copy)]
pub(super) enum Motion {
    Still,
    /// Turns about `axis` of its own frame, which is turned by `base`.
    Spin { base: Quat, axis: Vec3, rate: f32 },
    /// Goes up from `rest` by as much as `stroke` and down again.
    Stroke { rest: Vec3, stroke: f32, rate: f32, phase: f32 },
}

/// The needle of a gauge.
#[derive(Component)]
pub(super) struct Needle {
    /// The middle of the dial, facing along its own +z (room space).
    pivot: Transform,
    kind: SensorKind,
    input: PathBuf,
    /// How far along the scale it is, from 0 to 1.
    at: f32,
}

/// The label under a gauge: its sensor's name and, once read, its reading.
#[derive(Component)]
pub(super) struct GaugeLabel {
    name: String,
    kind: SensorKind,
    input: PathBuf,
}

/// The middle of the pit of the room of `l` (room space), if it has one.
pub(super) fn pit(l: &RoomLayout) -> Option<Vec3> {
    l.fixtures.iter().find(|f| matches!(f.kind, FixtureKind::Pit)).map(|f| f.place.pos)
}

/// The floor of a room from (`x0`, `z0`) to (`x1`, `z1`), in as many
/// pieces as it takes to leave a pit open.
pub(super) fn floor(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, (x0, z0): (f32, f32), (x1, z1): (f32, f32)) {
    let mut piece = |xa: f32, za: f32, xb: f32, zb: f32| {
        b.block(Vec3::new(xa, -0.1, za), Vec3::new(xb, 0.0, zb), &assets.floor, false);
    };
    let Some(c) = pit(l) else {
        return piece(x0, z0, x1, z1);
    };
    let h = plant::PIT_HALF;
    piece(x0, z0, c.x - h, z1);
    piece(c.x + h, z0, x1, z1);
    piece(c.x - h, z0, c.x + h, c.z - h);
    piece(c.x - h, c.z + h, c.x + h, z1);
}

/// A drum from one point to another, of radius `r`.
fn pipe(from: Vec3, to: Vec3, r: f32) -> Transform {
    let along = to - from;
    Transform::from_translation((from + to) / 2.0)
        .with_rotation(Quat::from_rotation_arc(Vec3::Y, along.normalize()))
        .with_scale(Vec3::new(2.0 * r, along.length(), 2.0 * r))
}

/// A drum of radius `r` and `length` with its middle at `at`, its axis
/// along x or along z instead of upright.
fn drum_x(at: Vec3, r: f32, length: f32) -> Transform {
    pipe(at - Vec3::X * length / 2.0, at + Vec3::X * length / 2.0, r)
}

fn drum_z(at: Vec3, r: f32, length: f32) -> Transform {
    pipe(at - Vec3::Z * length / 2.0, at + Vec3::Z * length / 2.0, r)
}

/// The top of a disk's highest platter.
fn stack_top(platters: usize) -> f32 {
    plant::CABINET_H + 0.059 + (platters as f32 - 1.0) * plant::PLATTER_PITCH
}

/// Where the needle of a gauge is when it is `at` along its scale (0 to
/// 1), given the middle of its dial.
fn needle_at(pivot: Transform, at: f32) -> Transform {
    // Straight up in the middle of the scale, to the left below that.
    let turn = Quat::from_rotation_z((0.5 - at) * 2.0 * SWEEP);
    pivot
        * Transform {
            translation: turn * Vec3::Y * 0.055,
            rotation: turn,
            scale: Vec3::new(0.012, 0.15, 0.006),
        }
}

/// What of the fixtures of `l` is part of the room itself: their boxes,
/// what keeps the player out of them, and their labels.
pub(super) fn build(b: &mut Builder, assets: &Assets3d, l: &RoomLayout) {
    for f in &l.fixtures {
        let frame = f.place;
        let half = f.kind.half();
        match &f.kind {
            FixtureKind::Disk { platters, radius } => build_disk(b, assets, frame, *platters, *radius),
            FixtureKind::Teletype => build_teletype(b, assets, f),
            FixtureKind::Pit => build_pit(b, assets, frame),
            FixtureKind::Motor { running } => build_motor(b, assets, frame, *running),
            FixtureKind::Boiler => build_boiler(b, assets, frame),
            FixtureKind::Gauges(sensors) => {
                let kinds: Vec<SensorKind> = sensors.iter().map(|s| s.kind).collect();
                build_gauges(b, assets, frame, half, &kinds);
            }
        }
        b.solid_in(frame, Vec3::new(-half.x, 0.0, -half.z), half);
        if !f.label.is_empty() {
            b.label(frame.apply(Vec3::Y * (half.y + 0.3)), f.label.clone());
        }
    }
}

fn build_disk(b: &mut Builder, assets: &Assets3d, frame: Place, platters: usize, radius: f32) {
    let half = radius + 0.08;
    let (iron, top) = (&assets.iron, plant::CABINET_H);
    // The cabinet on its recessed base, a lamp and a grille on its front.
    b.block_in(frame, Vec3::new(-half + 0.03, 0.0, -half + 0.03), Vec3::new(half - 0.03, 0.06, half - 0.03), iron, false);
    b.block_in(frame, Vec3::new(-half, 0.06, -half), Vec3::new(half, top, half), &assets.cast, false);
    b.block_in(frame, Vec3::new(-half + 0.07, 0.6, half), Vec3::new(-half + 0.13, 0.64, half + 0.01), &assets.lamp, false);
    for i in 0..4 {
        let y = 0.2 + 0.07 * i as f32;
        b.block_in(frame, Vec3::new(-half * 0.6, y, half), Vec3::new(half * 0.6, y + 0.025, half + 0.008), iron, false);
    }
    // The arm over the highest platter, on its post beside the stack.
    let over = stack_top(platters);
    b.block_in(frame, Vec3::new(radius, top, -0.03), Vec3::new(radius + 0.06, over + 0.07, 0.03), iron, false);
    b.block_in(frame, Vec3::new(radius * 0.3, over + 0.03, -0.02), Vec3::new(radius, over + 0.05, 0.02), iron, false);
}

fn build_teletype(b: &mut Builder, assets: &Assets3d, f: &Fixture) {
    let frame = f.place;
    let iron = &assets.iron;
    b.block_in(frame, Vec3::new(-0.32, 0.0, -0.28), Vec3::new(0.32, 0.05, 0.3), iron, false);
    b.block_in(frame, Vec3::new(-0.22, 0.05, -0.2), Vec3::new(0.22, 0.62, 0.2), iron, false);
    b.block_in(frame, Vec3::new(-0.34, 0.62, -0.3), Vec3::new(0.34, 0.88, 0.2), &assets.cast, false);
    // The keyboard: three rows of keys, each a little lower than the last.
    b.block_in(frame, Vec3::new(-0.3, 0.62, 0.2), Vec3::new(0.3, 0.7, 0.4), iron, false);
    for row in 0..3 {
        let (z, y) = (0.22 + 0.057 * row as f32, 0.745 - 0.012 * row as f32);
        b.block_in(frame, Vec3::new(-0.26, 0.7, z), Vec3::new(0.26, y, z + 0.04), &assets.dial, false);
    }
    // The paper, with what has been printed on it so far.
    b.block_in(frame, Vec3::new(-0.22, 0.88, -0.16), Vec3::new(0.22, 1.28, -0.154), &assets.paper, false);
    for line in 0..5u64 {
        let y = 1.2 - 0.055 * line as f32;
        let x1 = -0.18 + 0.36 * (0.35 + 0.65 * layout::hash01(&f.label, line));
        b.block_in(frame, Vec3::new(-0.18, y, -0.154), Vec3::new(x1, y + 0.012, -0.152), iron, false);
    }
}

fn build_pit(b: &mut Builder, assets: &Assets3d, frame: Place) {
    let (h, k) = (plant::PIT_HALF, plant::PIT_KERB);
    // Round the hole: `long` reaches past the corners, `short` fits
    // between. Each piece from (x, z) to (x, z), on both sides.
    let ring = |b: &mut Builder, y0: f32, y1: f32, inner: f32, outer: f32, mat: &Mat| {
        for s in [-1.0, 1.0] {
            let (a, c) = (s * inner, s * outer);
            b.block_in(frame, Vec3::new(-outer, y0, a.min(c)), Vec3::new(outer, y1, a.max(c)), mat, false);
            b.block_in(frame, Vec3::new(a.min(c), y0, -inner), Vec3::new(a.max(c), y1, inner), mat, false);
        }
    };
    // The shaft below the floor, and nothing at the bottom of it.
    ring(b, -PIT_DEPTH, -0.1, h, h + 0.1, &assets.soot);
    b.block_in(frame, Vec3::new(-h - 0.1, -PIT_DEPTH - 0.1, -h - 0.1), Vec3::new(h + 0.1, -PIT_DEPTH, h + 0.1), &assets.void, false);
    ring(b, 0.0, KERB_H, h, h + k, &assets.stone);
    // A rail on four posts, standing on the kerb.
    let at = h + k / 2.0;
    ring(b, RAIL_Y, RAIL_Y + 0.04, at - 0.02, at + 0.02, &assets.iron);
    for (x, z) in [(-at, -at), (at, -at), (-at, at), (at, at)] {
        b.block_in(frame, Vec3::new(x - 0.03, KERB_H, z - 0.03), Vec3::new(x + 0.03, RAIL_Y + 0.1, z + 0.03), &assets.iron, false);
    }
}

fn build_motor(b: &mut Builder, assets: &Assets3d, frame: Place, running: bool) {
    b.block_in(frame, Vec3::new(-0.72, 0.0, -0.4), Vec3::new(0.72, 0.18, 0.4), &assets.iron, false);
    b.block_in(frame, Vec3::new(-0.62, 0.18, -0.26), Vec3::new(0.62, 0.62, 0.26), &assets.cast, false);
    // Its lamp, lit if it runs, on a brass plate.
    let lamp = if running { &assets.lamp } else { &assets.iron };
    b.block_in(frame, Vec3::new(-0.54, 0.46, 0.26), Vec3::new(-0.4, 0.58, 0.268), &assets.brass, false);
    b.block_in(frame, Vec3::new(-0.5, 0.49, 0.268), Vec3::new(-0.44, 0.55, 0.278), lamp, false);
    if running && b.smoke.is_none() {
        b.smoke = Some(Smoke { from: frame.apply(Vec3::new(-0.55, 1.8, -0.18)), spread: 0.08, rise: 1.6 });
    }
}

fn build_boiler(b: &mut Builder, assets: &Assets3d, frame: Place) {
    let front = plant::BOILER_LEN / 2.0;
    for z in [-1.0, 1.0] {
        b.block_in(frame, Vec3::new(-0.7, 0.0, z - 0.14), Vec3::new(0.7, 0.75, z + 0.14), &assets.iron, false);
    }
    // The fire door, with the fire showing through its slits.
    b.block_in(frame, Vec3::new(-0.38, 0.78, front), Vec3::new(0.38, 1.38, front + 0.06), &assets.iron, false);
    for slit in 0..3 {
        let y = 0.92 + 0.14 * slit as f32;
        b.block_in(frame, Vec3::new(-0.26, y, front + 0.06), Vec3::new(0.26, y + 0.05, front + 0.066), &assets.ember, false);
    }
    b.block_in(frame, Vec3::new(0.28, 1.0, front + 0.06), Vec3::new(0.34, 1.16, front + 0.1), &assets.brass, false);
    // Its glow on the floor in front of it: far enough out not to drown
    // the door in light.
    if b.fire.is_none() {
        b.fire = Some(frame.apply(Vec3::new(0.0, 0.5, front + 1.6)));
    }
}

fn build_gauges(b: &mut Builder, assets: &Assets3d, frame: Place, half: Vec3, kinds: &[SensorKind]) {
    let (y0, y1) = (plant::GAUGE_BOARD_Y, half.y);
    for s in [-1.0, 1.0] {
        let x = s * (half.x - 0.08);
        b.block_in(frame, Vec3::new(x - 0.04, 0.0, -0.04), Vec3::new(x + 0.04, y0, 0.04), &assets.iron, false);
    }
    b.block_in(frame, Vec3::new(-half.x, y0, -0.03), Vec3::new(half.x, y1, 0.03), &assets.cast, false);
    b.block_in(frame, Vec3::new(-half.x, y1, -0.04), Vec3::new(half.x, y1 + 0.03, 0.04), &assets.brass, false);
    // The marks round each dial's scale; where a temperature is too
    // high, the last of them is red.
    for (i, kind) in kinds.iter().enumerate() {
        let c = plant::gauge_at(i, kinds.len());
        for mark in 0..=6 {
            let turn = Quat::from_rotation_z(SWEEP * (1.0 - mark as f32 / 3.0));
            let mat = if mark == 6 && *kind == SensorKind::Temp { &assets.needle } else { &assets.iron };
            let tf = Transform {
                translation: c + turn * Vec3::Y * 0.135 + Vec3::Z * 0.043,
                rotation: turn,
                scale: Vec3::new(0.01, 0.034, 0.004),
            };
            b.meshes.push((frame.transform() * tf, mat.clone()));
        }
    }
}

/// What of the fixtures of `l` is entities of its own: their round and
/// their moving parts among the room's meshes (`meshes`, in the cell of
/// `slot`), what can be looked at (under `root`), and the gauges' labels.
/// The room, whose ceiling is at `top`, is at `place`.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    commands: &mut Commands,
    assets: &Assets3d,
    l: &RoomLayout,
    place: Place,
    root: Entity,
    meshes: Entity,
    slot: u32,
    top: f32,
) {
    if l.fixtures.is_empty() {
        return;
    }
    // Drums that stay as they are, in room space.
    let mut drums: Vec<(Transform, Mat)> = Vec::new();
    // Parts that move, or would if their machine ran: where they are, how
    // they move, and what they are made of (a mesh, where it is in the
    // part, its material).
    type Piece = (Handle<Mesh>, Transform, Mat);
    let mut movers: Vec<(Transform, Motion, Vec<Piece>)> = Vec::new();
    let mut needles: Vec<Needle> = Vec::new();
    let mut labels: Vec<(Vec3, GaugeLabel)> = Vec::new();
    let mut targets: Vec<Interactable> = Vec::new();
    let (drum, cube) = (&assets.drum, &assets.puff);
    let turned_x = Quat::from_rotation_z(-FRAC_PI_2);

    for f in &l.fixtures {
        let frame = f.place;
        let within = frame.transform();
        let half = f.kind.half();
        let mut add = |tf: Transform, mat: &Mat| drums.push((within * tf, mat.clone()));
        match &f.kind {
            FixtureKind::Disk { platters, radius } => {
                let base = plant::CABINET_H;
                add(pipe(Vec3::Y * base, Vec3::Y * (stack_top(*platters) + 0.04), 0.03), &assets.steel);
                // The stack turns as one; a dark stripe on the highest
                // platter shows that it does.
                let mut pieces: Vec<Piece> = (0..*platters)
                    .map(|i| {
                        let y = 0.05 + i as f32 * plant::PLATTER_PITCH;
                        (drum.clone(), pipe(Vec3::Y * (y - 0.009), Vec3::Y * (y + 0.009), *radius), assets.steel.clone())
                    })
                    .collect();
                let stripe = Transform::from_xyz(radius * 0.55, stack_top(*platters) - base + 0.001, 0.0)
                    .with_scale(Vec3::new(radius * 0.7, 0.002, 0.035));
                pieces.push((cube.clone(), stripe, assets.iron.clone()));
                // Out of step with the disk next to it.
                let rate = PLATTER_RATE * (0.85 + 0.3 * layout::hash01(&f.label, 3));
                let motion = Motion::Spin { base: frame.rotation(), axis: Vec3::Y, rate };
                movers.push((within * Transform::from_xyz(0.0, base, 0.0), motion, pieces));
            }
            FixtureKind::Teletype => {
                let roller = Vec3::new(0.0, 0.93, -0.12);
                add(drum_x(roller, 0.05, 0.56), &assets.iron);
                for s in [-1.0, 1.0] {
                    add(drum_x(roller + Vec3::X * s * 0.3, 0.035, 0.04), &assets.brass);
                }
            }
            FixtureKind::Pit => {}
            FixtureKind::Motor { running } => {
                for (i, x) in CYLINDERS.into_iter().enumerate() {
                    add(pipe(Vec3::new(x, 0.62, 0.0), Vec3::new(x, 0.98, 0.0), 0.12), &assets.cast);
                    add(pipe(Vec3::new(x, 0.98, 0.0), Vec3::new(x, 1.02, 0.0), 0.135), &assets.brass);
                    // The rod out of the cylinder's head, with its cap:
                    // where it stopped, if the engine doesn't run.
                    let phase = i as f32 * FRAC_PI_2;
                    let rest = frame.apply(Vec3::new(x, 1.05, 0.0));
                    let stroke = 0.09;
                    let motion = if *running {
                        Motion::Stroke { rest, stroke, rate: ENGINE_RATE, phase }
                    } else {
                        Motion::Still
                    };
                    let stopped = rest + Vec3::Y * stroke * (0.5 + 0.5 * phase.sin());
                    let pieces = vec![
                        (drum.clone(), pipe(Vec3::Y * -0.11, Vec3::Y * 0.11, 0.028), assets.steel.clone()),
                        (cube.clone(), Transform::from_xyz(0.0, 0.125, 0.0).with_scale(Vec3::new(0.1, 0.03, 0.1)), assets.iron.clone()),
                    ];
                    movers.push((Transform::from_translation(stopped).with_rotation(frame.rotation()), motion, pieces));
                }
                // The flywheel on its shaft: the spokes show that it turns.
                let hub = Vec3::new(0.82, 0.55, 0.0);
                add(drum_x(Vec3::new(0.72, hub.y, 0.0), 0.035, 0.3), &assets.steel);
                let wheel = |size: Vec3| Transform::from_rotation(turned_x).with_scale(size);
                let d = 2.0 * FLYWHEEL_R;
                let pieces = vec![
                    (drum.clone(), wheel(Vec3::new(d, 0.08, d)), assets.iron.clone()),
                    (drum.clone(), wheel(Vec3::new(0.16, 0.12, 0.16)), assets.steel.clone()),
                    (cube.clone(), Transform::from_scale(Vec3::new(0.085, d * 0.85, 0.07)), assets.brass.clone()),
                    (cube.clone(), Transform::from_scale(Vec3::new(0.085, 0.07, d * 0.85)), assets.brass.clone()),
                ];
                let motion = if *running {
                    Motion::Spin { base: frame.rotation(), axis: Vec3::X, rate: ENGINE_RATE }
                } else {
                    Motion::Still
                };
                movers.push((within * Transform::from_translation(hub), motion, pieces));
                // The exhaust.
                let foot = Vec3::new(-0.55, 0.62, -0.18);
                add(pipe(foot, foot + Vec3::Y * 1.13, 0.05), &assets.iron);
                add(pipe(foot + Vec3::Y * 1.1, foot + Vec3::Y * 1.18, 0.065), &assets.brass);
            }
            FixtureKind::Boiler => {
                let (r, len, y) = (plant::BOILER_R, plant::BOILER_LEN, plant::BOILER_Y);
                // Lagged in dark green and banded in brass; the copper
                // is for where the steam goes.
                add(drum_z(Vec3::Y * y, r, len), &assets.cast);
                for z in [-len / 2.0 + 0.05, -0.55, 0.55, len / 2.0 - 0.05] {
                    add(drum_z(Vec3::new(0.0, y, z), r + 0.025, 0.07), &assets.brass);
                }
                // The dome the steam is taken from, and the safety valve.
                let dome = Vec3::new(0.0, y + r - 0.1, -0.4);
                add(pipe(dome, dome + Vec3::Y * 0.45, 0.32), &assets.copper);
                add(pipe(dome + Vec3::Y * 0.45, dome + Vec3::Y * 0.5, 0.34), &assets.brass);
                let valve = Vec3::new(0.0, y + r - 0.05, 0.75);
                add(pipe(valve, valve + Vec3::Y * 0.3, 0.06), &assets.brass);
                add(pipe(valve + Vec3::Y * 0.3, valve + Vec3::Y * 0.36, 0.09), &assets.brass);
            }
            FixtureKind::Gauges(sensors) => {
                for (i, sensor) in sensors.iter().enumerate() {
                    let c = plant::gauge_at(i, sensors.len());
                    add(drum_z(c + Vec3::Z * 0.02, 0.2, 0.04), &assets.brass);
                    add(drum_z(c + Vec3::Z * 0.02, 0.17, 0.044), &assets.dial);
                    add(drum_z(c + Vec3::Z * 0.052, 0.022, 0.012), &assets.brass);
                    let input = sensor.entry.path.clone();
                    needles.push(Needle {
                        pivot: within * Transform::from_translation(c + Vec3::Z * 0.048),
                        kind: sensor.kind,
                        input: input.clone(),
                        at: 0.0,
                    });
                    labels.push((
                        place.apply(frame.apply(c + Vec3::new(0.0, -0.29, 0.06))),
                        GaugeLabel { name: sensor.name.clone(), kind: sensor.kind, input },
                    ));
                    targets.push(Interactable {
                        kind: InteractKind::Book,
                        entry: sensor.entry.clone(),
                        bounds: place.compose(frame).boxed(c - Vec3::new(0.2, 0.2, 0.03), c + Vec3::new(0.2, 0.2, 0.07)),
                    });
                }
            }
        }
        if let Some(entry) = &f.entry {
            // The pit is looked into, the rest looked at.
            let (lo, hi) = match f.kind {
                FixtureKind::Pit => {
                    let h = plant::PIT_HALF;
                    (Vec3::new(-h, -1.2, -h), Vec3::new(h, 0.05, h))
                }
                _ => (Vec3::new(-half.x, 0.0, -half.z), half),
            };
            targets.push(Interactable {
                kind: InteractKind::Book,
                entry: entry.clone(),
                bounds: place.compose(frame).boxed(lo, hi),
            });
        }
    }

    pipework(&mut drums, assets, l, top);

    commands.entity(meshes).with_children(|p| {
        for (tf, mat) in drums {
            p.spawn((Mesh3d(drum.clone()), MeshMaterial3d(mat), MeshTag::new(slot), tf));
        }
        for (tf, motion, pieces) in movers {
            p.spawn((motion, tf, Visibility::default())).with_children(|p| {
                for (mesh, tf, mat) in pieces {
                    p.spawn((Mesh3d(mesh), MeshMaterial3d(mat), MeshTag::new(slot), tf));
                }
            });
        }
        for needle in needles {
            let tf = needle_at(needle.pivot, needle.at);
            p.spawn((Mesh3d(cube.clone()), MeshMaterial3d(assets.needle.clone()), MeshTag::new(slot), tf, needle));
        }
    });
    commands.entity(root).with_children(|p| {
        for target in targets {
            p.spawn(target);
        }
    });
    for (anchor, gauge) in labels {
        let label = spawn_label(commands, &l.path, anchor, gauge.name.clone(), LabelStyle::Gauge);
        commands.entity(label).insert(gauge);
    }
}

/// The boiler's pipes: from its dome up to the ceiling (at `top`), along
/// it down the room and across to above each doorway in the side walls,
/// and down the wall to just over the doorway; and a thinner one to the
/// board of gauges.
fn pipework(drums: &mut Vec<(Transform, Mat)>, assets: &Assets3d, l: &RoomLayout, top: f32) {
    let Some(boiler) = l.fixtures.iter().find(|f| matches!(f.kind, FixtureKind::Boiler)) else {
        return;
    };
    let mut add = |from: Vec3, to: Vec3, r: f32, mat: &Mat| {
        if from.distance(to) > 1e-3 {
            drums.push((pipe(from, to, r), mat.clone()));
        }
    };
    let copper = &assets.copper;
    let dome = boiler.place.apply(Vec3::new(0.0, plant::BOILER_Y + plant::BOILER_R + 0.4, -0.4));
    let y = top - PIPE_DROP;
    let riser = dome.with_y(y);

    // Where each side wall's pipe ends: over its lowest doorway at each
    // place along the wall.
    let mut drops: Vec<(f32, f32, f32)> = Vec::new();
    for door in l.doors.iter().filter(|d| matches!(d.wall, Wall::East | Wall::West) && d.open.is_none()) {
        let (side, z, end) = (door.outward.x, door.point.z, door.point.y + DOOR_H + 0.95);
        match drops.iter_mut().find(|d| d.0 == side && (d.1 - z).abs() < 0.01) {
            Some(drop) => drop.2 = drop.2.min(end),
            None => drops.push((side, z, end)),
        }
    }
    let far = drops.iter().map(|d| d.1).fold(riser.z, f32::min);
    let near = drops.iter().map(|d| d.1).fold(riser.z, f32::max);
    add(dome, riser + Vec3::Y * PIPE_R, PIPE_R, copper);
    add(Vec3::new(riser.x, y, near + PIPE_R), Vec3::new(riser.x, y, far - PIPE_R), PIPE_R, copper);
    for (side, z, end) in drops {
        let wall = side * (l.width / 2.0 - PIPE_R - 0.04);
        add(Vec3::new(riser.x, y, z), Vec3::new(wall + side * PIPE_R, y, z), PIPE_R * 0.8, copper);
        add(Vec3::new(wall, y, z), Vec3::new(wall, end.min(y), z), PIPE_R * 0.8, copper);
        // A collar where it branches off, and a valve where it ends.
        add(Vec3::new(riser.x, y, z - 0.07), Vec3::new(riser.x, y, z + 0.07), PIPE_R + 0.03, &assets.brass);
        add(Vec3::new(wall, end.min(y), z), Vec3::new(wall, end.min(y) - 0.12, z), PIPE_R + 0.02, &assets.brass);
    }

    let Some(gauges) = l.fixtures.iter().find(|f| matches!(f.kind, FixtureKind::Gauges(_))) else {
        return;
    };
    let board = gauges.place.apply(Vec3::Y * gauges.kind.half().y);
    let feed = FEED_Y.min(y);
    let (up, across) = (board.with_y(feed), Vec3::new(board.x, feed, riser.z));
    add(board, up, 0.035, copper);
    add(up, across, 0.035, copper);
    add(across, riser.with_y(feed), 0.035, copper);
    for joint in [up, across] {
        add(joint - Vec3::Y * 0.05, joint + Vec3::Y * 0.05, 0.05, &assets.brass);
    }
}

/// Moves what moves, and brings the gauges up to date with what their
/// sensors last read (which keeps those being read).
pub(super) fn animate(
    time: Res<Time>,
    mut movers: Query<(&Motion, &mut Transform), Without<Needle>>,
    mut needles: Query<(&mut Needle, &mut Transform), Without<Motion>>,
    mut labels: Query<(&GaugeLabel, &mut Text)>,
) {
    let t = time.elapsed_secs();
    for (motion, mut tf) in &mut movers {
        match *motion {
            Motion::Still => {}
            Motion::Spin { base, axis, rate } => tf.rotation = base * Quat::from_axis_angle(axis, t * rate),
            Motion::Stroke { rest, stroke, rate, phase } => {
                tf.translation = rest + Vec3::Y * stroke * (0.5 + 0.5 * (t * rate + phase).sin());
            }
        }
    }
    if needles.is_empty() {
        return;
    }
    plant::want();
    let closer = 1.0 - (-time.delta_secs() * NEEDLE_RATE).exp();
    for (mut needle, mut tf) in &mut needles {
        let wanted = plant::reading(&needle.input).map_or(0.0, |r| needle.kind.fraction(needle.kind.scale(r.value)));
        if (wanted - needle.at).abs() > 1e-4 {
            needle.at += (wanted - needle.at) * closer;
            *tf = needle_at(needle.pivot, needle.at);
        }
    }
    for (gauge, mut text) in &mut labels {
        let figures = plant::reading(&gauge.input).map_or("-".to_string(), |r| gauge.kind.write(gauge.kind.scale(r.value), r.note));
        let shown = format!("{}\n{figures}", gauge.name);
        if text.0 != shown {
            text.0 = shown;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A needle points down to the left at the bottom of its scale,
    /// straight up in the middle and down to the right at the top, and
    /// turns about the middle of its dial.
    #[test]
    fn needles_sweep_from_left_to_right() {
        let pivot = Transform::from_xyz(1.0, 2.0, 3.0);
        let tip = |at: f32| needle_at(pivot, at).transform_point(Vec3::Y * 0.5) - pivot.translation;
        assert!(tip(0.0).x < -0.05 && tip(0.0).y < 0.0);
        assert!(tip(0.5).x.abs() < 1e-5 && tip(0.5).y > 0.1);
        assert!(tip(1.0).x > 0.05 && tip(1.0).y < 0.0);
        for at in [0.0, 0.3, 1.0] {
            let foot = needle_at(pivot, at).transform_point(Vec3::Y * -0.5) - pivot.translation;
            assert!(foot.length() < 0.03, "{foot}");
        }
    }

    /// Pipes reach from one end to the other, whichever way they run.
    #[test]
    fn pipes_join_their_ends() {
        for (from, to) in [(Vec3::ZERO, Vec3::Y), (Vec3::X, Vec3::new(1.0, -2.0, 0.0)), (Vec3::new(1.0, 2.0, 3.0), Vec3::new(-4.0, 2.0, 3.0)), (Vec3::Z, Vec3::NEG_Z)] {
            let tf = pipe(from, to, 0.1);
            assert!(tf.transform_point(Vec3::Y * -0.5).distance(from) < 1e-4, "{from} {to}");
            assert!(tf.transform_point(Vec3::Y * 0.5).distance(to) < 1e-4, "{from} {to}");
        }
    }
}

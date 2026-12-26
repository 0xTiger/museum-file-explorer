//! The machines of the engine room (`/proc`, see `layout.rs`): a server
//! room, with one unit for each process, flat and wide, stacked in racks
//! of up to [`BAY_LEVELS`], one rack to a bay.
//!
//! * A rack holds processes of one name only (see `procfs::rack_name`),
//!   which is on the plate over it; a name with more processes than a rack
//!   holds has several racks. The racks of programs fill the room from the
//!   entrance on, those of the kernel's own threads from the far end. The
//!   units of a program are coloured by its name, the kernel's are grey.
//! * The lamp on a unit's front is green when the process has used more
//!   than [`BUSY`] of a processor over the last reading (or is running
//!   this instant), brighter the more it used, and amber when it sleeps;
//!   red when it is stopped, a flickering white for a zombie, blinking
//!   blue while it waits for a disk; the idle threads of the kernel barely
//!   glow.
//! * Beside the lamp are two bars, one above the other, which fill from
//!   the left: the upper with the share of a processor the process has
//!   used, the lower with the memory it holds. The memory is on a
//!   logarithmic scale, from 1 MiB (empty) to all the RAM there is (full),
//!   so that the many small processes can be told apart.
//!
//! Processes come and go: unlike the rest of a room, this is brought up to
//! date with every reading `procfs.rs` takes. A process keeps its place
//! for as long as it lives; a new one goes into a rack of its name that
//! has room, or else starts one in a free bay; one that has exited stays
//! dark for [`DEAD_KEEP`] seconds before its unit is taken out, and a rack
//! left empty is cleared away. Should the bays run out, the room is laid
//! out again with more.
//!
//! All the racks and units of a room are one mesh and all their lamps and
//! bars another (which is the one that changes every time), coloured by
//! vertex colours: they glow because of their vertex alpha (see
//! `portal_clip.wesl`).
//!
//! The green lamps, those of the processes at work, shine as well: on
//! their unit and on what is near it. The lamps of all other states only
//! glow. Unlike the room's own lamps (see `world.rs`) these are light
//! entities, a point light in front of each green lamp: they keep
//! changing, and Bevy only works out those near what it draws. They cast
//! no shadows and reach no further than [`LIGHT_RANGE`], which is less
//! than the way to the nearest wall, so none of their light gets into
//! other rooms.

use bevy::camera::visibility::NoFrustumCulling;

use super::*;
use crate::procfs::{self, Proc};

/// How long the unit of a process that has exited is left in its rack.
const DEAD_KEEP: f32 = 5.0;
/// A rack's width along its row, and how far it reaches towards the back
/// and the front of its bay from the middle.
const RACK_W: f32 = 0.62;
const BACK: f32 = -BAY_DEPTH / 2.0;
const FRONT: f32 = BAY_DEPTH / 2.0 - 0.04;
/// Height of the base the racks stand on.
const BASE_H: f32 = 0.06;
/// A unit's height (much less than its width and depth), how far apart the
/// units of a rack are, the height of the lowest and the width of the
/// rack's posts, which the units sit between.
const UNIT_H: f32 = 0.28;
const RACK_PITCH: f32 = 0.34;
const RACK_FOOT: f32 = BASE_H + 0.04;
const RACK_POST: f32 = 0.04;
/// Height of a rack, with the plate on top of it.
const RACK_H: f32 = RACK_FOOT + BAY_LEVELS as f32 * RACK_PITCH + RACK_POST;
/// On a unit's front: where the lamp is (x) and how large, the x range of
/// the two bars, how high each is, and how far above and below the middle
/// of the unit their middles are.
const LAMP_X: f32 = -0.2;
const LAMP_SIZE: f32 = 0.07;
const BAR_X: (f32, f32) = (-0.11, 0.23);
const BAR_H: f32 = 0.05;
const BAR_OFFSET: f32 = 0.055;
/// The light of a green status lamp at its brightest, in lumens, how far
/// it reaches, and how far in front of the lamp it is.
const LIGHT_LUMENS: f32 = 4000.0;
const LIGHT_RANGE: f32 = 1.5;
const LIGHT_OUT: f32 = 0.18;
/// Share of a processor above which a process counts as busy.
const BUSY: f32 = 0.001;

/// Vertex alphas that make a box glow in its own colour: steadily,
/// blinking, or flickering. Must match `portal_clip.wesl`.
const GLOW_ALPHA: f32 = 0.3;
const BLINK_ALPHA: f32 = 0.2;
const FLICKER_ALPHA: f32 = 0.1;

/// On the root of a spawned engine room: its machines and what is drawn of
/// them.
#[derive(Component)]
pub(super) struct Engine {
    path: PathBuf,
    place: Place,
    bays: Vec<Place>,
    /// The rack in each bay, if one stands there.
    racks: Vec<Option<Rack>>,
    /// The units of the racks: [`BAY_LEVELS`] places for each bay, from
    /// the top down.
    machines: Vec<Option<Machine>>,
    /// How many of the room's solids are its own rather than racks, which
    /// follow them.
    own_solids: usize,
    bodies: Handle<Mesh>,
    lamps: Handle<Mesh>,
    /// Parent of the room's meshes, and of the lamps' lights, which are
    /// hidden with them.
    shown: Entity,
    /// The reading (see `procfs::Snapshot`) the room shows.
    seq: u64,
}

/// Whose processes a rack holds: whether the kernel's, and their name.
type Group = (bool, String);

struct Rack {
    group: Group,
    /// The plate with its name.
    label: Entity,
}

struct Machine {
    proc: Proc,
    /// Which place in its rack it has, from the top down: a rack fills
    /// from the top, so that a process alone in one is at eye level.
    level: usize,
    /// When the process was first found gone, if it has exited.
    dead_since: Option<f32>,
    /// What the player looks at.
    item: Entity,
    /// The light of its status lamp, if that shines (see [`at_work`]),
    /// and how bright the lamp was when the light was last set.
    light: Option<(Entity, f32)>,
}

/// A status lamp: its linear colour, how bright it is (up to 1), and the
/// vertex alpha that makes it glow as it does.
type Lamp = ([f32; 3], f32, f32);

impl Machine {
    /// Height of its middle.
    fn mid(&self) -> f32 {
        RACK_FOOT + (BAY_LEVELS - 1 - self.level) as f32 * RACK_PITCH + UNIT_H / 2.0
    }

    /// Its box, in its bay's frame.
    fn bounds(&self) -> (Vec3, Vec3) {
        let (half, y) = (RACK_W / 2.0 - RACK_POST, self.mid());
        (Vec3::new(-half, y - UNIT_H / 2.0, BACK), Vec3::new(half, y + UNIT_H / 2.0, FRONT))
    }
}

/// A rack's box, in its bay's frame.
fn rack_bounds() -> (Vec3, Vec3) {
    (Vec3::new(-RACK_W / 2.0, 0.0, BACK), Vec3::new(RACK_W / 2.0, RACK_H, FRONT))
}

fn group_of(proc: &Proc) -> Group {
    (proc.kernel, procfs::rack_name(&proc.name, proc.kernel).to_string())
}

/// The base the racks of a room stand on: part of the room itself, as
/// it is there whether a bay is taken or not.
pub(super) fn bases(b: &mut Builder, assets: &Assets3d, l: &RoomLayout) {
    for bay in &l.bays {
        // Back to back, the bases of a row meet in its middle.
        let (min, max) = (
            Vec3::new(-BAY_PITCH / 2.0, 0.0, BACK - 0.05),
            Vec3::new(BAY_PITCH / 2.0, BASE_H, BAY_DEPTH / 2.0),
        );
        b.block_in(*bay, min, max, &assets.iron, false);
    }
}

/// A mesh of the given boxes, which is never empty: with nothing to show
/// it is one box of no size.
fn mesh_of(boxes: &[(Transform, [f32; 4])]) -> Mesh {
    match boxes {
        [] => boxes_mesh(&[(Transform::from_scale(Vec3::ZERO), [0.0; 4])]),
        _ => boxes_mesh(boxes),
    }
}

/// Makes the room rooted at `root` an engine room: its machines appear
/// with the next reading of the processes.
#[allow(clippy::too_many_arguments)]
pub(super) fn spawn(
    commands: &mut Commands,
    assets: &Assets3d,
    mesh_assets: &mut Assets<Mesh>,
    l: &RoomLayout,
    place: Place,
    root: Entity,
    meshes: Entity,
    slot: u32,
    own_solids: usize,
) {
    let (bodies, lamps) = (mesh_assets.add(mesh_of(&[])), mesh_assets.add(mesh_of(&[])));
    commands.entity(meshes).with_children(|p| {
        for mesh in [&bodies, &lamps] {
            // The meshes change, and with them what they take up.
            p.spawn((
                Mesh3d(mesh.clone()),
                MeshMaterial3d(assets.book.clone()),
                MeshTag::new(slot),
                NoFrustumCulling,
            ));
        }
    });
    commands.entity(root).insert(Engine {
        path: l.path.clone(),
        place,
        bays: l.bays.clone(),
        racks: l.bays.iter().map(|_| None).collect(),
        machines: (0..l.bays.len() * BAY_LEVELS).map(|_| None).collect(),
        own_solids,
        bodies,
        lamps,
        shown: meshes,
        seq: 0,
    });
}

/// Brings the engine rooms up to date with the latest reading of the
/// processes, and keeps those being read for as long as there is such a
/// room.
pub(super) fn run_engines(
    mut commands: Commands,
    time: Res<Time>,
    mut explorer: ResMut<Explorer>,
    mut rooms: Query<(Entity, &mut Engine, &mut Solids)>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    if rooms.is_empty() {
        return;
    }
    let _timing = crate::perf::span("run_engines");
    procfs::want();
    let snapshot = procfs::latest();
    let now = time.elapsed_secs();
    for (root, mut engine, mut solids) in &mut rooms {
        if engine.seq == snapshot.seq {
            continue;
        }
        let engine = &mut *engine;
        engine.seq = snapshot.seq;

        let at: HashMap<(u32, u64), usize> = engine
            .machines
            .iter()
            .enumerate()
            .filter_map(|(i, m)| Some((i, m.as_ref().filter(|m| m.dead_since.is_none())?)))
            .map(|(i, m)| ((m.proc.pid, m.proc.start), i))
            .collect();
        let mut seen = vec![false; engine.machines.len()];
        // Whether the racks and units themselves changed, not just their
        // lamps.
        let mut rebuilt = false;
        let mut homeless = 0;
        for proc in &snapshot.procs {
            let group = group_of(proc);
            if let Some(&i) = at.get(&(proc.pid, proc.start))
                && let Some(m) = engine.machines[i].as_mut()
            {
                let renamed = proc.name != m.proc.name;
                m.proc = proc.clone();
                if engine.racks[i / BAY_LEVELS].as_ref().is_some_and(|r| r.group == group) {
                    seen[i] = true;
                    if renamed {
                        furnish(&mut commands, engine.place.compose(engine.bays[i / BAY_LEVELS]), m);
                    }
                    continue;
                }
                // It has become another program, which belongs in another
                // rack: out of this one, and in again like a new process.
                commands.entity(m.item).despawn();
                if let Some((light, _)) = m.light {
                    commands.entity(light).despawn();
                }
                engine.machines[i] = None;
                rebuilt = true;
            }
            // Into a rack of its name that has room, or else a new rack in
            // a free bay: programs from the entrance on, the kernel's
            // threads from the far end.
            let levels = |bay: usize| &engine.machines[bay * BAY_LEVELS..][..BAY_LEVELS];
            let room_in = |bay: &usize| {
                engine.racks[*bay].as_ref().is_some_and(|r| r.group == group) && levels(*bay).iter().any(|m| m.is_none())
            };
            let empty = |bay: &usize| engine.racks[*bay].is_none();
            let bays = 0..engine.bays.len();
            let bay = if proc.kernel {
                bays.clone().rev().find(room_in).or_else(|| bays.rev().find(empty))
            } else {
                bays.clone().find(room_in).or_else(|| bays.clone().find(empty))
            };
            let Some(bay) = bay else {
                homeless += 1;
                continue;
            };
            let level = levels(bay).iter().position(|m| m.is_none()).unwrap_or(0);
            let frame = engine.place.compose(engine.bays[bay]);
            if engine.racks[bay].is_none() {
                // Over the front edge, so those of racks back to back are
                // apart.
                let anchor = frame.apply(Vec3::new(0.0, RACK_H + 0.16, FRONT - 0.1));
                let label = spawn_label(&mut commands, &engine.path, anchor, group.1.clone(), LabelStyle::Plate);
                engine.racks[bay] = Some(Rack { group, label });
            }
            let mut m = Machine {
                proc: proc.clone(),
                level,
                dead_since: None,
                item: commands.spawn(ChildOf(root)).id(),
                light: None,
            };
            furnish(&mut commands, frame, &mut m);
            let i = bay * BAY_LEVELS + level;
            seen[i] = true;
            engine.machines[i] = Some(m);
            rebuilt = true;
        }
        // Those that have exited go dark, and are taken out later.
        for (i, _) in seen.iter().enumerate().filter(|(_, seen)| !**seen) {
            let Some(m) = engine.machines[i].as_mut() else {
                continue;
            };
            match m.dead_since {
                None => m.dead_since = Some(now),
                Some(since) if now - since > DEAD_KEEP => {
                    commands.entity(m.item).despawn();
                    if let Some((light, _)) = m.light {
                        commands.entity(light).despawn();
                    }
                    engine.machines[i] = None;
                }
                Some(_) => continue,
            }
            rebuilt = true;
        }
        // Racks with nothing left in them go too.
        for (rack, machines) in engine.racks.iter_mut().zip(engine.machines.chunks(BAY_LEVELS)) {
            if machines.iter().all(|m| m.is_none())
                && let Some(rack) = rack.take()
            {
                commands.entity(rack.label).despawn();
                rebuilt = true;
            }
        }

        // The green lamps' lights, where the lamps have changed.
        for (bay, machines) in engine.bays.iter().zip(engine.machines.chunks_mut(BAY_LEVELS)) {
            for m in machines.iter_mut().flatten() {
                shine(&mut commands, engine.shown, *bay, m);
            }
        }

        let standing = || engine.bays.iter().copied().zip(engine.machines.chunks(BAY_LEVELS));
        if rebuilt {
            solids.0.truncate(engine.own_solids);
            let mut boxes = Vec::new();
            for (bay, machines) in standing().filter(|(_, machines)| machines.iter().any(|m| m.is_some())) {
                let (min, max) = rack_bounds();
                solids.0.push(engine.place.compose(bay).boxed(min, max));
                rack(&mut boxes, bay);
                for m in machines.iter().flatten() {
                    body(&mut boxes, bay, m);
                }
            }
            if let Some(mut mesh) = meshes.get_mut(&engine.bodies) {
                *mesh = mesh_of(&boxes);
            }
        }
        let mut boxes = Vec::new();
        for (bay, machines) in standing() {
            for m in machines.iter().flatten() {
                lights(&mut boxes, bay, m, snapshot.mem_total);
            }
        }
        if let Some(mut mesh) = meshes.get_mut(&engine.lamps) {
            *mesh = mesh_of(&boxes);
        }

        // More racks than bays: the room is laid out again for as many as
        // there are now.
        if homeless > 0 {
            explorer.relayout(&engine.path);
        }
    }
}

/// Gives a machine the box the player looks at, for its unit as it now is.
/// `frame` is its bay's, in world space.
fn furnish(commands: &mut Commands, frame: Place, m: &mut Machine) {
    let (min, max) = m.bounds();
    commands.entity(m.item).insert(Interactable {
        kind: InteractKind::Process,
        entry: FsEntry {
            name: m.proc.name.clone(),
            path: PathBuf::from(format!("/proc/{}", m.proc.pid)),
            kind: EntryKind::Dir,
            is_symlink: false,
            broken_link: false,
            size: 0,
            child_count: None,
            modified: None,
            readonly: true,
            executable: false,
        },
        // A little proud of the rack, so it is the unit that is looked at.
        bounds: frame.boxed(min, max + Vec3::Z * 0.02),
    });
}

/// A box of a rack or a unit, given by its corners in the bay's frame.
fn piece(boxes: &mut Vec<(Transform, [f32; 4])>, bay: Place, min: Vec3, max: Vec3, color: [f32; 4]) {
    boxes.push((
        Transform::from_translation(bay.apply((min + max) / 2.0))
            .with_rotation(bay.rotation())
            .with_scale(max - min),
        color,
    ));
}

/// A rack: a post on either side and a plate on top.
fn rack(boxes: &mut Vec<(Transform, [f32; 4])>, bay: Place) {
    let steel = Color::srgb(0.13, 0.135, 0.14).to_linear().to_f32_array();
    let half = RACK_W / 2.0;
    for x in [-half, half - RACK_POST] {
        piece(boxes, bay, Vec3::new(x, 0.0, BACK), Vec3::new(x + RACK_POST, RACK_H - RACK_POST, FRONT), steel);
    }
    piece(boxes, bay, Vec3::new(-half, RACK_H - RACK_POST, BACK), Vec3::new(half, RACK_H, FRONT), steel);
}

/// Where on a unit's front its two bars are: the processor's and the
/// memory's, each as x and y ranges.
fn bars(m: &Machine) -> [(f32, f32, f32, f32); 2] {
    [BAR_OFFSET, -BAR_OFFSET].map(|off| {
        let y = m.mid() + off;
        (BAR_X.0, BAR_X.1, y - BAR_H / 2.0, y + BAR_H / 2.0)
    })
}

/// The unit of a machine: its body, and the slots its bars fill.
fn body(boxes: &mut Vec<(Transform, [f32; 4])>, bay: Place, m: &Machine) {
    let shell = if m.dead_since.is_some() {
        Color::srgb(0.035, 0.035, 0.04)
    } else if m.proc.kernel {
        Color::srgb(0.15, 0.16, 0.17)
    } else {
        // By the program's name, so its processes look alike.
        Color::hsl(layout::hash01(&m.proc.name, 31) * 360.0, 0.3, 0.22)
    };
    let (min, max) = m.bounds();
    piece(boxes, bay, min, max, shell.to_linear().to_f32_array());
    for (x0, x1, y0, y1) in bars(m) {
        piece(boxes, bay, Vec3::new(x0, y0, FRONT), Vec3::new(x1, y1, FRONT + 0.006), [0.004, 0.004, 0.004, 1.0]);
    }
}

/// How much of its bar the memory a process holds fills (see the module
/// docs), from 0 to 1.
fn memory_share(rss: u64, total: u64) -> f32 {
    let mib = |bytes: u64| (bytes as f32 / (1024.0 * 1024.0)).max(1.0);
    (mib(rss).log2() / mib(total).log2().max(1.0)).clamp(0.0, 1.0)
}

/// Whether a machine's process is at work, which is when its lamp is
/// green: it has used more than [`BUSY`] of a processor over the last
/// reading, or is running this instant. Not if it has exited, is stopped
/// or is a zombie.
fn at_work(m: &Machine) -> bool {
    let state = m.proc.state;
    m.dead_since.is_none() && !matches!(state, 'T' | 't' | 'Z' | 'X' | 'x') && (m.proc.cpu > BUSY || state == 'R')
}

/// Brings the light of a machine's status lamp up to date with the lamp:
/// a point light a little in front of it, among the room's meshes
/// (`shown`), while the lamp is green, and none otherwise.
fn shine(commands: &mut Commands, shown: Entity, bay: Place, m: &mut Machine) {
    if !at_work(m) {
        if let Some((light, _)) = m.light.take() {
            commands.entity(light).despawn();
        }
        return;
    }
    let (color, level, _) = lamp(m);
    if m.light.is_some_and(|(_, was)| was == level) {
        return;
    }
    let light = m.light.map_or_else(|| commands.spawn(ChildOf(shown)).id(), |(light, _)| light);
    m.light = Some((light, level));
    commands.entity(light).insert((
        PointLight {
            color: Color::linear_rgb(color[0], color[1], color[2]),
            intensity: LIGHT_LUMENS * level,
            range: LIGHT_RANGE,
            ..default()
        },
        Transform::from_translation(bay.apply(Vec3::new(LAMP_X, m.mid(), FRONT + LIGHT_OUT))),
    ));
}

/// What a machine's status lamp is like right now.
fn lamp(m: &Machine) -> Lamp {
    let busy = m.proc.cpu.clamp(0.0, 1.0);
    match m.proc.state {
        _ if m.dead_since.is_some() => ([0.01, 0.01, 0.01], 1.0, 1.0),
        'T' | 't' => ([1.0, 0.05, 0.03], 1.0, GLOW_ALPHA),
        'Z' | 'X' | 'x' => ([0.85, 0.85, 1.0], 1.0, FLICKER_ALPHA),
        _ if at_work(m) => ([0.08, 1.0, 0.2], 0.45 + 0.55 * busy.sqrt(), GLOW_ALPHA),
        'D' => ([0.12, 0.4, 1.0], 1.0, BLINK_ALPHA),
        'I' => ([0.3, 0.4, 0.6], 0.1, GLOW_ALPHA),
        'S' => ([1.0, 0.38, 0.03], 0.3, GLOW_ALPHA),
        _ => ([0.4, 0.4, 0.4], 0.3, GLOW_ALPHA),
    }
}

/// What glows on a machine: its status lamp, and as much of its bars as
/// the processor time it has used and the memory it holds fill.
fn lights(boxes: &mut Vec<(Transform, [f32; 4])>, bay: Place, m: &Machine, mem_total: u64) {
    let dead = m.dead_since.is_some();
    let busy = m.proc.cpu.clamp(0.0, 1.0);
    let (color, level, glow) = lamp(m);
    let lamp = [color[0] * level, color[1] * level, color[2] * level, glow];
    let (half, y) = (LAMP_SIZE / 2.0, m.mid());
    piece(boxes, bay, Vec3::new(LAMP_X - half, y - half, FRONT), Vec3::new(LAMP_X + half, y + half, FRONT + 0.02), lamp);
    if dead {
        return;
    }
    // Orange for the processor, teal for the memory.
    let fills = [(busy, [1.0, 0.45, 0.1, GLOW_ALPHA]), (memory_share(m.proc.rss, mem_total), [0.08, 0.7, 0.65, GLOW_ALPHA])];
    for ((x0, x1, y0, y1), (share, color)) in bars(m).into_iter().zip(fills) {
        if share >= 0.01 {
            let to = x0 + (x1 - x0) * share;
            piece(boxes, bay, Vec3::new(x0, y0, FRONT), Vec3::new(to, y1, FRONT + 0.012), color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn units_are_flat_and_fit_their_rack() {
        let (width, depth) = (RACK_W - 2.0 * RACK_POST, FRONT - BACK);
        assert!(UNIT_H < width / 1.5 && UNIT_H < depth / 1.5);
        assert!(UNIT_H < RACK_PITCH);
        // What is on the front fits on it.
        assert!(LAMP_X - LAMP_SIZE / 2.0 > -width / 2.0 && LAMP_X + LAMP_SIZE / 2.0 < BAR_X.0);
        assert!(BAR_X.1 < width / 2.0);
        assert!(BAR_OFFSET + BAR_H / 2.0 < UNIT_H / 2.0 && BAR_OFFSET > BAR_H / 2.0);
    }

    #[test]
    fn memory_bar_is_logarithmic() {
        let total = 16 << 30;
        assert_eq!(memory_share(0, total), 0.0);
        assert_eq!(memory_share(1 << 20, total), 0.0);
        assert_eq!(memory_share(total, total), 1.0);
        assert_eq!(memory_share(2 * total, total), 1.0);
        // 128 MiB is half way from 1 MiB to 16 GiB.
        assert!((memory_share(128 << 20, total) - 0.5).abs() < 1e-3);
    }
}

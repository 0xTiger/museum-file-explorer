//! Streams library rooms in and out around the player.
//!
//! Rooms are cells connected by doorways (portals). The "known" rooms are
//! those reachable from the room the player is in by walking through
//! doorways that are all within `DESPAWN_DIST` of the player, in any
//! direction: children, the parent, siblings, grandchildren and so on.
//! Placements are derived from the layout rules by chaining doorways; rooms
//! far apart in the tree may overlap, which is ignored. Known rooms reached
//! through doorways within `SPAWN_DIST` get spawned as geometry, and rooms
//! that are no longer known are despawned.
//!
//! Each frame, the doorways are followed from the current room again, this
//! time narrowing the visible part of the screen at each doorway, and only
//! the rooms seen this way are drawn. A room's entrance corridor is a cell of
//! its own between two doorways (one in the parent's wall, one in the
//! room's), so a doorway seen at a slant shows the corridor but not the room
//! behind it.
//!
//! Only the current room and its ancestors are built with all their floors;
//! other rooms get their ground floor only: children on neighbouring floors
//! of a multi-floor room are stacked above each other, and a tall child
//! would otherwise reach into the one above.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

use crate::fsread::FsEntry;
use crate::layout::{self, *};
use crate::player::{EYE_HEIGHT, Player};

const SPAWN_DIST: f32 = 28.0;
const DESPAWN_DIST: f32 = 40.0;
const SPAWNS_PER_FRAME: usize = 2;
/// Directory listings read per frame while exploring the known rooms.
const LAYOUTS_PER_FRAME: usize = 2;
/// Most rooms known at once.
const MAX_ROOMS: usize = 64;
/// Most doorways followed in a row when deciding what is visible (two per
/// room: either end of its corridor).
const MAX_PORTAL_DEPTH: usize = 16;
/// Closer than this to a doorway, it doesn't narrow the view: the camera is
/// (nearly) in it, where projecting it is unreliable.
const PORTAL_NEAR: f32 = 0.5;
const ENTRY_NOTE_Z: f32 = 1.5;
/// Width of a door frame's side posts.
const FRAME_W: f32 = 0.14;
/// Thickness of the gallery floors.
const SLAB_T: f32 = 0.15;

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VisibleRooms>()
            .init_resource::<PortalDebug>()
            .add_systems(Startup, setup_assets)
            .add_systems(
                Update,
                (detect_current, refresh_known, stream_rooms, cull_rooms)
                    .chain()
                    .in_set(WorldSystems),
            );
    }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct WorldSystems;

#[derive(Resource)]
pub struct Explorer {
    /// The room the player is currently in.
    pub current: PathBuf,
    pub show_hidden: bool,
    /// Ancestors of the start directory: always shown as rooms, even if hidden.
    always_show: HashSet<PathBuf>,
    /// World placement of every known room.
    pub places: HashMap<PathBuf, Place>,
    /// For each known room, the distance from the player to the furthest
    /// doorway on the way there from the current room.
    dists: HashMap<PathBuf, f32>,
    /// Doorways leading out of each known room and corridor.
    portals: HashMap<Cell, Vec<Portal>>,
    layouts: HashMap<PathBuf, Arc<RoomLayout>>,
    spawned: HashMap<PathBuf, Spawned>,
    despawn_all: bool,
}

/// A spawned room's entities and the number of floors it was built with.
struct Spawned {
    root: Entity,
    /// Parent of the room's meshes, hidden when the room can't be seen.
    meshes: Entity,
    /// Parent of the entrance corridor's meshes, likewise.
    corridor: Entity,
    /// Parent of the room's lights.
    lights: Entity,
    floors: usize,
}

/// A space the camera can see through doorways: a room, or the entrance
/// corridor leading into it from its parent.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Cell {
    Room(PathBuf),
    Corridor(PathBuf),
}

impl Cell {
    fn path(&self) -> &Path {
        match self {
            Cell::Room(p) | Cell::Corridor(p) => p,
        }
    }
}

/// A doorway between two cells, as seen from one of them.
struct Portal {
    /// The cell on the other side.
    to: Cell,
    /// World-space corners of the opening, on a wall's inner surface.
    corners: [Vec3; 4],
    /// Normal pointing back into the cell the doorway leads out of.
    inward: Vec3,
}

impl Portal {
    fn bounds(&self) -> Aabb {
        corners_aabb(&self.corners)
    }
}

fn corners_aabb(corners: &[Vec3]) -> Aabb {
    let (min, max) = corners
        .iter()
        .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), c| (lo.min(*c), hi.max(*c)));
    Aabb { min, max }
}

/// World-space corners of a doorway centred at `p` (local, on the floor) in a
/// wall facing along `normal` (local), in a room placed at `place`.
fn doorway_corners(place: Place, p: Vec3, normal: Vec3) -> [Vec3; 4] {
    let side = Vec3::new(normal.z, 0.0, -normal.x) * (DOOR_W / 2.0);
    let up = Vec3::Y * DOOR_H;
    [p - side, p + side, p + side + up, p - side + up].map(|c| place.apply(c))
}

/// Records the doorways between a parent room and the child behind `door`:
/// the one in the parent's wall, between the parent and the child's
/// corridor, and the child's own entrance, between the corridor and the
/// child. Returns the distance from `pos` to the parent's doorway.
fn link_child(
    portals: &mut HashMap<Cell, Vec<Portal>>,
    parent: &Path,
    parent_place: Place,
    door: &Door,
    pos: Vec3,
) -> f32 {
    let child = &door.entry.path;
    let child_place = parent_place.compose(door.child_place);
    let (room, corridor) = (Cell::Room(child.clone()), Cell::Corridor(child.clone()));
    let mut add = |a: Cell, b: Cell, corners: [Vec3; 4], into_a: Vec3| {
        portals.entry(a.clone()).or_default().push(Portal {
            to: b.clone(),
            corners,
            inward: into_a,
        });
        portals.entry(b).or_default().push(Portal {
            to: a,
            corners,
            inward: -into_a,
        });
    };
    let outer = doorway_corners(parent_place, door.point, door.outward);
    let outward = Place::rotate(parent_place.quarter, door.outward);
    add(Cell::Room(parent.to_path_buf()), corridor.clone(), outer, -outward);
    // The child's entrance is at its local origin, facing +z (into the corridor).
    let inner = doorway_corners(child_place, Vec3::ZERO, Vec3::Z);
    let into_corridor = Place::rotate(child_place.quarter, Vec3::Z);
    add(corridor, room, inner, into_corridor);
    corners_aabb(&outer).distance(pos)
}

/// On the root of the current room and its parent and children. Rooms
/// further away may overlap the current one (see the module docs), so only
/// these collide, carry the player, can be looked at and become current.
#[derive(Component)]
pub struct Nearby;

/// Whether `path` is the current room `cur`, its parent or a child.
fn is_nearby(cur: &Path, path: &Path) -> bool {
    path == cur || cur.parent() == Some(path) || path.parent() == Some(cur)
}

/// Data for the debug view (see `debug.rs`), filled in by `cull_rooms`
/// while `on`.
#[derive(Resource, Default)]
pub struct PortalDebug {
    pub on: bool,
    /// Doorways looked through this frame, and whether each leads into a
    /// room (else into a corridor).
    pub doorways: Vec<([Vec3; 4], bool)>,
    pub loaded: usize,
    pub rooms: usize,
    pub corridors: usize,
}

/// Rooms the camera can currently see into.
#[derive(Resource, Default)]
pub struct VisibleRooms(pub HashSet<PathBuf>);

impl Explorer {
    pub fn new(start: PathBuf) -> Self {
        let mut e = Explorer {
            current: start.clone(),
            show_hidden: false,
            always_show: HashSet::new(),
            places: HashMap::new(),
            dists: HashMap::new(),
            portals: HashMap::new(),
            layouts: HashMap::new(),
            spawned: HashMap::new(),
            despawn_all: false,
        };
        e.restart(start);
        e
    }

    /// Starts over with `start` as the room at the world origin.
    pub fn restart(&mut self, start: PathBuf) {
        self.always_show = start.ancestors().map(Path::to_path_buf).collect();
        self.current = start.clone();
        self.places.clear();
        self.places.insert(start, Place::IDENTITY);
        self.reload();
    }

    /// Forgets cached listings and rebuilds all geometry in place.
    pub fn reload(&mut self) {
        self.layouts.clear();
        self.despawn_all = true;
    }

    pub fn layout(&mut self, path: &Path) -> Arc<RoomLayout> {
        if let Some(l) = self.layouts.get(path) {
            return l.clone();
        }
        let l = Arc::new(layout::compute(path, self.show_hidden, &self.always_show));
        self.layouts.insert(path.to_path_buf(), l.clone());
        l
    }

    pub fn cached_layout(&self, path: &Path) -> Option<&Arc<RoomLayout>> {
        self.layouts.get(path)
    }

    /// Floors a known room should be built with (see the module docs).
    fn floors_for(&self, path: &Path, l: &RoomLayout) -> usize {
        if self.current.starts_with(path) {
            l.floors
        } else {
            1
        }
    }

    pub fn set_current(&mut self, path: PathBuf) {
        self.current = path;
    }
}

/// Root entity of a spawned room.
#[derive(Component)]
pub struct RoomGeom;

/// World-space collision boxes of a room.
#[derive(Component)]
pub struct Solids(pub Vec<Aabb>);

/// World-space surfaces the player can stand on.
#[derive(Component)]
pub struct Ground(pub Vec<Surface>);

/// Something the player can look at.
#[derive(Component)]
pub struct Interactable {
    pub kind: InteractKind,
    pub entry: FsEntry,
    pub bounds: Aabb,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InteractKind {
    Book,
    Doorway,
}

/// A screen-space label that follows a point in the world.
#[derive(Component)]
pub struct WorldLabel {
    pub anchor: Vec3,
    pub room: PathBuf,
}

#[derive(Resource)]
struct Assets3d {
    floor: Handle<StandardMaterial>,
    wall: Handle<StandardMaterial>,
    ceiling: Handle<StandardMaterial>,
    wood: Handle<StandardMaterial>,
    trim: Handle<StandardMaterial>,
    lamp: Handle<StandardMaterial>,
    /// White material for books; their colours come from vertex colours.
    book: Handle<StandardMaterial>,
}

fn setup_assets(
    mut commands: Commands,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    let mut mat = |color: Color, roughness: f32| {
        materials.add(StandardMaterial {
            base_color: color,
            perceptual_roughness: roughness,
            ..default()
        })
    };
    let assets = Assets3d {
        floor: mat(Color::srgb(0.36, 0.24, 0.15), 0.7),
        wall: mat(Color::srgb(0.80, 0.74, 0.62), 0.95),
        ceiling: mat(Color::srgb(0.30, 0.27, 0.24), 0.95),
        wood: mat(Color::srgb(0.25, 0.15, 0.08), 0.6),
        trim: mat(Color::srgb(0.18, 0.10, 0.05), 0.6),
        lamp: Handle::default(),
        book: mat(Color::WHITE, 0.85),
    };
    let assets = Assets3d {
        lamp: materials.add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.9, 0.7),
            emissive: LinearRgba::rgb(6.0, 4.5, 2.5),
            ..default()
        }),
        ..assets
    };
    commands.insert_resource(assets);
    commands.insert_resource(GlobalAmbientLight {
        color: Color::srgb(1.0, 0.92, 0.8),
        brightness: 350.0,
        ..default()
    });
    commands.insert_resource(ClearColor(Color::srgb(0.02, 0.02, 0.03)));
}

fn room_walkable(l: &RoomLayout, place: Place, floors: usize) -> [Aabb; 2] {
    l.walkable_local(floors).map(|(a, b)| place.aabb(a, b))
}

fn feet(player: &Transform) -> Vec3 {
    player.translation - Vec3::Y * EYE_HEIGHT
}

/// Switches the current room when the player walks into another known room.
fn detect_current(mut explorer: ResMut<Explorer>, player: Single<&Transform, With<Player>>) {
    let pos = feet(&player);
    let inside = |explorer: &Explorer, path: &Path| {
        let (Some(l), Some(place)) = (explorer.cached_layout(path), explorer.places.get(path))
        else {
            return false;
        };
        let floors = explorer.spawned.get(path).map_or(l.floors, |s| s.floors);
        room_walkable(l, *place, floors)
            .iter()
            .any(|b| b.contains_xz(pos) && pos.y >= b.min.y - 0.3 && pos.y < b.max.y)
    };
    if inside(&explorer, &explorer.current) {
        return;
    }
    let found = explorer
        .places
        .keys()
        .find(|p| {
            is_nearby(&explorer.current, p) && explorer.spawned.contains_key(*p) && inside(&explorer, p)
        })
        .cloned();
    if let Some(p) = found {
        explorer.set_current(p);
    }
}

/// Finds the known rooms, nearest first: those reachable from the current
/// room through doorways within `DESPAWN_DIST` of the player, with their
/// placements and the doorways between them. The directory listings needed
/// to look further are read a few per frame.
fn refresh_known(mut explorer: ResMut<Explorer>, player: Single<&Transform, With<Player>>) {
    let pos = feet(&player);
    let explorer = &mut *explorer;
    let cur = explorer.current.clone();
    let cur_place = explorer.places.get(&cur).copied().unwrap_or(Place::IDENTITY);
    explorer.layout(&cur);

    let mut places = HashMap::new();
    let mut dists = HashMap::new();
    let mut portals: HashMap<Cell, Vec<Portal>> = HashMap::new();
    let mut reads = LAYOUTS_PER_FRAME;
    // Rooms found but not yet visited: (distance, room, placement).
    let mut frontier = vec![(0.0f32, cur, cur_place)];
    while places.len() < MAX_ROOMS {
        let Some(i) = (0..frontier.len()).min_by(|&a, &b| frontier[a].0.total_cmp(&frontier[b].0))
        else {
            break;
        };
        let (dist, path, place) = frontier.swap_remove(i);
        places.insert(path.clone(), place);
        dists.insert(path.clone(), dist);

        let mut layout = |explorer: &mut Explorer, p: &Path| {
            if let Some(l) = explorer.layouts.get(p) {
                Some(l.clone())
            } else if dist < SPAWN_DIST && reads > 0 {
                reads -= 1;
                Some(explorer.layout(p))
            } else {
                None
            }
        };
        let Some(l) = layout(explorer, &path) else {
            continue;
        };
        let floors = explorer.floors_for(&path, &l);
        for door in l.doors.iter().filter(|d| d.floor < floors) {
            let child = &door.entry.path;
            if !places.contains_key(child) {
                let d = dist.max(link_child(&mut portals, &path, place, door, pos));
                if d < DESPAWN_DIST {
                    frontier.push((d, child.clone(), place.compose(door.child_place)));
                }
            }
        }
        if let Some(parent) = path.parent().filter(|p| l.has_entrance && !places.contains_key(*p))
            && let Some(pl) = layout(explorer, parent)
            && let Some(door) = pl.door_to(&path)
        {
            let parent_place = place.compose(door.child_place.inverse());
            let d = dist.max(link_child(&mut portals, parent, parent_place, door, pos));
            if d < DESPAWN_DIST {
                frontier.push((d, parent.to_path_buf(), parent_place));
            }
        }
    }
    explorer.places = places;
    explorer.dists = dists;
    explorer.portals = portals;
}

fn stream_rooms(
    mut commands: Commands,
    mut explorer: ResMut<Explorer>,
    assets: Res<Assets3d>,
    mut meshes: ResMut<Assets<Mesh>>,
    labels: Query<(Entity, &WorldLabel)>,
) {
    let explorer = &mut *explorer;

    // Despawn rooms that are no longer known, built with the wrong number
    // of floors, or everything after a reload.
    let despawn_all = std::mem::take(&mut explorer.despawn_all);
    let gone: HashSet<PathBuf> = explorer
        .spawned
        .iter()
        .filter(|(path, s)| {
            despawn_all
                || !explorer.places.contains_key(*path)
                || explorer
                    .layouts
                    .get(*path)
                    .is_none_or(|l| s.floors != explorer.floors_for(path, l))
        })
        .map(|(path, _)| path.clone())
        .collect();
    for path in &gone {
        if let Some(s) = explorer.spawned.remove(path) {
            commands.entity(s.root).despawn();
        }
    }
    for (e, label) in &labels {
        if gone.contains(&label.room) {
            commands.entity(e).despawn();
        }
    }

    // Spawn known rooms close to the player, nearest first.
    let mut candidates: Vec<(f32, &PathBuf)> = explorer
        .dists
        .iter()
        .filter(|(p, d)| {
            **d < SPAWN_DIST && !explorer.spawned.contains_key(*p) && explorer.layouts.contains_key(*p)
        })
        .map(|(p, d)| (*d, p))
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let chosen: Vec<PathBuf> = candidates
        .into_iter()
        .take(SPAWNS_PER_FRAME)
        .map(|(_, p)| p.clone())
        .collect();

    for path in chosen {
        let layout = explorer.layout(&path);
        let floors = explorer.floors_for(&path, &layout);
        let place = explorer.places[&path];
        let s = spawn_room(&mut commands, &assets, &mut meshes, &layout, place, floors);
        explorer.spawned.insert(path, s);
    }
}

/// Shows only the rooms the camera can see into: starting from the current
/// room, follows each doorway that is in front of the camera, narrowing the
/// visible screen rectangle to the doorway's on-screen extent, until the
/// rectangle is empty. Also marks the `Nearby` rooms, whose lights stay on
/// regardless of view, so lighting doesn't change as you turn.
fn cull_rooms(
    mut commands: Commands,
    explorer: Res<Explorer>,
    camera: Single<(&Camera, &Transform), With<Player>>,
    mut visible: ResMut<VisibleRooms>,
    mut visibility: Query<&mut Visibility>,
    nearby: Query<Has<Nearby>>,
    mut debug: ResMut<PortalDebug>,
) {
    let debug = &mut *debug;
    debug.doorways.clear();
    let (camera, tf) = *camera;
    let eye = tf.translation;
    let clip_from_world = camera.clip_from_view() * tf.to_matrix().inverse();

    // Start in the current room, or its corridor if the camera is in that.
    let cur = explorer.current.as_path();
    let in_corridor = explorer.cached_layout(cur).zip(explorer.places.get(cur)).is_some_and(
        |(l, place)| l.has_entrance && room_walkable(l, *place, 1)[1].contains_xz(eye),
    );
    let start = if in_corridor {
        Cell::Corridor(cur.to_path_buf())
    } else {
        Cell::Room(cur.to_path_buf())
    };
    let mut seen = HashSet::new();
    let mut stack = vec![(start, Vec2::NEG_ONE, Vec2::ONE, 0)];
    while let Some((cell, lo, hi, depth)) = stack.pop() {
        if depth < MAX_PORTAL_DEPTH {
            for portal in explorer.portals.get(&cell).into_iter().flatten() {
                if seen.contains(&portal.to) || !explorer.spawned.contains_key(portal.to.path()) {
                    continue;
                }
                let window = if portal.bounds().distance(eye) < PORTAL_NEAR {
                    Some((lo, hi))
                } else if (eye - portal.bounds().center()).dot(portal.inward) <= 0.0 {
                    // Seen from behind.
                    None
                } else {
                    screen_rect(clip_from_world, &portal.corners)
                        .map(|(a, b)| (a.max(lo), b.min(hi)))
                };
                if let Some((a, b)) = window
                    && a.x < b.x
                    && a.y < b.y
                {
                    if debug.on {
                        debug.doorways.push((portal.corners, matches!(portal.to, Cell::Room(_))));
                    }
                    stack.push((portal.to.clone(), a, b, depth + 1));
                }
            }
        }
        seen.insert(cell);
    }

    let show = |on: bool| if on { Visibility::Inherited } else { Visibility::Hidden };
    for (path, s) in &explorer.spawned {
        if let Ok(mut v) = visibility.get_mut(s.meshes) {
            v.set_if_neq(show(seen.contains(&Cell::Room(path.clone()))));
        }
        if let Ok(mut v) = visibility.get_mut(s.corridor) {
            v.set_if_neq(show(seen.contains(&Cell::Corridor(path.clone()))));
        }
        let near = is_nearby(cur, path);
        if let Ok(mut v) = visibility.get_mut(s.lights) {
            v.set_if_neq(show(near));
        }
        match nearby.get(s.root) {
            Ok(false) if near => {
                commands.entity(s.root).insert(Nearby);
            }
            Ok(true) if !near => {
                commands.entity(s.root).remove::<Nearby>();
            }
            _ => {}
        }
    }
    if debug.on {
        debug.loaded = explorer.spawned.len();
        debug.corridors = seen.iter().filter(|c| matches!(c, Cell::Corridor(_))).count();
        debug.rooms = seen.len() - debug.corridors;
    }
    let rooms: HashSet<PathBuf> = seen
        .into_iter()
        .filter_map(|c| match c {
            Cell::Room(p) => Some(p),
            Cell::Corridor(_) => None,
        })
        .collect();
    if visible.0 != rooms {
        visible.0 = rooms;
    }
}

/// Screen extent (NDC min/max) of a convex polygon, clipped against the
/// camera plane so parts behind the camera don't wrap around. `None` if it
/// is entirely behind the camera.
fn screen_rect(clip_from_world: Mat4, corners: &[Vec3; 4]) -> Option<(Vec2, Vec2)> {
    const MIN_W: f32 = 1e-3;
    let clip = corners.map(|c| clip_from_world * c.extend(1.0));
    let (mut lo, mut hi) = (Vec2::MAX, Vec2::MIN);
    let mut add = |p: Vec4| {
        let ndc = p.xy() / p.w;
        lo = lo.min(ndc);
        hi = hi.max(ndc);
    };
    for i in 0..4 {
        let (a, b) = (clip[i], clip[(i + 1) % 4]);
        if a.w > MIN_W {
            add(a);
        }
        if (a.w > MIN_W) != (b.w > MIN_W) {
            add(a.lerp(b, (MIN_W - a.w) / (b.w - a.w)));
        }
    }
    (lo.x <= hi.x).then_some((lo, hi))
}

/// Collects the pieces of a room before spawning them.
struct Builder {
    place: Place,
    meshes: Vec<(Transform, Handle<StandardMaterial>)>,
    /// Boxes of the entrance corridor, drawn separately (see `cull_rooms`).
    corridor: Vec<(Transform, Handle<StandardMaterial>)>,
    /// Whether `block` currently adds to `corridor`.
    in_corridor: bool,
    solids: Vec<Aabb>,
    labels: Vec<(Vec3, String)>,
}

impl Builder {
    /// Adds a box given by room-local min/max corners.
    fn block(&mut self, min: Vec3, max: Vec3, mat: &Handle<StandardMaterial>, solid: bool) {
        let size = max - min;
        if size.min_element() <= 0.0 {
            return;
        }
        let target = if self.in_corridor { &mut self.corridor } else { &mut self.meshes };
        target.push((
            Transform::from_translation((min + max) / 2.0).with_scale(size),
            mat.clone(),
        ));
        if solid {
            self.solids.push(self.place.aabb(min, max));
        }
    }

    fn label(&mut self, local: Vec3, text: String) {
        self.labels.push((self.place.apply(local), text));
    }

    /// A railing along x (`along_x`) or z at `fixed`, between `from` and
    /// `to`, standing on height `y`. Without `end_posts` it can butt up
    /// against another railing's end without doubling its corner post.
    #[allow(clippy::too_many_arguments)]
    fn railing(
        &mut self,
        mat: &Handle<StandardMaterial>,
        y: f32,
        along_x: bool,
        fixed: f32,
        from: f32,
        to: f32,
        end_posts: bool,
    ) {
        let pt = |a: f32, h: f32, half: f32| {
            if along_x {
                Vec3::new(a, y + h, fixed + half)
            } else {
                Vec3::new(fixed + half, y + h, a)
            }
        };
        // Top rail, which also stands for the whole railing in collisions.
        self.block(pt(from, RAIL_H - 0.07, -0.05), pt(to, RAIL_H, 0.05), mat, false);
        let (lo, hi) = (pt(from, 0.0, -0.05), pt(to, RAIL_H, 0.05));
        self.solids.push(self.place.aabb(lo.min(hi), lo.max(hi)));
        // Balusters.
        let n = ((to - from) / 0.9).ceil().max(1.0) as usize;
        let posts = if end_posts { 0..=n } else { 1..=n.saturating_sub(1) };
        for i in posts {
            let a = from + (to - from) * i as f32 / n as f32;
            self.block(pt(a - 0.03, 0.0, -0.03), pt(a + 0.03, RAIL_H - 0.07, 0.03), mat, false);
        }
    }

    /// A wall running along x (`along_x`) or z, between `from` and `to`, with
    /// thickness spanning `fixed_min..fixed_max` on the other axis and
    /// doorway openings centred at `doors`. Walls taller than a door get a
    /// lintel above each opening; low strips (skirting) just stop at it.
    #[allow(clippy::too_many_arguments)]
    fn wall(
        &mut self,
        mat: &Handle<StandardMaterial>,
        y0: f32,
        height: f32,
        solid: bool,
        along_x: bool,
        fixed_min: f32,
        fixed_max: f32,
        from: f32,
        to: f32,
        doors: &[f32],
    ) {
        // Low strips (skirting) stop inside the door frame's posts rather
        // than flush with them, so no faces coincide.
        let half = if height > DOOR_H { DOOR_W / 2.0 } else { DOOR_W / 2.0 + FRAME_W / 2.0 };
        self.wall_cut(mat, y0, height, solid, along_x, fixed_min, fixed_max, from, to, doors, half);
    }

    /// One floor's band of a multi-floor room's wall, with that floor's
    /// doorways (`doors`), and the doorways of the floor above (`above`)
    /// given a threshold of `floor` material across the top of the band,
    /// so the gallery floor runs through the doorway instead of the wall's
    /// top showing there.
    #[allow(clippy::too_many_arguments)]
    fn wall_band(
        &mut self,
        mat: &Handle<StandardMaterial>,
        floor: &Handle<StandardMaterial>,
        y0: f32,
        height: f32,
        along_x: bool,
        fixed_min: f32,
        fixed_max: f32,
        from: f32,
        to: f32,
        doors: &[f32],
        above: &[f32],
    ) {
        if above.is_empty() {
            self.wall(mat, y0, height, true, along_x, fixed_min, fixed_max, from, to, doors);
            return;
        }
        let y1 = y0 + height - SLAB_T;
        self.wall(mat, y0, height - SLAB_T, true, along_x, fixed_min, fixed_max, from, to, doors);
        let half = DOOR_W / 2.0;
        self.wall_cut(mat, y1, SLAB_T, true, along_x, fixed_min, fixed_max, from, to, above, half);
        for c in above {
            let (lo, hi) = if along_x {
                (Vec3::new(c - half, y1, fixed_min), Vec3::new(c + half, y1 + SLAB_T, fixed_max))
            } else {
                (Vec3::new(fixed_min, y1, c - half), Vec3::new(fixed_max, y1 + SLAB_T, c + half))
            };
            self.block(lo, hi, floor, false);
        }
    }

    /// Like `wall`, with openings `2 * half` wide.
    #[allow(clippy::too_many_arguments)]
    fn wall_cut(
        &mut self,
        mat: &Handle<StandardMaterial>,
        y0: f32,
        height: f32,
        solid: bool,
        along_x: bool,
        fixed_min: f32,
        fixed_max: f32,
        from: f32,
        to: f32,
        doors: &[f32],
        half: f32,
    ) {
        let mut cuts: Vec<(f32, f32)> = doors.iter().map(|c| (c - half, c + half)).collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));

        let corners = |a: f32, c: f32, y0: f32, y1: f32| {
            if along_x {
                (Vec3::new(a, y0, fixed_min), Vec3::new(c, y1, fixed_max))
            } else {
                (Vec3::new(fixed_min, y0, a), Vec3::new(fixed_max, y1, c))
            }
        };

        let top = y0 + height;
        let mut start = from;
        for (c0, c1) in cuts {
            let (lo, hi) = corners(start, c0, y0, top);
            self.block(lo, hi, mat, solid);
            if height > DOOR_H {
                let (lo, hi) = corners(c0, c1, y0 + DOOR_H, top);
                self.block(lo, hi, mat, false);
            }
            start = c1;
        }
        let (lo, hi) = corners(start, to, y0, top);
        self.block(lo, hi, mat, solid);
    }
}

/// The static geometry of a room (boxes, collision boxes, labels) and the
/// positions of its lights, in room space.
fn build_room(assets: &Assets3d, l: &RoomLayout, place: Place, floors: usize) -> (Builder, Vec<Vec3>) {
    let top = room_height(floors);
    let mut b = Builder {
        place,
        meshes: Vec::new(),
        corridor: Vec::new(),
        in_corridor: false,
        solids: Vec::new(),
        labels: Vec::new(),
    };
    let hw = l.width / 2.0;
    let d = l.depth;
    let t = WALL_T;
    let wall = assets.wall.clone();
    let trim = assets.trim.clone();
    let wood = assets.wood.clone();

    // Floor and ceiling.
    b.block(
        Vec3::new(-hw - t, -0.1, -d - t),
        Vec3::new(hw + t, 0.0, t),
        &assets.floor,
        false,
    );
    b.block(
        Vec3::new(-hw - t, top, -d - t),
        Vec3::new(hw + t, top + 0.1, t),
        &assets.ceiling,
        false,
    );

    // Walls, one band per floor, with that floor's doorways.
    let doors = |w: Wall, floor: usize| -> Vec<f32> {
        l.doors
            .iter()
            .filter(|dr| dr.wall == w && dr.floor == floor)
            .map(|dr| if w == Wall::North { dr.point.x } else { dr.point.z })
            .collect()
    };
    let no_doors: Vec<f32> = vec![];
    let entrance: Vec<f32> = if l.has_entrance { vec![0.0] } else { vec![] };
    let has_stairs = l.has_stairs();
    // Stretches of the west wall that get skirting: not inside the stairwell.
    let (well_n, well_s) = (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF);
    let west_skirting: Vec<(f32, f32)> = if has_stairs {
        vec![(-d + 0.03, well_n - STAIR_WALL_T), (well_s + STAIR_WALL_T, -0.03)]
    } else {
        vec![(-d + 0.03, -0.03)]
    };
    for floor in 0..floors {
        let y0 = floor as f32 * FLOOR_H;
        let band = if floor + 1 == floors { top - y0 } else { FLOOR_H };
        let south = if floor == 0 { &entrance } else { &no_doors };
        let (north, east, west) = (
            doors(Wall::North, floor),
            doors(Wall::East, floor),
            doors(Wall::West, floor),
        );
        b.wall(&wall, y0, band, true, true, 0.0, t, -hw - t, hw + t, south);
        b.wall(&wall, y0, band, true, true, -d - t, -d, -hw - t, hw + t, &north);
        let above = |w: Wall| if floor + 1 < floors { doors(w, floor + 1) } else { vec![] };
        let fl = &assets.floor;
        b.wall_band(&wall, fl, y0, band, false, hw, hw + t, -d - t, t, &east, &above(Wall::East));
        b.wall_band(&wall, fl, y0, band, false, -hw - t, -hw, -d - t, t, &west, &above(Wall::West));

        // Skirting boards, interrupted at doorways. The side strips stop
        // short of the corners so they never share faces with the end
        // strips, and the west ones leave out the stairwell.
        let (k, sh) = (0.03, 0.12);
        b.wall(&trim, y0, sh, false, true, -k, 0.0, -hw, hw, south);
        b.wall(&trim, y0, sh, false, true, -d, -d + k, -hw, hw, &north);
        b.wall(&trim, y0, sh, false, false, hw - k, hw, -d + k, -k, &east);
        for &(from, to) in &west_skirting {
            let inside: Vec<f32> = west.iter().copied().filter(|z| *z > from && *z < to).collect();
            b.wall(&trim, y0, sh, false, false, -hw, -hw + k, from, to, &inside);
        }
    }

    if has_stairs {
        build_stairwell(&mut b, assets, l, floors, top);
    }
    // Galleries around the open centre on the upper floors.
    // Railings along the edges of the open centre; on the west side they
    // meet the stairwell's wall.
    let a = l.atrium_half();
    let (z_lo, z_hi) = (-d + GALLERY_W, -GALLERY_W);
    let west_rails = if has_stairs {
        let st = STAIR_WALL_T;
        vec![(z_lo, well_n - st), (well_s + st, z_hi)]
    } else {
        vec![(z_lo, z_hi)]
    };
    for floor in 1..floors {
        let y = floor as f32 * FLOOR_H;
        for (lo, hi) in l.gallery_slab_rects() {
            b.block(
                Vec3::new(lo.x, y - 0.15, lo.y),
                Vec3::new(hi.x, y, hi.y),
                &assets.floor,
                false,
            );
        }
        // The north and south railings stop at the side railings (0.05 is
        // half a rail's thickness) instead of overlapping them.
        b.railing(&trim, y, false, a, z_lo, z_hi, true);
        for &(from, to) in &west_rails {
            b.railing(&trim, y, false, -a, from, to, true);
        }
        b.railing(&trim, y, true, z_lo, -a + 0.05, a - 0.05, false);
        b.railing(&trim, y, true, z_hi, -a + 0.05, a - 0.05, false);
    }

    // Entrance corridor back to the parent.
    if l.has_entrance {
        // Only the stretch between this room's wall and the parent's wall:
        // the doorway openings themselves are formed by those walls, and
        // overlapping them would cause z-fighting.
        let cw = DOOR_W / 2.0;
        let (z0, z1) = (t, CORRIDOR_LEN - t);
        b.in_corridor = true;
        b.block(
            Vec3::new(-cw - t, -0.1, z0),
            Vec3::new(cw + t, 0.0, z1),
            &assets.floor,
            false,
        );
        b.block(
            Vec3::new(-cw - t, DOOR_H, z0),
            Vec3::new(cw + t, DOOR_H + 0.1, z1),
            &assets.ceiling,
            false,
        );
        b.block(Vec3::new(cw, 0.0, z0), Vec3::new(cw + t, DOOR_H, z1), &wall, true);
        b.block(Vec3::new(-cw - t, 0.0, z0), Vec3::new(-cw, DOOR_H, z1), &wall, true);
        b.in_corridor = false;
        let parent = l
            .path
            .parent()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "/".into());
        let parent = parent.trim_end_matches('/');
        b.label(
            Vec3::new(0.0, DOOR_H + 0.4, -0.3),
            format!("back to {parent}/"),
        );
    }

    // Door frames and signs for subfolders.
    for dr in l.doors.iter().filter(|dr| dr.floor < floors) {
        let side = Vec3::new(dr.outward.z, 0.0, -dr.outward.x).abs();
        let depth_axis = dr.outward.abs();
        let inward = -dr.outward * 0.06;
        for s in [-1.0, 1.0] {
            let c = dr.point + side * s * (DOOR_W / 2.0 + FRAME_W / 2.0) + inward;
            let half = side * (FRAME_W / 2.0) + depth_axis * 0.06;
            b.block(c - half, c + half + Vec3::Y * DOOR_H, &trim, false);
        }
        let c = dr.point + inward + Vec3::Y * (DOOR_H + 0.07);
        let half = side * (DOOR_W / 2.0 + 0.14) + depth_axis * 0.06 + Vec3::Y * 0.07;
        b.block(c - half, c + half, &trim, false);
        b.label(
            dr.point - dr.outward * 0.3 + Vec3::Y * (DOOR_H + 0.45),
            format!("{}/", dr.entry.name),
        );
    }

    // Bookcases. Pieces are described in the unit's own frame (front = +z)
    // and rotated into room space.
    for u in &l.units {
        let hu = UNIT_W / 2.0;
        let hd = u.kind.depth() / 2.0;
        let h = u.kind.height();
        let piece = |b: &mut Builder, min: Vec3, max: Vec3| {
            let (p0, p1) = (u.place.apply(min), u.place.apply(max));
            b.block(p0.min(p1), p0.max(p1), &wood, false);
        };
        for s in [-1.0, 1.0] {
            piece(
                &mut b,
                Vec3::new(s * hu - 0.02, 0.0, -hd),
                Vec3::new(s * hu + 0.02, h, hd),
            );
        }
        piece(&mut b, Vec3::new(-hu, h - 0.04, -hd), Vec3::new(hu, h, hd));
        match u.kind {
            UnitKind::Freestanding => {
                piece(&mut b, Vec3::new(-hu, 0.0, -0.012), Vec3::new(hu, h, 0.012));
            }
            UnitKind::Wall => {
                piece(&mut b, Vec3::new(-hu, 0.0, -hd), Vec3::new(hu, h, -hd + 0.024));
            }
        }
        for &y in u.kind.shelves() {
            piece(
                &mut b,
                Vec3::new(-hu, y - BOARD_T / 2.0, -hd),
                Vec3::new(hu, y + BOARD_T / 2.0, hd),
            );
        }
        let (p0, p1) = (
            u.place.apply(Vec3::new(-hu - 0.02, 0.0, -hd)),
            u.place.apply(Vec3::new(hu + 0.02, h, hd)),
        );
        b.solids.push(place.aabb(p0.min(p1), p0.max(p1)));
        if let Some(label) = &u.label {
            b.label(u.place.pos + Vec3::Y * (h + 0.25), label.clone());
        }
    }

    // Ceiling lamps, roughly one per 10 m of depth, each with a light just
    // below it.
    let lamp_count = ((d / 10.0).ceil() as usize).max(1);
    let mut lights = Vec::new();
    for i in 0..lamp_count {
        let z = -d * (i as f32 + 0.5) / lamp_count as f32;
        b.block(Vec3::new(-0.35, top - 0.08, z - 0.35), Vec3::new(0.35, top, z + 0.35), &assets.lamp, false);
        lights.push(Vec3::new(0.0, top - 0.4, z));
    }

    // Notes about the room itself.
    let mut notes = Vec::new();
    if let Some(err) = &l.error {
        notes.push(format!("cannot read this folder: {err}"));
    } else if l.books.is_empty() && l.doors.is_empty() && l.units.is_empty() {
        notes.push("(empty folder)".into());
    }
    if l.books_not_shown > 0 {
        notes.push(format!("+{} more files not shown", l.books_not_shown));
    }
    if l.rooms_not_shown > 0 {
        notes.push(format!("+{} more subfolders not shown", l.rooms_not_shown));
    }
    if !notes.is_empty() {
        b.label(Vec3::new(0.0, 1.6, -ENTRY_NOTE_Z), notes.join("\n"));
    }
    (b, lights)
}

fn spawn_room(
    commands: &mut Commands,
    assets: &Assets3d,
    mesh_assets: &mut Assets<Mesh>,
    l: &RoomLayout,
    place: Place,
    floors: usize,
) -> Spawned {
    let floors = floors.clamp(1, l.floors);
    let (b, lights) = build_room(assets, l, place, floors);

    // Spawn everything under one root entity.
    let Builder {
        meshes,
        corridor,
        solids,
        labels,
        ..
    } = b;
    let root = commands
        .spawn((
            RoomGeom,
            Solids(solids),
            Ground(l.surfaces_local(floors).iter().map(|s| s.placed(place)).collect()),
            place.transform(),
            Visibility::default(),
        ))
        .id();

    // Merge the static boxes into one mesh per material, and all books into
    // one vertex-coloured mesh: a handful of render entities per room
    // instead of thousands.
    let mut groups = group_by_material(meshes);
    if !l.books.is_empty() {
        let books = l
            .books
            .iter()
            .map(|book| {
                let color = book_color(book_color_key(&book.entry)).to_linear().to_f32_array();
                (Transform::from_translation(book.center).with_scale(book.size), color)
            })
            .collect();
        groups.push((assets.book.clone(), books));
    }

    let mut spawn_meshes = |groups: Vec<(Handle<StandardMaterial>, Vec<(Transform, [f32; 4])>)>| {
        commands
            .spawn((ChildOf(root), Transform::default(), Visibility::default()))
            .with_children(|p| {
                for (mat, boxes) in groups {
                    p.spawn((Mesh3d(mesh_assets.add(boxes_mesh(&boxes))), MeshMaterial3d(mat)));
                }
            })
            .id()
    };
    let meshes = spawn_meshes(groups);
    let corridor = spawn_meshes(group_by_material(corridor));
    let lights_root = commands
        .spawn((ChildOf(root), Transform::default(), Visibility::default()))
        .with_children(|p| {
            for light in lights {
                p.spawn((
                    PointLight {
                        color: Color::srgb(1.0, 0.85, 0.65),
                        intensity: 700_000.0,
                        range: 16.0,
                        ..default()
                    },
                    Transform::from_translation(light),
                ));
            }
        })
        .id();

    commands.entity(root).with_children(|p| {
        for book in &l.books {
            p.spawn(Interactable {
                kind: InteractKind::Book,
                entry: book.entry.clone(),
                bounds: place.aabb(book.center - book.size / 2.0, book.center + book.size / 2.0),
            });
        }
        // Invisible targets in each doorway so the HUD can describe the folder.
        for dr in l.doors.iter().filter(|dr| dr.floor < floors) {
            let side = Vec3::new(dr.outward.z, 0.0, -dr.outward.x).abs();
            let c = dr.point + dr.outward * (WALL_T / 2.0) + Vec3::Y * DOOR_H / 2.0;
            let half =
                side * DOOR_W / 2.0 + dr.outward.abs() * (WALL_T / 2.0) + Vec3::Y * DOOR_H / 2.0;
            p.spawn(Interactable {
                kind: InteractKind::Doorway,
                entry: dr.entry.clone(),
                bounds: place.aabb(c - half, c + half),
            });
        }
    });

    for (anchor, text) in labels {
        commands.spawn((
            WorldLabel {
                anchor,
                room: l.path.clone(),
            },
            Text::new(text),
            TextFont::from_font_size(14.0),
            TextColor(Color::WHITE),
            TextLayout::justify(Justify::Center),
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.55)),
            // Laid out once at the top-left corner; `update_labels` moves it
            // with a `UiTransform`, which doesn't redo the UI layout.
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                ..default()
            },
            UiTransform::default(),
            Visibility::Hidden,
        ));
    }

    Spawned {
        root,
        meshes,
        corridor,
        lights: lights_root,
        floors,
    }
}

/// Boxes grouped by material, each with a white vertex colour.
fn group_by_material(
    boxes: Vec<(Transform, Handle<StandardMaterial>)>,
) -> Vec<(Handle<StandardMaterial>, Vec<(Transform, [f32; 4])>)> {
    let mut groups: Vec<(Handle<StandardMaterial>, Vec<(Transform, [f32; 4])>)> = Vec::new();
    for (tf, mat) in boxes {
        match groups.iter_mut().find(|(m, _)| *m == mat) {
            Some((_, g)) => g.push((tf, [1.0; 4])),
            None => groups.push((mat, vec![(tf, [1.0; 4])])),
        }
    }
    groups
}

/// One mesh made of axis-aligned boxes, each given as a transform of the unit
/// cube (translation and scale only) and a vertex colour.
fn boxes_mesh(boxes: &[(Transform, [f32; 4])]) -> Mesh {
    // Each face: outward normal and two in-plane axes with u x v = normal,
    // so the corners below wind counter-clockwise seen from outside.
    const FACES: [(Vec3, Vec3, Vec3); 6] = [
        (Vec3::X, Vec3::Y, Vec3::Z),
        (Vec3::NEG_X, Vec3::Z, Vec3::Y),
        (Vec3::Y, Vec3::Z, Vec3::X),
        (Vec3::NEG_Y, Vec3::X, Vec3::Z),
        (Vec3::Z, Vec3::X, Vec3::Y),
        (Vec3::NEG_Z, Vec3::Y, Vec3::X),
    ];
    const CORNERS: [(f32, f32); 4] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    let n = boxes.len() * 24;
    let mut positions = Vec::with_capacity(n);
    let mut normals = Vec::with_capacity(n);
    let mut colors = Vec::with_capacity(n);
    let mut indices = Vec::with_capacity(boxes.len() * 36);
    for (tf, color) in boxes {
        let half = tf.scale / 2.0;
        for (normal, u, v) in FACES {
            let base = positions.len() as u32;
            for (a, b) in CORNERS {
                positions.push((tf.translation + (normal + u * a + v * b) * half).to_array());
                normals.push(normal.to_array());
                colors.push(*color);
            }
            indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
        .with_inserted_indices(Indices::U32(indices))
}

/// The enclosed stairwell in the west gallery of a multi-floor room: two
/// lanes of switchback stairs running north-south, with openings onto the
/// gallery at either end where a flight starts or ends.
fn build_stairwell(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, floors: usize, top: f32) {
    let st = STAIR_WALL_T;
    let wall = assets.wall.clone();
    let (n, s) = (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF);
    let (_, lane0_end) = l.lane_x(0);
    let (_, lane1_end) = l.lane_x(1);

    // Wall between the lanes, and the wall closing the stairwell off from
    // the open centre.
    b.block(
        Vec3::new(lane0_end, 0.0, n - st),
        Vec3::new(lane0_end + LANE_GAP, top, s + st),
        &wall,
        true,
    );
    b.block(
        Vec3::new(lane1_end, 0.0, n - st),
        Vec3::new(lane1_end + st, top, s + st),
        &wall,
        true,
    );

    // End walls, one piece per lane and floor, open where stairs begin/end.
    let stairs = l.stairs(floors);
    for end in [-1.0f32, 1.0] {
        let (z0, z1) = if end > 0.0 { (s, s + st) } else { (n - st, n) };
        for lane in 0..2 {
            let (x0, x1) = l.lane_x(lane);
            let open = |floor: usize| l.stair_opening(&stairs, end, lane, floor);
            for floor in 0..floors {
                let y0 = floor as f32 * FLOOR_H;
                let mut y1 = if floor + 1 == floors { top } else { y0 + FLOOR_H };
                // Under an opening on the floor above, the gallery floor
                // runs through instead of the wall's top showing.
                if floor + 1 < floors && open(floor + 1) {
                    y1 -= SLAB_T;
                    b.block(Vec3::new(x0, y1, z0), Vec3::new(x1, y1 + SLAB_T, z1), &assets.floor, false);
                }
                if open(floor) {
                    b.block(Vec3::new(x0, y0 + DOOR_H, z0), Vec3::new(x1, y1, z1), &wall, false);
                } else {
                    b.block(Vec3::new(x0, y0, z0), Vec3::new(x1, y1, z1), &wall, true);
                }
            }
        }
    }

    // The steps. Walking uses a smooth ramp through them (see
    // `RoomLayout::surfaces_local`).
    let steps = (FLOOR_H / 0.2).round() as usize;
    let run = 2.0 * STAIR_HALF / steps as f32;
    for stair in &stairs {
        let rise_dir = -stair.low_end();
        for i in 0..steps {
            let base = stair.from_floor as f32 * FLOOR_H;
            let y = base + FLOOR_H * (i + 1) as f32 / steps as f32;
            let za = stair.low_z + rise_dir * run * i as f32;
            let zb = za + rise_dir * run;
            b.block(
                // The lowest steps rest on the floor rather than sinking
                // into it.
                Vec3::new(stair.x0, (y - 0.3).max(base), za.min(zb)),
                Vec3::new(stair.x1, y, za.max(zb)),
                &assets.wood,
                false,
            );
        }
    }
}

/// Pose just inside a room's entrance, facing into the room.
pub fn entrance_pose(place: Place) -> (Vec3, f32) {
    (place.apply(Vec3::new(0.0, EYE_HEIGHT, -1.5)), place.yaw())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_assets() -> Assets3d {
        Assets3d {
            floor: Handle::default(),
            wall: Handle::default(),
            ceiling: Handle::default(),
            wood: Handle::default(),
            trim: Handle::default(),
            lamp: Handle::default(),
            book: Handle::default(),
        }
    }

    /// A doorway's screen rectangle: exact in front of the camera, nothing
    /// behind it, and unbounded towards the side where it passes the camera.
    #[test]
    fn screen_rect_clips_at_camera() {
        // Camera at the origin looking down -z, as Bevy's perspective sets up.
        let proj = Mat4::perspective_infinite_reverse_rh(1.0, 1.0, 0.1);
        let quad = |z0: f32, z1: f32, x0: f32, x1: f32| {
            [
                Vec3::new(x0, -1.0, z0),
                Vec3::new(x1, -1.0, z1),
                Vec3::new(x1, 1.0, z1),
                Vec3::new(x0, 1.0, z0),
            ]
        };
        let (lo, hi) = screen_rect(proj, &quad(-5.0, -5.0, -1.0, 1.0)).unwrap();
        assert!(lo.x < 0.0 && hi.x > 0.0 && lo.y < 0.0 && hi.y > 0.0);
        assert!(hi.x < 1.0 && hi.y < 1.0);
        assert!(screen_rect(proj, &quad(5.0, 5.0, -1.0, 1.0)).is_none());
        // A wall to the right running from behind the camera to in front.
        let (lo, hi) = screen_rect(proj, &quad(2.0, -2.0, 1.0, 1.0)).unwrap();
        assert!(lo.x > 0.0 && hi.x > 100.0);
    }

    /// Pairs of boxes with a face in the same plane, facing the same way,
    /// overlapping with some area: the renderer can't tell which is in front,
    /// so they flicker ("z-fighting").
    fn coplanar_faces(boxes: &[(Vec3, Vec3)]) -> Vec<(usize, usize, usize, bool)> {
        let eps = 1e-4;
        let mut out = Vec::new();
        for i in 0..boxes.len() {
            for j in i + 1..boxes.len() {
                let (a, b) = (boxes[i], boxes[j]);
                for axis in 0..3 {
                    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
                    let overlap = |k: usize| a.1[k].min(b.1[k]) - a.0[k].max(b.0[k]) > eps;
                    if !(overlap(u) && overlap(v)) {
                        continue;
                    }
                    for max_side in [false, true] {
                        let (pa, pb) = if max_side { (a.1[axis], b.1[axis]) } else { (a.0[axis], b.0[axis]) };
                        if (pa - pb).abs() >= eps {
                            continue;
                        }
                        // Ignore it if a third box sits flush against the
                        // shared patch, hiding it.
                        let (lo_u, hi_u) = (a.0[u].max(b.0[u]), a.1[u].min(b.1[u]));
                        let (lo_v, hi_v) = (a.0[v].max(b.0[v]), a.1[v].min(b.1[v]));
                        let hidden = boxes.iter().any(|c| {
                            let beyond = if max_side {
                                c.0[axis] <= pa + eps && c.1[axis] > pa + eps
                            } else {
                                c.1[axis] >= pa - eps && c.0[axis] < pa - eps
                            };
                            beyond
                                && c.0[u] <= lo_u + eps
                                && c.1[u] >= hi_u - eps
                                && c.0[v] <= lo_v + eps
                                && c.1[v] >= hi_v - eps
                        });
                        if !hidden {
                            out.push((i, j, axis, max_side));
                        }
                    }
                }
            }
        }
        out
    }

    /// A multi-floor room with its stairwell, galleries and railings must
    /// not contain coplanar overlapping faces, except on the outside of its
    /// walls, which is never seen.
    #[test]
    fn multi_floor_room_has_no_z_fighting() {
        let root = std::env::temp_dir().join(format!("fv3d-zfight-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for i in 0..20 {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let l = layout::compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(l.floors > 1);

        let (b, _) = build_room(&test_assets(), &l, Place::IDENTITY, l.floors);
        let boxes: Vec<(Vec3, Vec3)> = b
            .meshes
            .iter()
            .chain(&b.corridor)
            .map(|(tf, _)| (tf.translation - tf.scale / 2.0, tf.translation + tf.scale / 2.0))
            .collect();
        let (hw, t) = (l.width / 2.0, WALL_T);
        let outside = |axis: usize, p: f32| match axis {
            0 => (p.abs() - (hw + t)).abs() < 1e-4,
            2 => (p - t).abs() < 1e-4 || (p + l.depth + t).abs() < 1e-4,
            _ => false,
        };
        let bad: Vec<_> = coplanar_faces(&boxes)
            .into_iter()
            .filter(|&(i, _, axis, max_side)| {
                let p = if max_side { boxes[i].1[axis] } else { boxes[i].0[axis] };
                !outside(axis, p)
            })
            .collect();
        for &(i, j, axis, max_side) in bad.iter().take(10) {
            eprintln!("axis {axis} max {max_side}: {:?} vs {:?}", boxes[i], boxes[j]);
        }
        assert!(bad.is_empty(), "{} coplanar overlapping faces", bad.len());
    }
}

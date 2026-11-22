//! Streams library rooms in and out around the player.
//!
//! At any moment the "known" rooms are the room the player is in, its parent
//! and its children. Their placements are derived from the layout rules, so
//! they never overlap. Known rooms near the player get spawned as geometry,
//! and far or no-longer-known rooms are despawned.
//!
//! Children of the current room are built with their ground floor only:
//! children on neighbouring floors of a multi-floor room are stacked above
//! each other, and a tall child would otherwise reach into the one above.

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
const ENTRY_NOTE_Z: f32 = 1.5;
/// Width of a door frame's side posts.
const FRAME_W: f32 = 0.14;
/// Thickness of the gallery floors.
const SLAB_T: f32 = 0.15;

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_assets).add_systems(
            Update,
            (detect_current, refresh_known, stream_rooms)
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
    layouts: HashMap<PathBuf, Arc<RoomLayout>>,
    /// Spawned rooms and the number of floors they were built with.
    spawned: HashMap<PathBuf, (Entity, usize)>,
    dirty: bool,
    despawn_all: bool,
}

impl Explorer {
    pub fn new(start: PathBuf) -> Self {
        let mut e = Explorer {
            current: start.clone(),
            show_hidden: false,
            always_show: HashSet::new(),
            places: HashMap::new(),
            layouts: HashMap::new(),
            spawned: HashMap::new(),
            dirty: true,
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
        self.dirty = true;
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
        if path.parent() == Some(self.current.as_path()) {
            1
        } else {
            l.floors
        }
    }

    pub fn set_current(&mut self, path: PathBuf) {
        if self.current != path {
            self.current = path;
            self.dirty = true;
        }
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

fn room_footprint(l: &RoomLayout, place: Place, floors: usize) -> Aabb {
    let (a, b) = l.footprint_local(floors);
    place.aabb(a, b)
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
        let floors = explorer.spawned.get(path).map_or(l.floors, |s| s.1);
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
        .find(|p| explorer.spawned.contains_key(*p) && inside(&explorer, p))
        .cloned();
    if let Some(p) = found {
        explorer.set_current(p);
    }
}

/// Recomputes which rooms are known (current, parent, children) and where.
fn refresh_known(mut explorer: ResMut<Explorer>) {
    if !explorer.dirty {
        return;
    }
    explorer.dirty = false;

    let cur = explorer.current.clone();
    let cur_place = explorer.places.get(&cur).copied().unwrap_or(Place::IDENTITY);
    let layout = explorer.layout(&cur);

    let mut places = HashMap::new();
    places.insert(cur.clone(), cur_place);
    for d in &layout.doors {
        places.insert(d.entry.path.clone(), cur_place.compose(d.child_place));
    }
    if let Some(parent) = cur.parent() {
        let parent_layout = explorer.layout(parent);
        if let Some(d) = parent_layout.door_to(&cur) {
            places.insert(
                parent.to_path_buf(),
                cur_place.compose(d.child_place.inverse()),
            );
        }
    }
    explorer.places = places;
}

#[allow(clippy::too_many_arguments)]
fn stream_rooms(
    mut commands: Commands,
    mut explorer: ResMut<Explorer>,
    assets: Res<Assets3d>,
    mut meshes: ResMut<Assets<Mesh>>,
    player: Single<&Transform, With<Player>>,
    labels: Query<(Entity, &WorldLabel)>,
) {
    let pos = feet(&player);
    let explorer = &mut *explorer;

    // Despawn rooms that are gone, far away, built with the wrong number of
    // floors, or everything after a reload.
    let despawn_all = std::mem::take(&mut explorer.despawn_all);
    let mut gone = Vec::new();
    for (path, (_, floors)) in &explorer.spawned {
        let keep = !despawn_all
            && explorer.places.get(path).is_some_and(|place| {
                explorer.layouts.get(path).is_some_and(|l| {
                    *floors == explorer.floors_for(path, l)
                        && (*path == explorer.current
                            || room_footprint(l, *place, *floors).distance(pos) < DESPAWN_DIST)
                })
            });
        if !keep {
            gone.push(path.clone());
        }
    }
    for path in gone {
        if let Some((e, _)) = explorer.spawned.remove(&path) {
            commands.entity(e).despawn();
        }
        for (e, label) in &labels {
            if label.room == path {
                commands.entity(e).despawn();
            }
        }
    }

    // Spawn known rooms close to the player, nearest first.
    let mut candidates: Vec<(f32, PathBuf, Place)> = explorer
        .places
        .iter()
        .filter(|(p, _)| !explorer.spawned.contains_key(*p))
        .map(|(p, place)| {
            let d = if *p == explorer.current {
                0.0
            } else {
                match explorer.layouts.get(p) {
                    Some(l) => room_footprint(l, *place, explorer.floors_for(p, l)).distance(pos),
                    // Child rooms begin at their entrance corridor.
                    None => (place.pos.distance(pos) - CORRIDOR_LEN).max(0.0),
                }
            };
            (d, p.clone(), *place)
        })
        .filter(|(d, _, _)| *d < SPAWN_DIST)
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (_, path, place) in candidates.into_iter().take(SPAWNS_PER_FRAME) {
        let layout = explorer.layout(&path);
        let floors = explorer.floors_for(&path, &layout);
        let e = spawn_room(&mut commands, &assets, &mut meshes, &layout, place, floors);
        explorer.spawned.insert(path, (e, floors));
    }
}

/// Collects the pieces of a room before spawning them.
struct Builder {
    place: Place,
    meshes: Vec<(Transform, Handle<StandardMaterial>)>,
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
        self.meshes.push((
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
) -> Entity {
    let floors = floors.clamp(1, l.floors);
    let (b, lights) = build_room(assets, l, place, floors);

    // Spawn everything under one root entity.
    let Builder {
        meshes,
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
    let mut groups: Vec<(Handle<StandardMaterial>, Vec<(Transform, [f32; 4])>)> = Vec::new();
    for (tf, mat) in meshes {
        let i = match groups.iter().position(|(m, _)| *m == mat) {
            Some(i) => i,
            None => {
                groups.push((mat, Vec::new()));
                groups.len() - 1
            }
        };
        groups[i].1.push((tf, [1.0; 4]));
    }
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

    commands.entity(root).with_children(|p| {
        for (mat, boxes) in groups {
            p.spawn((Mesh3d(mesh_assets.add(boxes_mesh(&boxes))), MeshMaterial3d(mat)));
        }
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

    root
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

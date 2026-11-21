//! Streams library rooms in and out around the player.
//!
//! At any moment the "known" rooms are the room the player is in, its parent
//! and its children. Their placements are derived from the layout rules, so
//! they never overlap. Known rooms near the player get spawned as geometry,
//! and far or no-longer-known rooms are despawned.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::prelude::*;

use crate::fsread::FsEntry;
use crate::layout::{self, *};
use crate::player::{EYE_HEIGHT, Player};

const SPAWN_DIST: f32 = 28.0;
const DESPAWN_DIST: f32 = 40.0;
const SPAWNS_PER_FRAME: usize = 2;
const ENTRY_NOTE_Z: f32 = 1.5;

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
    spawned: HashMap<PathBuf, Entity>,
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
    cube: Handle<Mesh>,
    floor: Handle<StandardMaterial>,
    wall: Handle<StandardMaterial>,
    ceiling: Handle<StandardMaterial>,
    wood: Handle<StandardMaterial>,
    trim: Handle<StandardMaterial>,
    lamp: Handle<StandardMaterial>,
    books: HashMap<(u16, u8), Handle<StandardMaterial>>,
}

fn setup_assets(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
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
        cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
        floor: mat(Color::srgb(0.36, 0.24, 0.15), 0.7),
        wall: mat(Color::srgb(0.80, 0.74, 0.62), 0.95),
        ceiling: mat(Color::srgb(0.30, 0.27, 0.24), 0.95),
        wood: mat(Color::srgb(0.25, 0.15, 0.08), 0.6),
        trim: mat(Color::srgb(0.18, 0.10, 0.05), 0.6),
        lamp: Handle::default(),
        books: HashMap::new(),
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

fn room_walkable(l: &RoomLayout, place: Place) -> [Aabb; 2] {
    l.walkable_local().map(|(a, b)| place.aabb(a, b))
}

fn room_footprint(l: &RoomLayout, place: Place) -> Aabb {
    let (a, b) = l.footprint_local();
    place.aabb(a, b)
}

/// Switches the current room when the player walks into another known room.
fn detect_current(mut explorer: ResMut<Explorer>, player: Single<&Transform, With<Player>>) {
    let pos = player.translation;
    let inside = |explorer: &Explorer, path: &Path| {
        let (Some(l), Some(place)) = (explorer.cached_layout(path), explorer.places.get(path))
        else {
            return false;
        };
        room_walkable(l, *place).iter().any(|b| b.contains_xz(pos))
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
    mut assets: ResMut<Assets3d>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    player: Single<&Transform, With<Player>>,
    labels: Query<(Entity, &WorldLabel)>,
) {
    let pos = player.translation;
    let explorer = &mut *explorer;

    // Despawn rooms that are gone, far away, or everything after a reload.
    let despawn_all = std::mem::take(&mut explorer.despawn_all);
    let mut gone = Vec::new();
    for path in explorer.spawned.keys() {
        let keep = !despawn_all
            && explorer.places.get(path).is_some_and(|place| {
                *path == explorer.current
                    || explorer.layouts.get(path).is_some_and(|l| {
                        room_footprint(l, *place).distance_xz(pos) < DESPAWN_DIST
                    })
            });
        if !keep {
            gone.push(path.clone());
        }
    }
    for path in gone {
        if let Some(e) = explorer.spawned.remove(&path) {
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
                    Some(l) => room_footprint(l, *place).distance_xz(pos),
                    // Child rooms begin at their entrance corridor.
                    None => (place.pos.xz().distance(pos.xz()) - CORRIDOR_LEN).max(0.0),
                }
            };
            (d, p.clone(), *place)
        })
        .filter(|(d, _, _)| *d < SPAWN_DIST)
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (_, path, place) in candidates.into_iter().take(SPAWNS_PER_FRAME) {
        let layout = explorer.layout(&path);
        let e = spawn_room(&mut commands, &mut assets, &mut materials, &layout, place);
        explorer.spawned.insert(path, e);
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

    /// A wall running along x (`along_x`) or z, between `from` and `to`, with
    /// thickness spanning `fixed_min..fixed_max` on the other axis and
    /// doorway openings centred at `doors`. Walls taller than a door get a
    /// lintel above each opening; low strips (skirting) just stop at it.
    #[allow(clippy::too_many_arguments)]
    fn wall(
        &mut self,
        mat: &Handle<StandardMaterial>,
        height: f32,
        solid: bool,
        along_x: bool,
        fixed_min: f32,
        fixed_max: f32,
        from: f32,
        to: f32,
        doors: &[f32],
    ) {
        let mut cuts: Vec<(f32, f32)> = doors
            .iter()
            .map(|c| (c - DOOR_W / 2.0, c + DOOR_W / 2.0))
            .collect();
        cuts.sort_by(|a, b| a.0.total_cmp(&b.0));

        let corners = |a: f32, c: f32, y0: f32, y1: f32| {
            if along_x {
                (Vec3::new(a, y0, fixed_min), Vec3::new(c, y1, fixed_max))
            } else {
                (Vec3::new(fixed_min, y0, a), Vec3::new(fixed_max, y1, c))
            }
        };

        let mut start = from;
        for (c0, c1) in cuts {
            let (lo, hi) = corners(start, c0, 0.0, height);
            self.block(lo, hi, mat, solid);
            if height > DOOR_H {
                let (lo, hi) = corners(c0, c1, DOOR_H, height);
                self.block(lo, hi, mat, false);
            }
            start = c1;
        }
        let (lo, hi) = corners(start, to, 0.0, height);
        self.block(lo, hi, mat, solid);
    }
}

fn spawn_room(
    commands: &mut Commands,
    assets: &mut Assets3d,
    materials: &mut Assets<StandardMaterial>,
    l: &RoomLayout,
    place: Place,
) -> Entity {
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
        Vec3::new(-hw - t, ROOM_H, -d - t),
        Vec3::new(hw + t, ROOM_H + 0.1, t),
        &assets.ceiling,
        false,
    );

    // Walls.
    let doors_on = |w: Wall| -> Vec<f32> {
        l.doors
            .iter()
            .filter(|dr| dr.wall == w)
            .map(|dr| if w == Wall::North { dr.point.x } else { dr.point.z })
            .collect()
    };
    let entrance: Vec<f32> = if l.has_entrance { vec![0.0] } else { vec![] };
    let (north, east, west) = (
        doors_on(Wall::North),
        doors_on(Wall::East),
        doors_on(Wall::West),
    );
    b.wall(&wall, ROOM_H, true, true, 0.0, t, -hw - t, hw + t, &entrance);
    b.wall(&wall, ROOM_H, true, true, -d - t, -d, -hw - t, hw + t, &north);
    b.wall(&wall, ROOM_H, true, false, hw, hw + t, -d - t, t, &east);
    b.wall(&wall, ROOM_H, true, false, -hw - t, -hw, -d - t, t, &west);

    // Skirting boards, interrupted at doorways. The side strips stop short
    // of the corners so they never share faces with the end strips.
    let (k, sh) = (0.03, 0.12);
    b.wall(&trim, sh, false, true, -k, 0.0, -hw, hw, &entrance);
    b.wall(&trim, sh, false, true, -d, -d + k, -hw, hw, &north);
    b.wall(&trim, sh, false, false, hw - k, hw, -d + k, -k, &east);
    b.wall(&trim, sh, false, false, -hw, -hw + k, -d + k, -k, &west);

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
    for dr in &l.doors {
        let side = Vec3::new(dr.outward.z, 0.0, -dr.outward.x).abs();
        let depth_axis = dr.outward.abs();
        let inward = -dr.outward * 0.06;
        for s in [-1.0, 1.0] {
            let c = dr.point + side * s * (DOOR_W / 2.0 + 0.07) + inward;
            let half = side * 0.07 + depth_axis * 0.06;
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

    // Ceiling lamps, roughly one per 10 m of depth.
    let lamp_count = ((d / 10.0).ceil() as usize).max(1);
    let mut lights = Vec::new();
    for i in 0..lamp_count {
        let z = -d * (i as f32 + 0.5) / lamp_count as f32;
        b.block(
            Vec3::new(-0.35, ROOM_H - 0.08, z - 0.35),
            Vec3::new(0.35, ROOM_H, z + 0.35),
            &assets.lamp.clone(),
            false,
        );
        lights.push(Vec3::new(0.0, ROOM_H - 0.4, z));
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

    // Spawn everything under one root entity.
    let Builder {
        meshes,
        solids,
        labels,
        ..
    } = b;
    let root = commands
        .spawn((RoomGeom, Solids(solids), place.transform(), Visibility::default()))
        .id();

    commands.entity(root).with_children(|p| {
        for (tf, mat) in meshes {
            p.spawn((Mesh3d(assets.cube.clone()), MeshMaterial3d(mat), tf));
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
            let key = book_color_key(&book.entry);
            let mat = assets
                .books
                .entry(key)
                .or_insert_with(|| {
                    materials.add(StandardMaterial {
                        base_color: book_color(key),
                        perceptual_roughness: 0.85,
                        ..default()
                    })
                })
                .clone();
            p.spawn((
                Mesh3d(assets.cube.clone()),
                MeshMaterial3d(mat),
                Transform::from_translation(book.center).with_scale(book.size),
                Interactable {
                    kind: InteractKind::Book,
                    entry: book.entry.clone(),
                    bounds: place.aabb(
                        book.center - book.size / 2.0,
                        book.center + book.size / 2.0,
                    ),
                },
            ));
        }
        // Invisible targets in each doorway so the HUD can describe the folder.
        for dr in &l.doors {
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
            Node {
                position_type: PositionType::Absolute,
                padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                ..default()
            },
            Visibility::Hidden,
        ));
    }

    root
}

/// Pose just inside a room's entrance, facing into the room.
pub fn entrance_pose(place: Place) -> (Vec3, f32) {
    (place.apply(Vec3::new(0.0, EYE_HEIGHT, -1.5)), place.yaw())
}

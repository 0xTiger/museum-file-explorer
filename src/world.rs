//! Streams library rooms in and out around the player.
//!
//! Rooms are cells connected by doorways (portals). The "known" rooms are
//! the ones worth having: the room the player is in with its parent and
//! its nearest children, which the player may walk into or turn round to
//! at any moment, and every room the camera can see into through
//! doorways, however far away, as long as its doorway is more than a speck
//! on the screen. A room stays known for `SEEN_KEEP` seconds after it last
//! was one of those. Known rooms are laid out, placed (by chaining
//! doorways from the current room; rooms far apart in the tree may
//! overlap, which is ignored) and spawned as geometry, a few per frame,
//! and despawned when they are no longer known.
//!
//! Each frame, the doorways are followed from the current room again, this
//! time narrowing the visible part of the screen (the "window") at each
//! doorway, and only the rooms seen this way are drawn. A room's entrance
//! corridor is a cell of its own between two doorways (one in the parent's
//! wall, one in the room's), so a doorway seen at a slant shows the corridor
//! but not the room behind it.
//!
//! Rooms are drawn clipped to their window (see `portal_clip.wesl`), so
//! rooms that overlap in space don't show through each other's doorways.
//! This matters most for multi-floor rooms: children on neighbouring floors
//! of a multi-floor room are stacked above each other, so a tall child
//! reaches into the ones above it. Apart from the drawing, the parts of a
//! room that reach into a sibling (its "stacked" floors) only count while
//! the room is current or an ancestor of it: the player can't enter it
//! through them.
//!
//! Rooms are square to their parent, except those off the wall of a round
//! room (see `layout.rs`): so what collides, is stood on or looked at is
//! kept as boxes and surfaces in frames of their own (`Obb`, `Ground`)
//! rather than square to the world.
//!
//! The lamps and fires are not light entities (the only ones are the green
//! status lamps of the engine room, see `engine.rs`; the screen that hangs
//! there, see `htop.rs`, only glows): `portal_clip.wesl` lights
//! each room's geometry by that room's own lamps, so light doesn't pass
//! through walls into other rooms, and costs the same however many rooms
//! are in view. The spotlights on a repository's pile of commits cast
//! shadows all the same: from shadow maps drawn once, when the room is
//! built (see `shadow.rs`), which the shader looks things up in.
//!
//! A room is built once and stays as it is, with three exceptions: the
//! machines of the engine room, which follow the processes they stand for
//! (see `engine.rs`), the canvases of its pictures, which are blank
//! until their images are loaded (see `pictures.rs`), and the flecks that
//! come off the rooms in a folder for temporary files and their books
//! (see `dust.rs`), and the glTF models on their plinths, which aren't
//! there until their files are read (see `models.rs`). The moving parts of the machines in the halls of
//! machinery are entities of their own as well (see `machinery.rs`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, MeshTag, PrimitiveTopology};
use bevy::pbr::{ExtendedMaterial, MaterialExtension};
use bevy::prelude::*;
use bevy::render::render_resource::AsBindGroup;
use bevy::render::storage::ShaderBuffer;
use bevy::shader::ShaderRef;

use crate::flagstone;
use crate::fsread::{self, Device, EntryKind, FsEntry};
use crate::gitlog;
use crate::layout::{self, *};
use crate::marble;
use crate::pcb;
use crate::perf;
use crate::player::{EYE_HEIGHT, Player};

mod dust;
mod engine;
mod grand;
mod htop;
mod machinery;
mod models;
mod pictures;
mod rotunda;
mod shadow;

const SPAWNS_PER_FRAME: usize = 2;
/// Directory listings read per frame while exploring the known rooms.
const LAYOUTS_PER_FRAME: usize = 2;
/// Most rooms known at once.
const MAX_ROOMS: usize = 64;
/// Most children of the current room that are known whether seen or not
/// (the nearest ones).
const MAX_NEIGHBOURS: usize = 24;
/// How long a room stays known after it was last seen or next to the
/// current room, in seconds, so looking away for a moment doesn't unload
/// it.
const SEEN_KEEP: f32 = 10.0;
/// A room counts as seen if the part of the screen it shows through (its
/// window) is at least this large, in NDC units of area (the whole screen
/// is 4): about 180 pixels of a 1280x720 window. This is what stops rooms
/// being loaded ever further away.
const MIN_SEEN_AREA: f32 = 4.0 * 2e-4;
/// Most doorways followed in a row when deciding what is visible (two per
/// room: either end of its corridor).
const MAX_PORTAL_DEPTH: usize = 16;
/// Closer than this to a doorway, it doesn't narrow the view: the camera is
/// (nearly) in it, where projecting it is unreliable.
const PORTAL_NEAR: f32 = 0.5;
const ENTRY_NOTE_Z: f32 = 1.5;
/// How far a locked door is set back into its doorway, and the height of
/// the note on it.
const LOCKED_DOOR_INSET: f32 = 0.08;
const LOCKED_NOTE_Y: f32 = 1.4;
/// Width of a door frame's side posts.
const FRAME_W: f32 = 0.14;
/// Thickness of the gallery floors.
const SLAB_T: f32 = 0.15;
/// Radius of an arched doorway's round top, which spans the whole doorway.
const ARCH_R: f32 = DOOR_W / 2.0;
/// Flat pieces the round of an arch is made of (a multiple of four, so
/// that some meet in the corners of the doorway).
const ARCH_FACETS: usize = 12;
/// Labels further away than this are hidden.
const LABEL_RANGE: f32 = 16.0;
/// The same for the names on the engine room's racks.
const PLATE_RANGE: f32 = 5.0;
/// The same for what the gauges of the boiler room read.
const GAUGE_RANGE: f32 = 10.0;
/// Most edges of a window outline passed to the shader; longer outlines
/// lose their shortest edges, which only makes the window larger.
const MAX_EDGES: usize = 11;
/// `vec4`s per cell for its lights in the shader's buffer, after its window:
/// two rows of lamps (first lamp and count, step to the next and which lamp
/// blinks), a fire (position and phase, whether there is one), two rings
/// of lamps (see [`RingLight::rows`]) and the spotlights on a pile of
/// commits (see [`spot_rows`]).
const LIGHT_ROWS: usize = 10 + SPOT_ROWS;
/// Most spotlights in a room, and the `vec4`s they take in the shader's
/// buffer. Must match `portal_clip.wesl`.
const MAX_SPOTS: usize = 4;
const SPOT_ROWS: usize = MAX_SPOTS + 2;
/// `vec4`s per cell in the shader's buffer: its window (a header and the
/// edges) and its lights. Must match `portal_clip.wesl`.
const SLOT_STRIDE: usize = MAX_EDGES + 1 + LIGHT_ROWS;
/// Cells in the shader's buffer: two per spawned room (room and corridor),
/// with room to spare, and slot 0, which is never clipped or lit.
const SLOTS: usize = 4 * MAX_ROOMS + 1;
/// The whole screen in NDC, counter-clockwise.
const SCREEN: [Vec2; 4] = [
    Vec2::new(-1.0, -1.0),
    Vec2::new(1.0, -1.0),
    Vec2::new(1.0, 1.0),
    Vec2::new(-1.0, 1.0),
];

/// Room geometry's material: a `StandardMaterial` drawn only inside its
/// cell's window, and lit by its cell's lamps.
type RoomMaterial = ExtendedMaterial<StandardMaterial, PortalClip>;
type Mat = Handle<RoomMaterial>;
/// Boxes grouped by material, each with a vertex colour.
type Groups = Vec<(Mat, Vec<(Transform, [f32; 4])>)>;

/// The window outlines and lights of all cells (see `portal_clip.wesl`),
/// shared by all room materials.
#[derive(Asset, AsBindGroup, Reflect, Debug, Clone)]
struct PortalClip {
    #[storage(100, read_only)]
    windows: Handle<ShaderBuffer>,
    /// The shadow maps of all spotlights (see [`ShadowMaps`]).
    #[storage(101, read_only)]
    shadows: Handle<ShaderBuffer>,
}

impl MaterialExtension for PortalClip {
    fn fragment_shader() -> ShaderRef {
        "embedded://museum_file_explorer/portal_clip.wesl".into()
    }

    // Nothing is lit by lights as Bevy has them.
    fn enable_shadows() -> bool {
        false
    }
}

/// The buffer behind `PortalClip::windows`, and what was last written to it.
#[derive(Resource)]
struct ClipWindows {
    buffer: Handle<ShaderBuffer>,
    data: Vec<[f32; 4]>,
}

/// The buffer behind `PortalClip::shadows`: a pool of [`shadow::LAYERS`]
/// shadow maps, one per spotlight that has one, shared by all rooms as
/// their materials are. `Explorer` hands the layers out.
#[derive(Resource)]
struct ShadowMaps {
    buffer: Handle<ShaderBuffer>,
}

pub struct WorldPlugin;

impl Plugin for WorldPlugin {
    fn build(&self, app: &mut App) {
        bevy::asset::embedded_asset!(app, "portal_clip.wesl");
        app.add_plugins(MaterialPlugin::<RoomMaterial>::default())
            .init_resource::<VisibleRooms>()
            .init_resource::<SeenRooms>()
            .init_resource::<PortalDebug>()
            .init_resource::<pictures::Loads>()
            .add_observer(models::dress)
            .add_systems(Startup, (setup_assets, htop::setup).chain())
            .add_systems(
                Update,
                (
                    // The engine rooms before any room is despawned, so that what
                    // they ask for is done to rooms that are still there.
                    (detect_current, refresh_known, engine::run_engines, stream_rooms, cull_rooms).chain(),
                    cycle_random_hues,
                    animate_fires,
                    dust::animate,
                    htop::update,
                    machinery::animate,
                    grand::animate,
                    pictures::load.after(stream_rooms),
                    models::load.after(stream_rooms),
                    pictures::animate,
                )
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
    /// Unused window slots (see `ClipWindows`).
    free_slots: Vec<u32>,
    /// Unused layers of the shadow maps (see `ShadowMaps`).
    free_layers: Vec<u32>,
}

/// A spawned room's entities.
struct Spawned {
    root: Entity,
    /// Parent of the room's meshes, hidden when the room can't be seen.
    meshes: Entity,
    /// Parent of the entrance corridor's meshes, likewise.
    corridor: Entity,
    /// The room's row of ceiling lamps in world space, as in the shader's
    /// buffer: the first lamp and their number, and the step to the next
    /// with one more than the number of the lamp that blinks (0 for none).
    lamps: [[f32; 4]; 2],
    /// The room's fire, likewise: its position and flicker phase, and
    /// whether there is one.
    fire: [[f32; 4]; 2],
    /// The room's lamps, likewise, if they hang in a ring, and those of
    /// the second ring a grand rotunda has.
    ring: [[f32; 4]; 2],
    crown: [[f32; 4]; 2],
    /// The spotlights on the room's pile of commits, likewise (see
    /// [`spot_rows`]), and the layers of the shadow maps they hold.
    spots: [[f32; 4]; SPOT_ROWS],
    layers: Vec<u32>,
    /// Window slots of the room's and corridor's meshes (`MeshTag`).
    room_slot: u32,
    corridor_slot: u32,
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
    /// The same on the wall's other surface: what is seen through the
    /// doorway includes the sides of the opening.
    far_corners: [Vec3; 4],
    /// Normal pointing back into the cell the doorway leads out of.
    inward: Vec3,
}

impl Portal {
    /// The opening through the wall's thickness.
    fn bounds(&self) -> Aabb {
        let mut corners = self.corners.to_vec();
        corners.extend(self.far_corners);
        corners_aabb(&corners)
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
    let outward = parent_place.rotate(door.outward);
    // `into_a` is the normal into `a`; the wall spans `corners` (one of its
    // surfaces) to `corners + thickness`.
    let mut add = |a: Cell, b: Cell, corners: [Vec3; 4], thickness: Vec3, into_a: Vec3| {
        let far_corners = corners.map(|c| c + thickness);
        portals.entry(a.clone()).or_default().push(Portal {
            to: b.clone(),
            corners,
            far_corners,
            inward: into_a,
        });
        portals.entry(b).or_default().push(Portal {
            to: a,
            corners,
            far_corners,
            inward: -into_a,
        });
    };
    if let Some((x0, x1)) = door.open {
        // An open join: the two rooms meet directly, across their whole
        // height, with no corridor between.
        let (y, z) = (door.point.y, door.point.z);
        let corners = [(x0, y), (x1, y), (x1, y + ROOM_H), (x0, y + ROOM_H)]
            .map(|(x, y)| parent_place.apply(Vec3::new(x, y, z)));
        add(Cell::Room(parent.to_path_buf()), room, corners, outward * 0.02, -outward);
        return corners_aabb(&corners).distance(pos);
    }
    let outer = doorway_corners(parent_place, door.point, door.outward);
    add(Cell::Room(parent.to_path_buf()), corridor.clone(), outer, outward * WALL_T, -outward);
    // The child's entrance is at its local origin, facing +z (into the corridor).
    let inner = doorway_corners(child_place, Vec3::ZERO, Vec3::Z);
    let into_corridor = child_place.rotate(Vec3::Z);
    add(corridor, room, inner, into_corridor * WALL_T, into_corridor);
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

/// When each room was last wanted: seen, or would have been had it been
/// loaded (the camera could see into it or its corridor through doorways,
/// by `cull_rooms`), or next to the current room (by `refresh_known`).
/// Rooms wanted within `SEEN_KEEP` are the known ones.
#[derive(Resource, Default)]
struct SeenRooms(HashMap<PathBuf, f32>);

impl SeenRooms {
    fn recently(&self, path: &Path, now: f32) -> bool {
        self.0.get(path).is_some_and(|t| now - t < SEEN_KEEP)
    }
}

/// Rooms the camera can currently see into, with their windows (convex
/// polygons in NDC).
#[derive(Resource, Default)]
pub struct VisibleRooms(HashMap<PathBuf, Vec<Vec2>>);

impl VisibleRooms {
    /// Whether `room` can be seen at screen position `ndc`.
    pub fn shows(&self, room: &Path, ndc: Vec2) -> bool {
        self.0.get(room).is_some_and(|w| polygon_contains(w, ndc))
    }
}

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
            free_slots: (1..SLOTS as u32).rev().collect(),
            free_layers: (0..shadow::LAYERS as u32).rev().collect(),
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

    /// Forgets cached listings and git histories and rebuilds all geometry
    /// in place.
    pub fn reload(&mut self) {
        gitlog::forget();
        self.layouts.clear();
        self.despawn_all = true;
    }

    pub fn layout(&mut self, path: &Path) -> Arc<RoomLayout> {
        if let Some(l) = self.layouts.get(path) {
            return l.clone();
        }
        let l = Arc::new(layout::compute(path, self.show_hidden, &self.always_show));
        // A layout that isn't known yet is asked for again next time, and
        // meanwhile the room is not built (see `stream_rooms`).
        if !l.pending {
            self.layouts.insert(path.to_path_buf(), l.clone());
        }
        l
    }

    /// Lays the room at `path` out afresh, and rebuilds all geometry in
    /// place: the rooms beyond it may not be where they were.
    fn relayout(&mut self, path: &Path) {
        self.layouts.remove(path);
        self.despawn_all = true;
    }

    pub fn cached_layout(&self, path: &Path) -> Option<&Arc<RoomLayout>> {
        self.layouts.get(path)
    }

    /// Floors of a known room that don't reach into a sibling stacked above
    /// it (see the module docs): all of them for the current room and its
    /// ancestors, and for rooms with no sibling above.
    fn free_floors(&self, path: &Path, l: &RoomLayout) -> usize {
        if l.floors < 2 || self.current.starts_with(path) {
            return l.floors;
        }
        let Some(pl) = path.parent().and_then(|p| self.layouts.get(p)) else {
            return l.floors;
        };
        let Some(door) = pl.door_to(path) else {
            return l.floors;
        };
        pl.doors
            .iter()
            .filter(|o| {
                (o.point - door.point).xz().length() < 0.01 && o.floor > door.floor
            })
            .map(|o| o.floor - door.floor)
            .min()
            .map_or(l.floors, |f| f.min(l.floors))
    }

    /// A free window slot, or 0 (never clipped) if there is none left.
    fn alloc_slot(&mut self) -> u32 {
        self.free_slots.pop().unwrap_or(0)
    }

    fn free_slot(&mut self, slot: u32) {
        if slot != 0 {
            self.free_slots.push(slot);
        }
    }

    pub fn set_current(&mut self, path: PathBuf) {
        perf::log(|| format!("entered {} (from {})", path.display(), self.current.display()));
        self.current = path;
    }
}

/// Root entity of a spawned room, with the room's path.
#[derive(Component)]
pub struct RoomGeom(pub PathBuf);

/// World-space collision boxes of a room.
#[derive(Component)]
pub struct Solids(pub Vec<Obb>);

/// The surfaces of a room the player can stand on, in the room's own
/// space, and where the room is.
#[derive(Component)]
pub struct Ground {
    pub place: Place,
    pub surfaces: Vec<Surface>,
}

impl Ground {
    /// Heights of the surfaces under (or over) the world position `p`.
    pub fn heights_at(&self, p: Vec3) -> impl Iterator<Item = f32> + '_ {
        let local = self.place.to_local(p).xz();
        self.surfaces.iter().filter_map(move |s| s.height_at(local)).map(|h| h + self.place.pos.y)
    }
}

/// Something the player can look at.
#[derive(Component)]
pub struct Interactable {
    pub kind: InteractKind,
    pub entry: FsEntry,
    pub bounds: Obb,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InteractKind {
    Book,
    Doorway,
    /// A commit's mark on the floor of a git history hall; its entry's name is what
    /// the HUD says about it, its path what `gitlog::show` reads it by.
    Commit,
    /// A unit of a rack in the engine room: its entry's name is the
    /// process's, its path the process's folder in `/proc`.
    Process,
}

/// A screen-space label that follows a point in the world.
#[derive(Component)]
pub struct WorldLabel {
    pub anchor: Vec3,
    pub room: PathBuf,
    /// Colour of its text, which fades with distance.
    pub color: Color,
    /// Hidden further away than this.
    pub range: f32,
}

/// On the label of the doorway to the history hall of `repo`: it says how
/// many commits there are, once that is known (`shown`).
#[derive(Component)]
pub struct CommitsLabel {
    pub repo: PathBuf,
    pub shown: Option<usize>,
}

#[derive(Resource)]
struct Assets3d {
    floor: Mat,
    wall: Mat,
    ceiling: Mat,
    wood: Mat,
    trim: Mat,
    lamp: Mat,
    /// The threads of a cobweb.
    web: Mat,
    /// Fireplace: its flagstone masonry, the sooty inside of the firebox,
    /// the fire dogs, the logs' bark and cut ends, the embers under them,
    /// the flames (`fire`, and their brighter heart) and the smoke.
    stone: Mat,
    soot: Mat,
    iron: Mat,
    bark: Mat,
    end_grain: Mat,
    ember: Mat,
    fire: Mat,
    fire_core: Mat,
    smoke: Mat,
    /// A tongue of flame one metre high and wide, standing on the origin,
    /// and a puff of smoke one metre across.
    tongue: Handle<Mesh>,
    puff: Handle<Mesh>,
    /// The statues of a repository's authors, and the plinths of models.
    marble: Mat,
    /// The squares of a sculpture hall's floor (see `marble.rs`).
    marble_pale: Mat,
    marble_dark: Mat,
    /// The open README on its plinth: its pages and its cover.
    paper: Mat,
    leather: Mat,
    /// White material for books; their colours come from vertex colours.
    book: Mat,
    /// Books of executable files: their usual vertex colour, with darker
    /// circuit-board traces over it (see `pcb.rs`).
    circuit: Mat,
    /// Books of `/dev/random` and `/dev/urandom`, whose colours keep
    /// changing (see `cycle_random_hues`).
    random: [Mat; 2],
    /// The screen that hangs in the engine room, and the image it shows
    /// (see `htop.rs`).
    screen: Mat,
    screen_image: Handle<Image>,
    /// Pictures (see `pictures.rs`): their frames, a canvas with nothing
    /// on it yet, and the shape of a canvas.
    gilt: Mat,
    blank: Mat,
    canvas: Handle<Mesh>,
    /// The machines of the halls of machinery (see `machinery.rs`): bare
    /// and painted metal, copper and brass, the face of a dial and its
    /// red needle, and the black of a pit with nothing in it.
    steel: Mat,
    cast: Mat,
    copper: Mat,
    brass: Mat,
    dial: Mat,
    needle: Mat,
    void: Mat,
    /// A cylinder one metre high and across, standing on its end about
    /// the origin: whatever is round is made of it.
    drum: Handle<Mesh>,
    /// The grand rotunda (see `grand.rs`): the ribs of its dome, the
    /// slopes and the sunk panels of the coffers between them, the gilt
    /// rosettes on those and the boss at the top of it; the water of its
    /// fountain, lying and falling.
    plaster: Mat,
    coffer: Mat,
    umber: Mat,
    rosette: Mat,
    water: Mat,
    spray: Mat,
}

/// Degrees of hue the random devices' books turn through per second.
const RANDOM_HUE_SPEED: f32 = 90.0;

fn random_book_color(which: usize, secs: f32) -> Color {
    // The two devices are half a turn apart.
    let hue = (secs * RANDOM_HUE_SPEED + which as f32 * 180.0).rem_euclid(360.0);
    Color::hsl(hue, 0.95, 0.55)
}

fn cycle_random_hues(
    time: Res<Time>,
    assets: Res<Assets3d>,
    mut materials: ResMut<Assets<RoomMaterial>>,
) {
    for (i, handle) in assets.random.iter().enumerate() {
        if let Some(mut m) = materials.get_mut(handle) {
            let color = random_book_color(i, time.elapsed_secs());
            m.base.base_color = color;
            // A faint glow, so they stand out on a dim shelf.
            m.base.emissive = color.to_linear() * 0.6;
        }
    }
}

fn setup_assets(
    mut commands: Commands,
    mut materials: ResMut<Assets<RoomMaterial>>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    let data = vec![[0.0f32; 4]; SLOTS * SLOT_STRIDE];
    let buffer = buffers.add(ShaderBuffer::from(data.clone()));
    let shadows = buffers.add(ShaderBuffer::from(vec![0u32; shadow::LAYERS * shadow::LAYER_WORDS]));
    let extension = PortalClip {
        windows: buffer.clone(),
        shadows: shadows.clone(),
    };
    commands.insert_resource(ShadowMaps { buffer: shadows });
    commands.insert_resource(ClipWindows { buffer, data });
    let mut add = |base: StandardMaterial| {
        materials.add(RoomMaterial {
            base,
            extension: extension.clone(),
        })
    };
    let mut mat = |color: Color, roughness: f32| {
        add(StandardMaterial {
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
        web: mat(Color::srgb(0.78, 0.78, 0.75), 1.0),
        stone: Handle::default(),
        soot: mat(Color::srgb(0.05, 0.04, 0.04), 1.0),
        iron: mat(Color::srgb(0.10, 0.10, 0.11), 0.5),
        bark: mat(Color::srgb(0.17, 0.11, 0.07), 0.95),
        end_grain: mat(Color::srgb(0.60, 0.45, 0.28), 0.9),
        ember: Handle::default(),
        fire: Handle::default(),
        fire_core: Handle::default(),
        smoke: Handle::default(),
        tongue: meshes.add(tongue_mesh()),
        puff: meshes.add(boxes_mesh(&[(Transform::IDENTITY, [1.0; 4])])),
        marble: mat(Color::srgb(0.84, 0.82, 0.78), 0.45),
        marble_pale: Handle::default(),
        marble_dark: Handle::default(),
        paper: mat(Color::srgb(0.93, 0.89, 0.78), 0.9),
        leather: mat(Color::srgb(0.33, 0.07, 0.06), 0.55),
        book: mat(Color::WHITE, 0.85),
        circuit: Handle::default(),
        random: [0, 1].map(|i| mat(random_book_color(i, 0.0), 0.5)),
        screen: Handle::default(),
        screen_image: images.add(htop::image()),
        gilt: mat(Color::srgb(0.62, 0.45, 0.14), 0.4),
        blank: mat(Color::srgb(0.86, 0.83, 0.75), 0.95),
        canvas: meshes.add(pictures::canvas_mesh()),
        steel: mat(Color::srgb(0.62, 0.64, 0.66), 0.35),
        cast: mat(Color::srgb(0.13, 0.2, 0.18), 0.55),
        copper: mat(Color::srgb(0.72, 0.38, 0.2), 0.4),
        brass: mat(Color::srgb(0.78, 0.6, 0.25), 0.35),
        dial: mat(Color::srgb(0.92, 0.9, 0.82), 0.8),
        needle: mat(Color::srgb(0.7, 0.05, 0.04), 0.5),
        void: mat(Color::BLACK, 1.0),
        drum: meshes.add(Mesh::from(Cylinder::new(0.5, 1.0))),
        plaster: mat(Color::srgb(0.90, 0.83, 0.66), 0.9),
        coffer: mat(Color::srgb(0.66, 0.50, 0.27), 0.9),
        umber: mat(Color::srgb(0.40, 0.27, 0.14), 0.9),
        rosette: mat(Color::srgb(0.95, 0.72, 0.25), 0.45),
        water: Handle::default(),
        spray: Handle::default(),
    };
    let assets = Assets3d {
        water: add(StandardMaterial {
            base_color: Color::srgb(0.10, 0.30, 0.36),
            emissive: LinearRgba::rgb(0.01, 0.05, 0.07),
            perceptual_roughness: 0.12,
            ..default()
        }),
        spray: add(StandardMaterial {
            base_color: Color::srgb(0.75, 0.88, 0.95),
            emissive: LinearRgba::rgb(0.35, 0.5, 0.6),
            perceptual_roughness: 0.3,
            ..default()
        }),
        ..assets
    };
    let mut marble = |dark: bool| {
        add(StandardMaterial {
            base_color_texture: Some(images.add(marble::texture(dark))),
            // Polished.
            perceptual_roughness: 0.22,
            // Mesh UVs are in metres.
            uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(1.0 / marble::TILE_METRES)),
            ..default()
        })
    };
    let assets = Assets3d { marble_pale: marble(false), marble_dark: marble(true), ..assets };
    let assets = Assets3d {
        screen: add(htop::material(assets.screen_image.clone())),
        circuit: add(StandardMaterial {
            base_color_texture: Some(images.add(pcb::texture())),
            perceptual_roughness: 0.85,
            // Mesh UVs are in metres.
            uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(1.0 / pcb::TILE_METRES)),
            ..default()
        }),
        lamp: add(StandardMaterial {
            base_color: Color::srgb(1.0, 0.9, 0.7),
            emissive: LinearRgba::rgb(6.0, 4.5, 2.5),
            ..default()
        }),
        stone: add(StandardMaterial {
            base_color_texture: Some(images.add(flagstone::texture())),
            perceptual_roughness: 0.9,
            // Mesh UVs are in metres.
            uv_transform: bevy::math::Affine2::from_scale(Vec2::splat(1.0 / flagstone::TILE_METRES)),
            ..default()
        }),
        // What glows is black but for its glow, so the fire's own light
        // (which is out in front of it) doesn't wash its colour out.
        ember: add(StandardMaterial {
            base_color: Color::BLACK,
            emissive: LinearRgba::rgb(1.3, 0.2, 0.02),
            ..default()
        }),
        fire: add(StandardMaterial {
            base_color: Color::BLACK,
            emissive: LinearRgba::rgb(2.3, 0.45, 0.025),
            ..default()
        }),
        fire_core: add(StandardMaterial {
            base_color: Color::BLACK,
            emissive: LinearRgba::rgb(4.2, 2.1, 0.3),
            ..default()
        }),
        smoke: add(StandardMaterial {
            base_color: Color::srgba(0.24, 0.23, 0.23, 0.3),
            perceptual_roughness: 1.0,
            alpha_mode: AlphaMode::Blend,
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
        l.contains(place.to_local(pos), explorer.free_floors(path, l))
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

/// Finds the known rooms (see the module docs), with their placements and
/// the doorways between them and into the rooms just beyond them, through
/// which those can be seen in turn. Where there are more than `MAX_ROOMS`
/// the nearest are taken. The directory listings needed are read a few per
/// frame.
fn refresh_known(
    mut explorer: ResMut<Explorer>,
    player: Single<&Transform, With<Player>>,
    mut seen: ResMut<SeenRooms>,
    time: Res<Time>,
) {
    let timing = perf::span("refresh_known");
    let now = time.elapsed_secs();
    let pos = feet(&player);
    let explorer = &mut *explorer;
    let cur = explorer.current.clone();
    let cur_place = explorer.places.get(&cur).copied().unwrap_or(Place::IDENTITY);
    explorer.layout(&cur);
    seen.0.insert(cur.clone(), now);

    let mut places = HashMap::new();
    let mut dists = HashMap::new();
    let mut portals: HashMap<Cell, Vec<Portal>> = HashMap::new();
    let mut reads = LAYOUTS_PER_FRAME;
    // Known rooms found but not yet visited: (distance to the furthest
    // doorway on the way there, room, placement). Known rooms are reached
    // through known rooms, so none is left undiscovered.
    let mut frontier = vec![(0.0f32, cur.clone(), cur_place)];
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
            } else if reads > 0 {
                let l = explorer.layout(p);
                // Asking again for a layout that is still pending reads
                // nothing from disk.
                reads -= !l.pending as usize;
                Some(l)
            } else {
                None
            }
        };
        let Some(l) = layout(explorer, &path) else {
            continue;
        };
        // The current room's parent and nearest children are wanted as
        // they are; other rooms only if seen.
        let here = path == cur;
        let mut children: Vec<(f32, &Door)> = l
            .doors
            .iter()
            // Nothing is behind a locked door.
            .filter(|door| door.locked.is_none() && !places.contains_key(&door.entry.path))
            .map(|door| (dist.max(link_child(&mut portals, &path, place, door, pos)), door))
            .collect();
        if here {
            children.sort_by(|a, b| a.0.total_cmp(&b.0));
        }
        for (i, (d, door)) in children.into_iter().enumerate() {
            let child = &door.entry.path;
            if here && i < MAX_NEIGHBOURS {
                seen.0.insert(child.clone(), now);
            }
            if seen.recently(child, now) {
                frontier.push((d, child.clone(), place.compose(door.child_place)));
            }
        }
        if let Some(parent) = path.parent().filter(|p| l.has_entrance && !places.contains_key(*p))
            && let Some(pl) = layout(explorer, parent)
            && let Some(door) = pl.door_to(&path)
        {
            let parent_place = place.compose(door.child_place.inverse());
            let d = dist.max(link_child(&mut portals, parent, parent_place, door, pos));
            if here {
                seen.0.insert(parent.to_path_buf(), now);
            }
            if seen.recently(parent, now) {
                frontier.push((d, parent.to_path_buf(), parent_place));
            }
        }
    }
    timing.note(|| format!("{} rooms known, {} laid out", places.len(), explorer.layouts.len()));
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
    shadows: Res<ShadowMaps>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
) {
    let timing = perf::span("stream_rooms");
    let explorer = &mut *explorer;

    // Despawn rooms that are no longer known, or everything after a reload.
    let despawn_all = std::mem::take(&mut explorer.despawn_all);
    let gone: HashSet<PathBuf> = explorer
        .spawned
        .keys()
        .filter(|path| despawn_all || !explorer.places.contains_key(*path))
        .cloned()
        .collect();
    for path in &gone {
        if let Some(s) = explorer.spawned.remove(path) {
            commands.entity(s.root).despawn();
            explorer.free_slot(s.room_slot);
            explorer.free_slot(s.corridor_slot);
            explorer.free_layers.extend(s.layers);
        }
    }
    for (e, label) in &labels {
        if gone.contains(&label.room) {
            commands.entity(e).despawn();
        }
    }
    if !gone.is_empty() {
        perf::log(|| format!("despawned {} rooms{}", gone.len(), if despawn_all { " (all of them: a reload or a new layout)" } else { "" }));
    }

    // Spawn the known rooms that are laid out, the nearest first.
    let mut candidates: Vec<(f32, &PathBuf)> = explorer
        .dists
        .iter()
        .filter(|(p, _)| !explorer.spawned.contains_key(*p) && explorer.layouts.contains_key(*p))
        .map(|(p, d)| (*d, p))
        .collect();
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let waiting = candidates.len();
    timing.note(|| format!("{} despawned, {} waiting to be built, {} built", gone.len(), waiting, explorer.spawned.len()));
    let chosen: Vec<PathBuf> = candidates
        .into_iter()
        .take(SPAWNS_PER_FRAME)
        .map(|(_, p)| p.clone())
        .collect();

    for path in chosen {
        let layout = explorer.layout(&path);
        let place = explorer.places[&path];
        let slots = (explorer.alloc_slot(), explorer.alloc_slot());
        let timing = perf::span("build room");
        timing.note(|| path.display().to_string());
        let (s, maps) = spawn_room(&mut commands, &assets, &mut meshes, &layout, place, slots, &mut explorer.free_layers);
        perf::log(|| {
            format!(
                "built {} in {:.2} ms: {} books, {} pictures, {} doors, {} floors, {} shadow maps",
                path.display(),
                timing.elapsed().as_secs_f64() * 1000.0,
                layout.books.len(),
                layout.pictures.len(),
                layout.doors.len(),
                layout.floors.max(1),
                maps.len(),
            )
        });
        drop(timing);
        explorer.spawned.insert(path, s);
        // Touching the buffer sends all of it to the GPU again: only when
        // there is something new in it.
        if !maps.is_empty()
            && let Some(mut buffer) = buffers.get_mut(&shadows.buffer)
            && let Some(gpu) = buffer.cast_slice_mut::<u32>()
        {
            for (layer, map) in maps {
                gpu[layer as usize * shadow::LAYER_WORDS..][..shadow::LAYER_WORDS].copy_from_slice(&map);
            }
        }
    }
}

/// Shows only the rooms the camera can see into: starting from the current
/// room, follows each doorway that is in front of the camera, narrowing the
/// visible part of the screen (the window) to the doorway's outline on
/// screen, until it is empty. Doorways are followed into rooms that aren't
/// loaded too, and rooms whose window is large enough are noted in
/// `SeenRooms`, which is what gets them loaded. Each room is then drawn clipped to its window
/// (see `portal_clip.wesl`), which is also given each room's lights. Also marks
/// the `Nearby` rooms.
#[allow(clippy::too_many_arguments)]
fn cull_rooms(
    mut commands: Commands,
    explorer: Res<Explorer>,
    camera: Single<(&Camera, &Transform), With<Player>>,
    mut visible: ResMut<VisibleRooms>,
    mut seen: ResMut<SeenRooms>,
    time: Res<Time>,
    mut visibility: Query<&mut Visibility>,
    nearby: Query<Has<Nearby>>,
    mut debug: ResMut<PortalDebug>,
    mut clip: ResMut<ClipWindows>,
    mut buffers: ResMut<Assets<ShaderBuffer>>,
) {
    let _timing = perf::span("cull_rooms");
    let debug = &mut *debug;
    debug.doorways.clear();
    let (camera, tf) = *camera;
    let eye = tf.translation;
    let clip_from_world = camera.clip_from_view() * tf.to_matrix().inverse();

    // Start in the current room, or its corridor if the camera is in that.
    let cur = explorer.current.as_path();
    let in_corridor = explorer.cached_layout(cur).zip(explorer.places.get(cur)).is_some_and(
        |(l, place)| l.in_corridor(place.to_local(eye)),
    );
    let start = if in_corridor {
        Cell::Corridor(cur.to_path_buf())
    } else {
        Cell::Room(cur.to_path_buf())
    };
    // Window of each cell seen, as a convex polygon in NDC.
    let mut windows: HashMap<Cell, Vec<Vec2>> = HashMap::new();
    // Rooms seen through a window large enough to count.
    let mut seen_now = vec![cur.to_path_buf()];
    let mut stack = vec![(start.clone(), SCREEN.to_vec(), 0)];
    while let Some((cell, window, depth)) = stack.pop() {
        if windows.contains_key(&cell) {
            continue;
        }
        if depth < MAX_PORTAL_DEPTH {
            for portal in explorer.portals.get(&cell).into_iter().flatten() {
                if windows.contains_key(&portal.to) {
                    continue;
                }
                let bounds = portal.bounds();
                let next = if bounds.distance(eye) < PORTAL_NEAR {
                    window.clone()
                } else if (eye - bounds.center()).dot(portal.inward) <= 0.0 {
                    // Seen from behind.
                    continue;
                } else {
                    let outline = convex_hull(
                        screen_points(clip_from_world, &portal.corners)
                            .into_iter()
                            .chain(screen_points(clip_from_world, &portal.far_corners))
                            .collect(),
                    );
                    clip_polygon(&outline, &window)
                };
                let area = polygon_area(&next);
                if area >= MIN_SEEN_AREA {
                    seen_now.push(portal.to.path().to_path_buf());
                }
                if area > 1e-7 {
                    if debug.on {
                        debug.doorways.push((portal.corners, matches!(portal.to, Cell::Room(_))));
                    }
                    stack.push((portal.to.clone(), next, depth + 1));
                }
            }
        }
        windows.insert(cell, window);
    }

    // The windows and lights for the shader. The cell the camera is in
    // isn't clipped.
    let mut data = vec![[0.0f32; 4]; SLOTS * SLOT_STRIDE];
    type Pairs<const N: usize> = [[[f32; 4]; 2]; N];
    let mut write = |slot: u32, cell: Cell, lights: Pairs<3>, rings: Pairs<2>, spots: [[f32; 4]; SPOT_ROWS]| {
        let lights: Vec<[f32; 4]> = lights.into_iter().flatten().chain(rings.into_iter().flatten()).chain(spots).collect();
        if slot == 0 {
            return;
        }
        let (window, dst) = data[slot as usize * SLOT_STRIDE..][..SLOT_STRIDE].split_at_mut(MAX_EDGES + 1);
        dst.copy_from_slice(&lights);
        if let Some(w) = windows.get(&cell).filter(|_| cell != start) {
            write_window(window, w);
        }
    };
    const NONE: [[f32; 4]; 2] = [[0.0; 4]; 2];
    for (path, s) in &explorer.spawned {
        write(s.room_slot, Cell::Room(path.clone()), [s.lamps, NONE, s.fire], [s.ring, s.crown], s.spots);
        // A corridor is lit from both ends: by its room's lamps and by
        // the parent's.
        let parent = path.parent().and_then(|p| explorer.spawned.get(p));
        let (lamps, ring) = parent.map_or((NONE, NONE), |p| (p.lamps, p.ring));
        // The spotlights are aimed at the pile, and stay in the room.
        write(s.corridor_slot, Cell::Corridor(path.clone()), [s.lamps, lamps, NONE], [s.ring, ring], [[0.0; 4]; SPOT_ROWS]);
    }
    if data != clip.data
        && let Some(mut buffer) = buffers.get_mut(&clip.buffer)
        && let Some(gpu) = buffer.cast_slice_mut::<[f32; 4]>()
    {
        gpu.copy_from_slice(&data);
        clip.data = data;
    }

    let show = |on: bool| if on { Visibility::Inherited } else { Visibility::Hidden };
    for (path, s) in &explorer.spawned {
        if let Ok(mut v) = visibility.get_mut(s.meshes) {
            v.set_if_neq(show(windows.contains_key(&Cell::Room(path.clone()))));
        }
        if let Ok(mut v) = visibility.get_mut(s.corridor) {
            v.set_if_neq(show(windows.contains_key(&Cell::Corridor(path.clone()))));
        }
        let near = is_nearby(cur, path);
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
        let drawn = || windows.keys().filter(|c| explorer.spawned.contains_key(c.path()));
        debug.corridors = drawn().filter(|c| matches!(c, Cell::Corridor(_))).count();
        debug.rooms = drawn().count() - debug.corridors;
    }
    let now = time.elapsed_secs();
    seen.0.retain(|_, t| now - *t < SEEN_KEEP);
    for path in seen_now {
        seen.0.insert(path, now);
    }
    let rooms: HashMap<PathBuf, Vec<Vec2>> = windows
        .into_iter()
        .filter_map(|(c, w)| match c {
            Cell::Room(p) => Some((p, w)),
            Cell::Corridor(_) => None,
        })
        .collect();
    if visible.0 != rooms {
        visible.0 = rooms;
    }
}

/// Writes a window into its slot of the shader's buffer: a header with the
/// number of edges, then each edge as a normalised line equation, positive
/// inside. Keeps the longest edges if there are too many.
fn write_window(slot: &mut [[f32; 4]], window: &[Vec2]) {
    debug_assert_eq!(slot.len(), MAX_EDGES + 1);
    let mut edges: Vec<(f32, [f32; 4])> = (0..window.len())
        .filter_map(|i| {
            let (a, b) = (window[i], window[(i + 1) % window.len()]);
            let len = (b - a).length();
            let n = (b - a).perp() / len;
            (len > 1e-6).then_some((len, [n.x, n.y, -n.dot(a), 0.0]))
        })
        .collect();
    edges.sort_by(|a, b| b.0.total_cmp(&a.0));
    edges.truncate(MAX_EDGES);
    slot[0] = [edges.len() as f32, 0.0, 0.0, 0.0];
    for (dst, (_, e)) in slot[1..].iter_mut().zip(edges) {
        *dst = e;
    }
}

/// Screen positions (NDC) of the corners of a convex polygon, clipped
/// against the camera plane so parts behind the camera don't wrap around.
/// Empty if it is entirely behind the camera.
fn screen_points(clip_from_world: Mat4, corners: &[Vec3; 4]) -> Vec<Vec2> {
    const MIN_W: f32 = 1e-3;
    let clip = corners.map(|c| clip_from_world * c.extend(1.0));
    let mut out = Vec::with_capacity(5);
    for i in 0..4 {
        let (a, b) = (clip[i], clip[(i + 1) % 4]);
        if a.w > MIN_W {
            out.push(a.xy() / a.w);
        }
        if (a.w > MIN_W) != (b.w > MIN_W) {
            let p = a.lerp(b, (MIN_W - a.w) / (b.w - a.w));
            out.push(p.xy() / p.w);
        }
    }
    out
}

/// Convex hull of points, counter-clockwise (monotone chain).
fn convex_hull(mut points: Vec<Vec2>) -> Vec<Vec2> {
    points.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    points.dedup();
    if points.len() < 3 {
        return points;
    }
    let mut hull: Vec<Vec2> = Vec::with_capacity(points.len() + 1);
    for pass in [false, true] {
        let start = hull.len();
        let ordered: Box<dyn Iterator<Item = &Vec2>> =
            if pass { Box::new(points.iter().rev()) } else { Box::new(points.iter()) };
        for &p in ordered {
            while hull.len() >= start + 2 {
                let (a, b) = (hull[hull.len() - 2], hull[hull.len() - 1]);
                if (b - a).perp_dot(p - a) > 0.0 {
                    break;
                }
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    hull
}

/// The part of convex polygon `poly` inside convex polygon `window`, both
/// counter-clockwise (Sutherland-Hodgman).
fn clip_polygon(poly: &[Vec2], window: &[Vec2]) -> Vec<Vec2> {
    let mut out = poly.to_vec();
    for i in 0..window.len() {
        if out.is_empty() {
            break;
        }
        let (a, b) = (window[i], window[(i + 1) % window.len()]);
        let side = |p: Vec2| (b - a).perp_dot(p - a);
        let input = std::mem::take(&mut out);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                out.push(p + (q - p) * (sp / (sp - sq)));
            }
        }
    }
    out
}

/// Area of a counter-clockwise polygon (0 for fewer than three corners).
fn polygon_area(poly: &[Vec2]) -> f32 {
    (0..poly.len())
        .map(|i| poly[i].perp_dot(poly[(i + 1) % poly.len()]))
        .sum::<f32>()
        / 2.0
}

/// Whether `p` is inside a counter-clockwise convex polygon.
fn polygon_contains(poly: &[Vec2], p: Vec2) -> bool {
    (0..poly.len()).all(|i| {
        let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
        (b - a).perp_dot(p - a) >= 0.0
    })
}

/// Collects the pieces of a room before spawning them.
struct Builder {
    place: Place,
    meshes: Vec<(Transform, Mat)>,
    /// Boxes of the entrance corridor, drawn separately (see `cull_rooms`).
    corridor: Vec<(Transform, Mat)>,
    /// Whether `block` currently adds to `corridor`.
    in_corridor: bool,
    /// The round tops of arched doorways, and those in the corridor.
    arches: Vec<(Arch, Mat)>,
    corridor_arches: Vec<(Arch, Mat)>,
    /// Flat faces that aren't sides of boxes.
    quads: Vec<(Quad, Mat)>,
    solids: Vec<Obb>,
    /// The room's lamps, if they hang in a ring, and the spotlights on its
    /// pile of commits.
    ring: Option<RingLight>,
    /// A second ring of lamps: the one that hangs from the dome of a grand
    /// rotunda.
    crown: Option<RingLight>,
    spots: Vec<Spot>,
    labels: Vec<(Vec3, String, LabelStyle)>,
    /// Where the fireplace's light goes, if the room has one.
    fire: Option<Vec3>,
    /// Which of the room's lights blinks, if one does.
    blink: Option<usize>,
    /// The fire's tongues of flame, and where its smoke rises from.
    flames: Vec<Flame>,
    licks: Option<Vec3>,
    smoke: Option<Smoke>,
}

impl Builder {
    /// What `block` currently adds to.
    fn target(&mut self) -> &mut Vec<(Transform, Mat)> {
        if self.in_corridor { &mut self.corridor } else { &mut self.meshes }
    }

    /// Adds a box given by room-local min/max corners.
    fn block(&mut self, min: Vec3, max: Vec3, mat: &Mat, solid: bool) {
        let size = max - min;
        if size.min_element() <= 0.0 {
            return;
        }
        self.target().push((
            Transform::from_translation((min + max) / 2.0).with_scale(size),
            mat.clone(),
        ));
        if solid {
            self.solids.push(self.place.boxed(min, max));
        }
    }

    /// Adds a box given by its min/max corners in `frame`, which is in
    /// room space.
    fn block_in(&mut self, frame: Place, min: Vec3, max: Vec3, mat: &Mat, solid: bool) {
        if frame.is_square() {
            // Still square to the room: exactly so.
            let b = frame.aabb(min, max);
            return self.block(b.min, b.max, mat, solid);
        }
        let size = max - min;
        if size.min_element() <= 0.0 {
            return;
        }
        self.target().push((
            Transform::from_translation(frame.apply((min + max) / 2.0))
                .with_rotation(frame.rotation())
                .with_scale(size),
            mat.clone(),
        ));
        if solid {
            self.solid_in(frame, min, max);
        }
    }

    /// Something to walk into: a box given as for `block_in`.
    fn solid_in(&mut self, frame: Place, min: Vec3, max: Vec3) {
        self.solids.push(self.place.compose(frame).boxed(min, max));
    }

    /// A box-shaped beam `thick` high and `wide` across, from one point to
    /// another (room space), which needn't be level with each other.
    fn beam(&mut self, mat: &Mat, from: Vec3, to: Vec3, thick: f32, wide: f32) {
        let along = to - from;
        let level = along.xz().length();
        let rotation = Quat::from_rotation_y((-along.z).atan2(along.x)) * Quat::from_rotation_z(along.y.atan2(level));
        self.meshes.push((
            Transform::from_translation((from + to) / 2.0)
                .with_rotation(rotation)
                .with_scale(Vec3::new(along.length(), thick, wide)),
            mat.clone(),
        ));
    }

    /// A flat face with the given corners, in order round it, seen from
    /// the side `normal` points to.
    fn quad(&mut self, mat: &Mat, corners: [Vec3; 4], normal: Vec3) {
        self.quads.push((Quad { corners, normals: [normal; 4] }, mat.clone()));
    }

    fn label(&mut self, local: Vec3, text: String) {
        self.label_styled(local, text, LabelStyle::Plain);
    }

    fn label_styled(&mut self, local: Vec3, text: String, style: LabelStyle) {
        self.labels.push((self.place.apply(local), text, style));
    }

    /// The round top of an arched doorway at `point` (its centre, on the
    /// floor) leading along `outward`, between `from` and `to` along that
    /// direction.
    fn arch(&mut self, mat: &Mat, point: Vec3, outward: Vec3, from: f32, to: f32, kind: ArchKind) {
        let arch = Arch {
            centre: point + Vec3::Y * (DOOR_H - ARCH_R),
            outward,
            from,
            to,
            kind,
        };
        let target = if self.in_corridor { &mut self.corridor_arches } else { &mut self.arches };
        target.push((arch, mat.clone()));
    }

    /// A beam sloping along z, spanning `x0..x1`: its centre line runs from
    /// `low` to `high` (each z, y), raised by `lift`, and `thick` is its
    /// thickness measured vertically. The ends are cut square to the slope;
    /// with `trim` the beam is shortened so they stay within its z range.
    #[allow(clippy::too_many_arguments)]
    fn sloped(&mut self, mat: &Mat, x0: f32, x1: f32, low: Vec2, high: Vec2, lift: f32, thick: f32, trim: bool) {
        let d = high - low;
        let len = d.length();
        let across = thick * d.x.abs() / len;
        let cut = if trim { across * d.y.abs() / d.x.abs() } else { 0.0 };
        let mid = (low + high) / 2.0;
        self.meshes.push((
            Transform::from_xyz((x0 + x1) / 2.0, mid.y + lift, mid.x)
                .with_rotation(Quat::from_rotation_x((-d.y).atan2(d.x)))
                .with_scale(Vec3::new(x1 - x0, across, len - cut)),
            mat.clone(),
        ));
    }

    /// A railing along x (`along_x`) or z at `fixed`, between `from` and
    /// `to`, standing on height `y`. Without `end_posts` it can butt up
    /// against another railing's end without doubling its corner post.
    #[allow(clippy::too_many_arguments)]
    fn railing(
        &mut self,
        mat: &Mat,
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
        self.solids.push(self.place.boxed(lo.min(hi), lo.max(hi)));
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
        mat: &Mat,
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
        mat: &Mat,
        floor: &Mat,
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

    /// The wall across an end of the room (`z0..z1`) that is openly joined
    /// to a neighbouring room over the x range `open`: only what sticks out
    /// past the opening. That covers the end of the neighbour's side wall
    /// too, which can't be seen from here: the neighbour is only drawn
    /// where it shows through the opening.
    #[allow(clippy::too_many_arguments)]
    fn end_stubs(&mut self, mat: &Mat, y0: f32, height: f32, z0: f32, z1: f32, hw: f32, open: (f32, f32)) {
        let t = WALL_T;
        if open.0 > -hw + 1e-3 {
            self.block(Vec3::new(-hw - t, y0, z0), Vec3::new(open.0, y0 + height, z1), mat, true);
        }
        if open.1 < hw - 1e-3 {
            self.block(Vec3::new(open.1, y0, z0), Vec3::new(hw + t, y0 + height, z1), mat, true);
        }
    }

    /// Like `wall`, with openings `2 * half` wide.
    #[allow(clippy::too_many_arguments)]
    fn wall_cut(
        &mut self,
        mat: &Mat,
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

/// Mean age of a room's files (days) beyond which it has a cobweb, and
/// beyond which one of its lamps blinks.
const COBWEB_DAYS: f32 = 365.0;
const BLINK_DAYS: f32 = 3650.0;
/// Spokes of a cobweb, the rings of thread across them (as fractions of the
/// spokes' length), and how thick the threads are.
const WEB_SPOKES: usize = 5;
const WEB_RINGS: [f32; 4] = [0.3, 0.5, 0.72, 0.94];
const WEB_THREAD: f32 = 0.011;

/// A cobweb across a top corner of the room: spokes fanning out from
/// `corner` between the two walls (`u` and `v` point along them, into the
/// room) and sloping down from the ceiling, with rings of sagging thread
/// from spoke to spoke.
fn build_cobweb(b: &mut Builder, assets: &Assets3d, corner: Vec3, u: Vec3, v: Vec3, seed: &str) {
    let mut thread = |from: Vec3, to: Vec3| {
        let along = to - from;
        let tf = Transform::from_translation((from + to) / 2.0)
            .with_rotation(Quat::from_rotation_arc(Vec3::X, along.normalize()))
            .with_scale(Vec3::new(along.length(), WEB_THREAD, WEB_THREAD));
        b.meshes.push((tf, assets.web.clone()));
    };
    // Just clear of the walls and the ceiling.
    let hub = corner + (u + v - Vec3::Y) * 0.012;
    let spokes: Vec<Vec3> = (0..WEB_SPOKES)
        .map(|k| {
            let turn = k as f32 / (WEB_SPOKES - 1) as f32 * std::f32::consts::FRAC_PI_2;
            let dir = (u * turn.cos() + v * turn.sin() - Vec3::Y * 0.6).normalize();
            dir * (0.95 + 0.5 * layout::hash01(seed, 20 + k as u64))
        })
        .collect();
    for spoke in &spokes {
        thread(hub, hub + *spoke);
    }
    for pair in spokes.windows(2) {
        for ring in WEB_RINGS {
            let (from, to) = (pair[0] * ring, pair[1] * ring);
            let sag = (from + to) / 2.0 * 0.86;
            thread(hub + from, hub + sag);
            thread(hub + sag, hub + to);
        }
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
        arches: Vec::new(),
        corridor_arches: Vec::new(),
        quads: Vec::new(),
        solids: Vec::new(),
        ring: None,
        crown: None,
        spots: Vec::new(),
        labels: Vec::new(),
        fire: None,
        blink: None,
        flames: Vec::new(),
        licks: None,
        smoke: None,
    };
    let hw = l.width / 2.0;
    let d = l.depth;
    let t = WALL_T;
    let wall = assets.wall.clone();
    let trim = assets.trim.clone();
    let wood = assets.wood.clone();

    // Ends openly joined to a neighbouring room (see `Door::open`), with
    // the x range of the opening: there the room stops exactly where the
    // neighbour starts, instead of reaching under an end wall.
    let open_s = l.entrance;
    let open_n = l.doors.iter().find_map(|dr| dr.open);
    let z_n = if open_n.is_some() { -d } else { -d - t };
    let z_s = if open_s.is_some() { 0.0 } else { t };

    // A round room's shell (and what is in the middle of it) is another
    // matter altogether.
    let round = l.round.is_some();
    if let Some(shape) = &l.round {
        rotunda::shell(&mut b, assets, l, shape, floors);
    }
    for statue in &l.statues {
        rotunda::statue(&mut b, assets, statue);
    }
    if let Some(pile) = &l.pile {
        for &(min, max) in &pile.solids {
            b.solids.push(place.boxed(min, max));
        }
    }

    // Floor and ceiling.
    if !round {
        if l.sculpture {
            models::floor(&mut b, assets, l, (-hw - t, z_n), (hw + t, z_s));
        } else {
            machinery::floor(&mut b, assets, l, (-hw - t, z_n), (hw + t, z_s));
        }
        b.block(
            Vec3::new(-hw - t, top, z_n),
            Vec3::new(hw + t, top + 0.1, z_s),
            &assets.ceiling,
            false,
        );

        // Walls, one band per floor, with that floor's doorways.
        let doors = |w: Wall, floor: usize| -> Vec<f32> {
            l.doors
                .iter()
                .filter(|dr| dr.wall == w && dr.floor == floor && dr.open.is_none())
                .map(|dr| if w == Wall::North { dr.point.x } else { dr.point.z })
                .collect()
        };
        let no_doors: Vec<f32> = vec![];
        let entrance: Vec<f32> = if l.has_corridor() { vec![0.0] } else { vec![] };
        // Skirting along the side walls stops short of an end wall's own, but
        // runs right up to an open end.
        let sk_n = -d + if open_n.is_some() { 0.0 } else { 0.03 };
        let sk_s = if open_s.is_some() { 0.0 } else { -0.03 };
        let has_stairs = l.has_stairs();
        // Stretches of the west wall that get skirting: not inside the stairwell.
        let (well_n, well_s) = (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF);
        let west_skirting: Vec<(f32, f32)> = if has_stairs {
            vec![(sk_n, well_n), (well_s, sk_s)]
        } else {
            vec![(sk_n, sk_s)]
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
            match open_s {
                Some(open) => b.end_stubs(&wall, y0, band, 0.0, t, hw, open),
                None => b.wall(&wall, y0, band, true, true, 0.0, t, -hw - t, hw + t, south),
            }
            match open_n {
                Some(open) => b.end_stubs(&wall, y0, band, -d - t, -d, hw, open),
                None => b.wall(&wall, y0, band, true, true, -d - t, -d, -hw - t, hw + t, &north),
            }
            let above = |w: Wall| if floor + 1 < floors { doors(w, floor + 1) } else { vec![] };
            let fl = &assets.floor;
            b.wall_band(&wall, fl, y0, band, false, hw, hw + t, z_n, z_s, &east, &above(Wall::East));
            b.wall_band(&wall, fl, y0, band, false, -hw - t, -hw, z_n, z_s, &west, &above(Wall::West));

            // Skirting boards, interrupted at doorways. The side strips stop
            // short of the corners so they never share faces with the end
            // strips, and the west ones leave out the stairwell.
            let (k, sh) = (0.03, 0.12);
            if open_s.is_none() {
                b.wall(&trim, y0, sh, false, true, -k, 0.0, -hw, hw, south);
            }
            if open_n.is_none() {
                b.wall(&trim, y0, sh, false, true, -d, -d + k, -hw, hw, &north);
            }
            if let (0, Some(hz)) = (floor, l.hearth_z) {
                // The chimney breast stands on the skirting's stretch of wall.
                let hh = HEARTH_W / 2.0;
                for (from, to) in [(-d + k, hz - hh), (hz + hh, -k)] {
                    let inside: Vec<f32> = east.iter().copied().filter(|z| *z > from && *z < to).collect();
                    b.wall(&trim, y0, sh, false, false, hw - k, hw, from, to, &inside);
                }
            } else {
                b.wall(&trim, y0, sh, false, false, hw - k, hw, sk_n, sk_s, &east);
            }
            for &(from, to) in &west_skirting {
                let inside: Vec<f32> = west.iter().copied().filter(|z| *z > from && *z < to).collect();
                b.wall(&trim, y0, sh, false, false, -hw, -hw + k, from, to, &inside);
            }
        }

    }
    if !round && l.has_stairs() {
        build_stairwell(&mut b, assets, l, floors, top);
    }
    if let Some(hz) = l.hearth_z {
        // Up to the ceiling, or to the first gallery floor above it.
        let breast_top = if floors > 1 { FLOOR_H - SLAB_T } else { top };
        build_fireplace(&mut b, assets, hw, hz, breast_top);
    }
    if let Some(readme) = &l.readme {
        build_lectern(&mut b, assets, readme);
    }
    for model in &l.models {
        models::plinth(&mut b, assets, model);
    }
    engine::bases(&mut b, assets, l);
    htop::case(&mut b, assets, l, top);
    machinery::build(&mut b, assets, l);
    // Galleries around the open centre on the upper floors.
    // Railings along the edges of the open centre.
    let a = l.atrium_half();
    let (z_lo, z_hi) = (-d + GALLERY_W, -GALLERY_W);
    for floor in 1..if round { 0 } else { floors } {
        let y = floor as f32 * FLOOR_H;
        for (lo, hi) in l.gallery_rects() {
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
        b.railing(&trim, y, false, -a, z_lo, z_hi, true);
        b.railing(&trim, y, true, z_lo, -a + 0.05, a - 0.05, false);
        b.railing(&trim, y, true, z_hi, -a + 0.05, a - 0.05, false);
    }

    // Entrance corridor back to the parent.
    if l.has_corridor() {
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
            &wall,
            false,
        );
        b.block(Vec3::new(cw, 0.0, z0), Vec3::new(cw + t, DOOR_H, z1), &wall, true);
        b.block(Vec3::new(-cw - t, 0.0, z0), Vec3::new(-cw, DOOR_H, z1), &wall, true);
        if l.arched {
            // A vault from one arched doorway to the other.
            b.arch(&wall, Vec3::ZERO, Vec3::Z, z0, z1, ArchKind::Vault);
        }
        b.in_corridor = false;
        let parent = l
            .path
            .parent()
            // A filesystem root has no name of its own: show it whole
            // (`/`, or `C:\` on Windows).
            .map(|p| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().into_owned())
            .unwrap_or_default();
        let parent = parent.trim_end_matches(std::path::is_separator);
        let sep = std::path::MAIN_SEPARATOR;
        b.label(
            Vec3::new(0.0, DOOR_H + 0.4, -0.3),
            format!("back to {parent}{sep}"),
        );
    }

    // Door frames, for subfolders and for the entrance back to the parent
    // (in the south wall, whose inner face is z = 0).
    let entrance_frame = l.has_corridor().then_some((Vec3::ZERO, Vec3::Z, l.arched));
    let subfolder_doors = l.doors.iter().filter(|dr| dr.floor < floors && dr.open.is_none());
    let frames = subfolder_doors
        .clone()
        .map(|dr| (dr.point, dr.outward, dr.arched))
        .chain(entrance_frame)
        .filter(|_| !round);
    for (point, outward, arched) in frames {
        let side = Vec3::new(outward.z, 0.0, -outward.x).abs();
        let depth_axis = outward.abs();
        let inward = -outward * 0.06;
        // An arch's posts stop where its round top springs from.
        let post_h = if arched { DOOR_H - ARCH_R } else { DOOR_H };
        for s in [-1.0, 1.0] {
            let c = point + side * s * (DOOR_W / 2.0 + FRAME_W / 2.0) + inward;
            let half = side * (FRAME_W / 2.0) + depth_axis * 0.06;
            b.block(c - half, c + half + Vec3::Y * post_h, &trim, false);
        }
        if arched {
            // The frame's round top, and the wall filling the doorway's
            // square corners above it (just short of the wall's faces, so
            // as not to lie in them).
            b.arch(&trim, point, outward, -0.12, 0.0, ArchKind::Frame);
            b.arch(&wall, point, outward, 0.002, WALL_T - 0.002, ArchKind::Fill);
            continue;
        }
        let c = point + inward + Vec3::Y * (DOOR_H + 0.07);
        let half = side * (DOOR_W / 2.0 + 0.14) + depth_axis * 0.06 + Vec3::Y * 0.07;
        b.block(c - half, c + half, &trim, false);
    }
    // Locked doors, shutting the doorways of folders that can't be read:
    // a panelled door set back in the wall, with a padlock on its hasp and
    // the error at chest height.
    for dr in l.doors.iter().filter(|dr| dr.floor < floors && dr.open.is_none()) {
        let Some(err) = &dr.locked else {
            continue;
        };
        // +x along the wall, +z back into the room, the door's face at
        // z = -LOCKED_DOOR_INSET.
        let frame = dr.frame();
        let face = -LOCKED_DOOR_INSET;
        let hw = DOOR_W / 2.0;
        b.block_in(frame, Vec3::new(-hw, 0.0, face - 0.06), Vec3::new(hw, DOOR_H, face), &wood, false);
        // Something to walk into, flush with the wall so as not to catch
        // on in passing.
        b.solid_in(frame, Vec3::new(-hw, 0.0, -WALL_T), Vec3::new(hw, DOOR_H, 0.0));
        // Raised rails and stiles round two panels.
        let rail = 0.16;
        for (y0, y1) in [(0.0, 0.24), (1.02, 1.02 + rail), (DOOR_H - rail, DOOR_H)] {
            b.block_in(frame, Vec3::new(-hw, y0, face), Vec3::new(hw, y1, face + 0.025), &trim, false);
        }
        for (x0, x1) in [(-hw, -hw + rail), (hw - rail, hw)] {
            b.block_in(frame, Vec3::new(x0, 0.24, face), Vec3::new(x1, DOOR_H - rail, face + 0.025), &trim, false);
        }
        // The hasp across the edge of the door, and the padlock hanging
        // from it: its shackle and its body.
        let iron = &assets.iron;
        let (x, y) = (hw - 0.2, 1.02 + rail / 2.0);
        b.block_in(frame, Vec3::new(x - 0.12, y - 0.03, face + 0.025), Vec3::new(hw, y + 0.03, face + 0.04), iron, false);
        for s in [-1.0, 1.0] {
            let sx = x + s * 0.035;
            b.block_in(frame, Vec3::new(sx - 0.01, y - 0.1, face + 0.04), Vec3::new(sx + 0.01, y + 0.02, face + 0.06), iron, false);
        }
        b.block_in(frame, Vec3::new(x - 0.07, y - 0.22, face + 0.03), Vec3::new(x + 0.07, y - 0.1, face + 0.075), iron, false);
        b.label(dr.point - dr.outward * 0.05 + Vec3::Y * LOCKED_NOTE_Y, format!("cannot read this folder: {err}"));
    }

    // Signs for subfolders; the way into a repository's history is not a
    // folder, and is marked as git's.
    for dr in subfolder_doors {
        let at = dr.point - dr.outward * 0.3 + Vec3::Y * (DOOR_H + 0.45);
        if dr.arched {
            // The count is filled in once git has it (see `CommitsLabel`).
            b.label_styled(at, gitlog::door_label(None), LabelStyle::Git);
        } else {
            b.label(at, format!("{}/", dr.entry.name));
        }
    }

    // A git history hall's milestones.
    for c in &l.captions {
        b.label_styled(c.pos, c.text.clone(), c.style);
    }

    // Bookcases. Pieces are described in the unit's own frame (front = +z)
    // and rotated into room space.
    for u in l.units.iter().filter(|u| u.floor() < floors) {
        let hu = UNIT_W / 2.0;
        let hd = u.kind.depth() / 2.0;
        let h = u.kind.height();
        let piece = |b: &mut Builder, min: Vec3, max: Vec3| b.block_in(u.place, min, max, &wood, false);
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
        b.solid_in(u.place, Vec3::new(-hu - 0.02, 0.0, -hd), Vec3::new(hu + 0.02, h, hd));
        if let Some(label) = &u.label {
            b.label(u.place.pos + Vec3::Y * (h + 0.25), label.clone());
        }
    }

    // Pictures: their frames. The canvases are entities of their own (see
    // `pictures::spawn`).
    for picture in l.pictures.iter().filter(|p| p.floor() < floors) {
        pictures::frame(&mut b, assets, picture);
    }
    for stand in &l.stands {
        pictures::stand(&mut b, assets, *stand);
    }

    // Ceiling lamps, roughly one per 10 m of depth unless the layout says
    // otherwise, each with a light just below it. Lights without a lamp
    // stand for the lamps of openly joined rooms, so the light is even
    // across the join.
    let lamp_count = ((d / 10.0).ceil() as usize).max(1);
    let row = l.lamps.unwrap_or(LampRow {
        x: 0.0,
        z: -d * 0.5 / lamp_count as f32,
        step: -d / lamp_count as f32,
        count: lamp_count,
        before: 0,
        after: 0,
    });
    // A round room's lamps hang in a ring instead (see `rotunda::shell`).
    let row = if round { LampRow { count: 0, before: 0, after: 0, ..row } } else { row };
    let mut lights = Vec::new();
    for i in -(row.before as i32)..(row.count + row.after) as i32 {
        let (x, z) = (row.x, row.z + row.step * i as f32);
        if (0..row.count as i32).contains(&i) {
            b.block(Vec3::new(x - 0.35, top - 0.08, z - 0.35), Vec3::new(x + 0.35, top, z + 0.35), &assets.lamp, false);
        }
        lights.push(Vec3::new(x, top - 0.4, z));
    }
    models::lamps(&mut b, assets, l, top);

    // Age shows: a cobweb in one of the top corners of a room whose files
    // are a year old on average, and a failing lamp after ten. Which corner
    // and which lamp depends on the room's path alone.
    let age = l.avg_age_days.unwrap_or(0.0);
    let seed = l.path.to_string_lossy();
    if age > COBWEB_DAYS && !round {
        // Only corners that have both their walls.
        let ends = [(open_n.is_none(), -d, 1.0), (open_s.is_none(), 0.0, -1.0)];
        let corners: Vec<(Vec3, Vec3, Vec3)> = ends
            .into_iter()
            .filter(|(walled, ..)| *walled)
            .flat_map(|(_, z, inward)| {
                [-1.0, 1.0].map(|side| (Vec3::new(side * hw, top, z), Vec3::X * -side, Vec3::Z * inward))
            })
            .collect();
        if !corners.is_empty() {
            let pick = (layout::hash01(&seed, 11) * corners.len() as f32) as usize;
            let (corner, u, v) = corners[pick.min(corners.len() - 1)];
            build_cobweb(&mut b, assets, corner, u, v, &seed);
        }
    }
    if age > BLINK_DAYS && row.count > 0 {
        let pick = (layout::hash01(&seed, 12) * row.count as f32) as usize;
        b.blink = Some(row.before + pick.min(row.count - 1));
    }

    // Notes about the room itself.
    let mut notes = Vec::new();
    if let Some(err) = &l.error {
        notes.push(format!("cannot read this folder: {err}"));
    } else if l.books.is_empty()
        && l.doors.is_empty()
        && l.units.is_empty()
        && l.pictures.is_empty()
        && l.readme.is_none()
        && l.models.is_empty()
        && l.marks.is_empty()
    {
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
    (room_slot, corridor_slot): (u32, u32),
    free_layers: &mut Vec<u32>,
) -> (Spawned, Vec<(u32, Vec<u32>)>) {
    let floors = l.floors.max(1);
    let timing = perf::span("lay the boxes out");
    let (b, lights) = build_room(assets, l, place, floors);
    timing.note(|| format!("{} boxes", b.meshes.len() + b.corridor.len()));
    drop(timing);
    let timing = perf::span("merge into meshes");

    // Spawn everything under one root entity.
    let Builder {
        meshes,
        corridor,
        arches,
        corridor_arches,
        quads,
        solids,
        ring,
        crown,
        spots,
        labels,
        fire,
        blink,
        flames,
        licks,
        smoke,
        ..
    } = b;
    let own_solids = solids.len();
    let root = commands
        .spawn((
            RoomGeom(l.path.clone()),
            Solids(solids),
            Ground { place, surfaces: l.surfaces_local(floors) },
            place.transform(),
            Visibility::default(),
        ))
        .id();

    // Merge the static boxes into one mesh per material, and all books into
    // one vertex-coloured mesh: a handful of render entities per room
    // instead of thousands.
    // What a room that crumbles is built of (see `dust.rs`).
    let crumbling = dust::crumbles(l).then(|| meshes.clone());
    let mut groups = group_by_material(meshes);
    let mut books = Vec::new();
    let mut random: [Vec<_>; 2] = default();
    let mut circuits = Vec::new();
    for book in l.books.iter().filter(|b| b.floor() < floors) {
        let tf = book.place.transform().with_scale(book.size);
        // A video tape: a black cassette, with a label in the file's
        // colour along the edge that faces out and a paper one on top.
        if let Some(front) = book.tape {
            let label = |at: Vec3, size: Vec3| book.place.transform().with_translation(book.place.apply(at)).with_scale(size);
            let s = book.size;
            books.push((tf, Color::srgb(0.012, 0.012, 0.014).to_linear().to_f32_array()));
            books.push((
                label(Vec3::Z * (front * s.z / 2.0), Vec3::new(s.x * 0.74, s.y * 0.62, 0.003)),
                book_color(book_color_key(&book.entry)).to_linear().to_f32_array(),
            ));
            books.push((
                label(Vec3::new(0.0, s.y / 2.0, front * s.z * 0.12), Vec3::new(s.x * 0.5, 0.002, s.z * 0.5)),
                Color::srgb(0.85, 0.82, 0.72).to_linear().to_f32_array(),
            ));
            continue;
        }
        // A PDF: an untidy stack of paper, its sheets askew, the top one
        // with a heading in the file's colour and lines of print.
        if let Some(front) = book.papers {
            let sheets = layout::paper_sheets(book);
            let part = |sheet: &(Vec3, f32, f32), at: Vec3, size: Vec3| {
                let turned = Quat::from_rotation_y(sheet.2);
                let mut tf = book.place.transform();
                tf.translation = book.place.apply(sheet.0 + turned * at);
                tf.rotation *= turned;
                tf.with_scale(size)
            };
            for (i, sheet) in sheets.iter().enumerate() {
                // Whites that differ, so the wads can be told apart.
                let shade = 0.84 + 0.16 * layout::hash01(&book.entry.name, 60 + i as u64);
                let paper = Color::srgb(shade, shade * 0.985, shade * 0.94).to_linear().to_f32_array();
                books.push((part(sheet, Vec3::ZERO, Vec3::new(layout::SHEET.x, sheet.1, layout::SHEET.y)), paper));
            }
            if let Some(top) = sheets.last() {
                let (w, d) = (layout::SHEET.x, layout::SHEET.y);
                let y = top.1 / 2.0;
                let ink = Color::srgb(0.2, 0.2, 0.22).to_linear().to_f32_array();
                // The head of the page is at the back, so it reads from
                // in front of the bookcase.
                books.push((
                    part(top, Vec3::new(-front * w * 0.1, y, -front * d * 0.36), Vec3::new(w * 0.62, 0.0012, d * 0.07)),
                    book_color(book_color_key(&book.entry)).to_linear().to_f32_array(),
                ));
                for line in 0..7 {
                    // The last line of a paragraph is short.
                    let len = if line % 4 == 3 { 0.45 } else { 0.82 };
                    let z = -front * d * (0.22 - 0.095 * line as f32);
                    books.push((part(top, Vec3::new(-w * (0.82 - len) / 2.0 * front, y, z), Vec3::new(w * len, 0.0012, d * 0.022)), ink));
                }
            }
            continue;
        }
        // A file of secrets: a book bound in dark leather, clasped shut by
        // brass straps, with a padlock hanging on the spine from the
        // middle one.
        if let Some(front) = book.sealed {
            let part = |at: Vec3, size: Vec3| book.place.transform().with_translation(book.place.apply(at)).with_scale(size);
            let s = book.size;
            let brass = Color::srgb(0.72, 0.53, 0.16).to_linear().to_f32_array();
            let steel = Color::srgb(0.42, 0.43, 0.45).to_linear().to_f32_array();
            books.push((tf, Color::srgb(0.2, 0.03, 0.035).to_linear().to_f32_array()));
            for y in [-0.32, 0.0, 0.32] {
                books.push((part(Vec3::Y * (y * s.y), Vec3::new(s.x + 0.006, 0.016, s.z + 0.006)), brass));
            }
            // The lock's body, below the strap, and its shackle through it.
            let out = front * (s.z / 2.0 + 0.011);
            let lock = Vec3::new(0.042, 0.036, 0.016);
            books.push((part(Vec3::new(0.0, -0.034, out), lock), brass));
            books.push((part(Vec3::new(0.0, -0.036, out + front * 0.008), Vec3::new(0.008, 0.012, 0.002)), [0.0, 0.0, 0.0, 1.0]));
            for x in [-0.012, 0.012] {
                books.push((part(Vec3::new(x, -0.004, out), Vec3::new(0.006, 0.024, 0.006)), steel));
            }
            books.push((part(Vec3::new(0.0, 0.011, out), Vec3::new(0.03, 0.006, 0.006)), steel));
            continue;
        }
        // The random devices' books are meshes of their own, coloured by
        // their material, which changes hue over time.
        let entry = &book.entry;
        let device = (entry.kind == EntryKind::Other && !entry.broken_link)
            .then(|| fsread::device(&entry.path))
            .flatten();
        let color = match device {
            Some(Device::Random) => {
                random[0].push((tf, [1.0; 4]));
                continue;
            }
            Some(Device::Urandom) => {
                random[1].push((tf, [1.0; 4]));
                continue;
            }
            // The void, a blank page, and a warning red for "no space left".
            Some(Device::Null) => Color::srgb(0.004, 0.004, 0.004),
            Some(Device::Zero) => Color::WHITE,
            Some(Device::Full) => Color::srgb(0.45, 0.02, 0.02),
            // A dead grey for links that lead nowhere.
            None if entry.broken_link => Color::srgb(0.16, 0.16, 0.17),
            None => book_color(book_color_key(entry)),
        };
        // Executables keep their colour, with circuit traces over it.
        if entry.executable {
            circuits.push((tf, color.to_linear().to_f32_array()));
            continue;
        }
        books.push((tf, color.to_linear().to_f32_array()));
    }
    books.extend(l.paint.iter().map(|(tf, color)| (*tf, color.to_linear().to_f32_array())));
    if !books.is_empty() {
        groups.push((assets.book.clone(), books));
    }
    if !circuits.is_empty() {
        groups.push((assets.circuit.clone(), circuits));
    }
    for (mat, boxes) in assets.random.iter().zip(random) {
        if !boxes.is_empty() {
            groups.push((mat.clone(), boxes));
        }
    }

    type Faces = (Vec<(Arch, Mat)>, Vec<(Quad, Mat)>);
    // What the spotlights' shadow maps are drawn from: all the triangles
    // of the room's meshes (room space; not the corridor's), if it has
    // spotlights.
    let mut casters: Option<Vec<[Vec3; 3]>> = (!spots.is_empty()).then(Vec::new);
    let mut spawn_meshes = |mut groups: Groups, (arches, quads): Faces, painted: (&[Prism], &[Face]), slot: u32, casts: bool| {
        // Arches and other faces go into the mesh of their material's
        // boxes, prisms and coloured faces into that of the painted ones.
        let (prisms, faces) = painted;
        let prism_mat = (!prisms.is_empty() || !faces.is_empty()).then_some(&assets.book);
        for mat in arches.iter().map(|(_, mat)| mat).chain(quads.iter().map(|(_, mat)| mat)).chain(prism_mat) {
            if !groups.iter().any(|(m, _)| m == mat) {
                groups.push((mat.clone(), Vec::new()));
            }
        }
        commands
            .spawn((ChildOf(root), Transform::default(), Visibility::default()))
            .with_children(|p| {
                for (mat, boxes) in groups {
                    let mut buf = MeshBuf::default();
                    for (tf, color) in &boxes {
                        buf.push_box(tf, *color);
                    }
                    for (arch, _) in arches.iter().filter(|(_, m)| *m == mat) {
                        buf.push_arch(arch, [1.0; 4]);
                    }
                    for (quad, _) in quads.iter().filter(|(_, m)| *m == mat) {
                        let uvs = quad.corners.map(|c| Vec2::new(c.x + c.z, c.y));
                        buf.quad(quad.corners, quad.normals, uvs, [1.0; 4]);
                    }
                    if mat == assets.book {
                        for prism in prisms {
                            buf.push_prism(prism);
                        }
                        for face in faces {
                            let uvs = face.corners.map(|c| Vec2::new(c.x + c.z, c.y));
                            buf.quad(face.corners, [face.normal; 4], uvs, face.color.to_linear().to_f32_array());
                        }
                    }
                    if let Some(casters) = casters.as_mut().filter(|_| casts) {
                        casters.extend(buf.triangles());
                    }
                    p.spawn((
                        Mesh3d(mesh_assets.add(buf.finish())),
                        MeshMaterial3d(mat),
                        MeshTag::new(slot),
                    ));
                }
            })
            .id()
    };
    let meshes = spawn_meshes(groups, (arches, quads), (&l.prisms, &l.faces), room_slot, true);
    let corridor = spawn_meshes(group_by_material(corridor), (corridor_arches, Vec::new()), (&[], &[]), corridor_slot, false);
    if !l.bays.is_empty() {
        engine::spawn(commands, assets, mesh_assets, l, place, root, meshes, room_slot, own_solids);
        htop::spawn(commands, assets, mesh_assets, l, meshes, room_slot, room_height(floors));
    }
    pictures::spawn(commands, assets, l, floors, meshes, room_slot);
    models::spawn(commands, l, meshes, room_slot);
    machinery::spawn(commands, assets, l, place, root, meshes, room_slot, room_height(floors));
    grand::spawn(commands, assets, l, meshes, room_slot);
    if let Some(boxes) = crumbling {
        dust::spawn(commands, assets, mesh_assets, l, floors, &boxes, meshes, room_slot);
    }
    // The spotlights' shadow maps, for as many of them as there are layers
    // left: the others shine through everything. Each map on a thread of
    // its own.
    drop(timing);
    let timing = perf::span("draw shadow maps");
    timing.note(|| format!("{} spotlights", spots.len()));
    let layers: Vec<Option<u32>> = spots.iter().map(|_| free_layers.pop()).collect();
    let casters = casters.unwrap_or_default();
    let maps: Vec<(u32, Vec<u32>)> = std::thread::scope(|scope| {
        let drawing: Vec<_> = spots
            .iter()
            .zip(&layers)
            .filter_map(|(spot, layer)| {
                let (view, casters) = (spot.view(), &casters);
                layer.map(|layer| (layer, scope.spawn(move || shadow::pack(&shadow::rasterise(&view, shadow::SIZE, casters)))))
            })
            .collect();
        drawing.into_iter().map(|(layer, map)| (layer, map.join().expect("drawing a shadow map failed"))).collect()
    });
    drop(timing);
    let _timing = perf::span("spawn fire, books to point at, labels");
    // The moving parts of the fire, each an entity of its own (see
    // `animate_fires`).
    commands.entity(meshes).with_children(|p| {
        for flame in flames {
            let mat = if flame.core { &assets.fire_core } else { &assets.fire };
            p.spawn((
                Mesh3d(assets.tongue.clone()),
                MeshMaterial3d(mat.clone()),
                MeshTag::new(room_slot),
                Transform::from_translation(flame.base),
                flame,
            ));
        }
        for index in 0..licks.map_or(0, |_| LICKS) {
            // Some of the brighter kind among them.
            let mat = if index % 3 == 0 { &assets.fire_core } else { &assets.fire };
            p.spawn((
                Mesh3d(assets.tongue.clone()),
                MeshMaterial3d(mat.clone()),
                MeshTag::new(room_slot),
                Transform::from_scale(Vec3::ZERO),
                Lick {
                    from: licks.unwrap(),
                    index,
                },
            ));
        }
        for i in 0..smoke.map_or(0, |_| SMOKE_PUFFS) {
            p.spawn((
                Mesh3d(assets.puff.clone()),
                MeshMaterial3d(assets.smoke.clone()),
                MeshTag::new(room_slot),
                Transform::from_scale(Vec3::ZERO),
                SmokePuff {
                    smoke: smoke.unwrap(),
                    index: i,
                },
            ));
        }
    });
    let row = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
    let lamps = match lights[..] {
        [] => [[0.0; 4]; 2],
        [first, ..] => {
            let step = lights.get(1).map_or(Vec3::ZERO, |next| *next - first);
            [
                row(place.apply(first), lights.len() as f32),
                // One more than the blinking lamp's number, or none.
                row(place.rotate(step), blink.map_or(0.0, |i| i as f32 + 1.0)),
            ]
        }
    };
    let ring = ring.map_or([[0.0; 4]; 2], |ring| ring.rows(place));
    let crown = crown.map_or([[0.0; 4]; 2], |ring| ring.rows(place));
    let spots = spot_rows(&spots, &layers, place);
    let fire = fire.map_or([[0.0; 4]; 2], |at| {
        // A phase, so neighbouring fires don't flicker in step.
        let phase = at.z * 1.37 + place.pos.x * 0.71;
        [row(place.apply(at), phase), [1.0, 0.0, 0.0, 0.0]]
    });

    commands.entity(root).with_children(|p| {
        for book in l.books.iter().filter(|b| b.floor() < floors) {
            p.spawn(Interactable {
                kind: InteractKind::Book,
                entry: book.entry.clone(),
                bounds: place.compose(book.place).boxed(-book.size / 2.0, book.size / 2.0),
            });
        }
        for picture in l.pictures.iter().filter(|p| p.floor() < floors) {
            let (lo, hi) = pictures::bounds(picture);
            p.spawn(Interactable {
                kind: InteractKind::Book,
                entry: picture.entry.clone(),
                bounds: place.compose(picture.place).boxed(lo, hi),
            });
        }
        if let Some(readme) = &l.readme {
            let (lo, hi) = open_book_box(readme.pos);
            p.spawn(Interactable {
                kind: InteractKind::Book,
                entry: readme.entry.clone(),
                bounds: place.boxed(lo, hi),
            });
        }
        for model in &l.models {
            let (lo, hi) = models::bounds();
            p.spawn(Interactable {
                kind: InteractKind::Book,
                entry: model.entry.clone(),
                bounds: place.compose(model.place).boxed(lo, hi),
            });
        }
        for mark in &l.marks {
            p.spawn(Interactable {
                kind: InteractKind::Commit,
                entry: mark.entry.clone(),
                bounds: place.boxed(mark.min, mark.max),
            });
        }
        // Invisible targets in each doorway so the HUD can describe the folder.
        for dr in l.doors.iter().filter(|dr| dr.floor < floors && dr.open.is_none()) {
            p.spawn(Interactable {
                kind: InteractKind::Doorway,
                entry: dr.entry.clone(),
                bounds: place.compose(dr.frame()).boxed(
                    Vec3::new(-DOOR_W / 2.0, 0.0, -WALL_T),
                    Vec3::new(DOOR_W / 2.0, DOOR_H, 0.0),
                ),
            });
        }
    });

    for (anchor, text, style) in labels {
        let label = spawn_label(commands, &l.path, anchor, text, style);
        if style == LabelStyle::Git {
            commands.entity(label).insert(CommitsLabel {
                repo: l.path.clone(),
                shown: None,
            });
        }
    }

    let spawned = Spawned {
        root,
        meshes,
        corridor,
        lamps,
        fire,
        ring,
        crown,
        spots,
        layers: layers.into_iter().flatten().collect(),
        room_slot,
        corridor_slot,
    };
    (spawned, maps)
}

/// A floating label of the room at `room`, at `anchor` in world space.
fn spawn_label(commands: &mut Commands, room: &Path, anchor: Vec3, text: String, style: LabelStyle) -> Entity {
    // Git's own orange for what leads to a repository's history, with
    // an outline, so it can't be taken for a folder's sign.
    let git = Color::srgb(0.96, 0.47, 0.26);
    let (size, color, background, outline, range) = match style {
        LabelStyle::Plain => (14.0, Color::WHITE, Color::srgba(0.0, 0.0, 0.0, 0.55), None, LABEL_RANGE),
        LabelStyle::Git => (15.0, git, Color::srgba(0.07, 0.03, 0.02, 0.85), Some(git), LABEL_RANGE),
        LabelStyle::Month => (
            14.0,
            Color::srgb(1.0, 0.85, 0.4),
            Color::srgba(0.0, 0.0, 0.0, 0.65),
            None,
            LABEL_RANGE,
        ),
        // The gold of the stars they name.
        LabelStyle::Ref => (
            12.0,
            Color::srgb(1.0, 0.82, 0.3),
            Color::srgba(0.0, 0.0, 0.0, 0.65),
            None,
            LABEL_RANGE,
        ),
        // Brass, and only for whoever stands by the rack: there are
        // hundreds of them.
        LabelStyle::Plate => (
            11.0,
            Color::srgb(0.95, 0.8, 0.5),
            Color::srgba(0.0, 0.0, 0.0, 0.6),
            None,
            PLATE_RANGE,
        ),
        LabelStyle::Gauge => (
            11.0,
            Color::srgb(0.95, 0.8, 0.5),
            Color::srgba(0.0, 0.0, 0.0, 0.6),
            None,
            GAUGE_RANGE,
        ),
    };
    commands
        .spawn((
            WorldLabel {
                anchor,
                room: room.to_path_buf(),
                color,
                range,
            },
            Text::new(text),
            TextFont::from_font_size(size),
            TextColor(color),
            TextLayout::justify(Justify::Center),
            BackgroundColor(background),
            BorderColor::all(outline.unwrap_or(Color::NONE)),
            // Laid out once at the top-left corner; `update_labels` moves it
            // with a `UiTransform`, which doesn't redo the UI layout.
            Node {
                position_type: PositionType::Absolute,
                left: Val::Px(0.0),
                top: Val::Px(0.0),
                padding: UiRect::axes(Val::Px(5.0), Val::Px(2.0)),
                border: UiRect::all(Val::Px(if outline.is_some() { 1.0 } else { 0.0 })),
                ..default()
            },
            UiTransform::default(),
            Visibility::Hidden,
        ))
        .id()
}

/// Boxes grouped by material, each with a white vertex colour.
fn group_by_material(
    boxes: Vec<(Transform, Mat)>,
) -> Groups {
    let mut groups: Groups = Vec::new();
    for (tf, mat) in boxes {
        match groups.iter_mut().find(|(m, _)| *m == mat) {
            Some((_, g)) => g.push((tf, [1.0; 4])),
            None => groups.push((mat, vec![(tf, [1.0; 4])])),
        }
    }
    groups
}

/// One mesh made of boxes, each given as a transform of the unit cube and a
/// vertex colour (see [`MeshBuf::push_box`]).
fn boxes_mesh(boxes: &[(Transform, [f32; 4])]) -> Mesh {
    let mut buf = MeshBuf::default();
    for (tf, color) in boxes {
        buf.push_box(tf, *color);
    }
    buf.finish()
}

/// A flat face that isn't a side of a box: its corners in order round it,
/// and which way it faces at each.
#[derive(Clone, Copy, Debug)]
struct Quad {
    corners: [Vec3; 4],
    normals: [Vec3; 4],
}

/// A spotlight on a pile of commits, in room space. Like all other lights
/// the shader works it out for itself (see the module docs), but what its
/// light doesn't reach is in shadow, by a shadow map (see `shadow.rs`).
#[derive(Clone, Copy, Debug)]
struct Spot {
    at: Vec3,
    target: Vec3,
    /// Angles from its axis at which its light ends, and is still full.
    outer: f32,
    inner: f32,
    /// Luminous intensity, as `LAMP_COLOR` in the shader is.
    light: f32,
    /// Its shadow map: the tangent of half its field of view, and the
    /// distance it reaches to, which is also the light's range.
    tan: f32,
    far: f32,
}

impl Spot {
    /// How its shadow map looks at the room.
    fn view(&self) -> shadow::View {
        shadow::View::new(self.at, self.target, self.tan, self.far)
    }
}

/// The spotlights of a room at `place` as in the shader's buffer: for each
/// of up to [`MAX_SPOTS`], its position in world space, with 0 for none,
/// one more than the layer of its shadow map (`layers`), or -1 if it has
/// none; then what they have in common: where they are aimed and how
/// bright they are; and the cosines of the angles at which their light ends
/// and is full, and their shadow maps' field of view and reach (see
/// [`Spot`]).
fn spot_rows(spots: &[Spot], layers: &[Option<u32>], place: Place) -> [[f32; 4]; SPOT_ROWS] {
    let mut rows = [[0.0; 4]; SPOT_ROWS];
    let Some(first) = spots.first() else { return rows };
    for (row, (spot, layer)) in rows.iter_mut().zip(spots.iter().zip(layers)).take(MAX_SPOTS) {
        let at = place.apply(spot.at);
        *row = [at.x, at.y, at.z, layer.map_or(-1.0, |layer| layer as f32 + 1.0)];
    }
    let target = place.apply(first.target);
    rows[MAX_SPOTS] = [target.x, target.y, target.z, first.light];
    rows[MAX_SPOTS + 1] = [first.outer.cos(), first.inner.cos(), first.tan, first.far];
    rows
}

/// Lamps evenly spaced round a ring, in room space: a round room's.
#[derive(Clone, Copy, Debug)]
struct RingLight {
    /// Middle of the ring, on the floor.
    centre: Vec3,
    count: usize,
    radius: f32,
    /// Height of the lights above the floor.
    height: f32,
    /// Bearing of the first light.
    first: f32,
}

impl RingLight {
    /// Where light `i` is.
    fn at(&self, i: usize) -> Vec3 {
        let bearing = self.first + i as f32 * std::f32::consts::TAU / self.count as f32;
        self.centre + bearing_dir(bearing) * self.radius + Vec3::Y * self.height
    }

    /// The ring as in the shader's buffer, for a room at `place`: its
    /// centre in world space and the number of lights; and its radius and
    /// height, and the angle of the first light from +x towards +z.
    fn rows(&self, place: Place) -> [[f32; 4]; 2] {
        let c = place.apply(self.centre);
        let to_first = place.rotate(bearing_dir(self.first));
        [
            [c.x, c.y, c.z, self.count as f32],
            [self.radius, self.height, to_first.z.atan2(to_first.x), 0.0],
        ]
    }
}

/// The round top of an arched doorway: a half circle of radius [`ARCH_R`]
/// about the line through `centre` along `outward`, between `from` and `to`
/// along it, in [`ARCH_FACETS`] flat pieces.
#[derive(Clone, Copy, Debug)]
struct Arch {
    centre: Vec3,
    outward: Vec3,
    from: f32,
    to: f32,
    kind: ArchKind,
}

/// What is around the half circle of an [`Arch`], which decides the faces
/// it is given: only those that can be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ArchKind {
    /// A door frame's top, [`FRAME_W`] wide, standing out of a wall at
    /// `to`: its underside, its upper side, and its face at `from`.
    Frame,
    /// The wall in the square corners of a doorway cut through it: its
    /// underside, and its faces at both ends.
    Fill,
    /// A corridor's ceiling, seen from below only.
    Vault,
}

/// The vertices of a mesh being put together. UVs are in metres along each
/// face, offset per piece by its position, so a texture repeats at a fixed
/// size and neighbouring pieces don't show the same part of it.
#[derive(Default)]
struct MeshBuf {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 4]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u32>,
}

impl MeshBuf {
    /// Adds a box, given as a transform of the unit cube.
    fn push_box(&mut self, tf: &Transform, color: [f32; 4]) {
        // Each face: outward normal and two in-plane axes with u x v =
        // normal, so the corners below wind counter-clockwise seen from
        // outside.
        const FACES: [(Vec3, Vec3, Vec3); 6] = [
            (Vec3::X, Vec3::Y, Vec3::Z),
            (Vec3::NEG_X, Vec3::Z, Vec3::Y),
            (Vec3::Y, Vec3::Z, Vec3::X),
            (Vec3::NEG_Y, Vec3::X, Vec3::Z),
            (Vec3::Z, Vec3::X, Vec3::Y),
            (Vec3::NEG_Z, Vec3::Y, Vec3::X),
        ];
        const CORNERS: [(f32, f32); 4] = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
        let half = tf.scale / 2.0;
        let offset = uv_offset(tf.translation);
        for (normal, u, v) in FACES {
            let base = self.positions.len() as u32;
            let size = Vec2::new(u.abs().dot(tf.scale), v.abs().dot(tf.scale));
            for (a, b) in CORNERS {
                let corner = (normal + u * a + v * b) * half;
                self.positions.push((tf.translation + tf.rotation * corner).to_array());
                self.normals.push((tf.rotation * normal).to_array());
                self.colors.push(color);
                self.uvs.push((offset + Vec2::new(a + 1.0, 1.0 - b) / 2.0 * size).to_array());
            }
            self.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }

    /// Adds the top and the sides of a prism standing on the floor.
    fn push_prism(&mut self, prism: &Prism) {
        let mut c = prism.corners;
        // Counter-clockwise seen from above, whichever way they were given.
        let (d1, d2) = (c[1] - c[0], c[2] - c[0]);
        if d1.y * d2.x - d1.x * d2.y < 0.0 {
            c.reverse();
        }
        let color = prism.color.to_linear().to_f32_array();
        let at = |p: Vec2, y: f32| Vec3::new(p.x, y, p.y);
        let mut face = |corners: [Vec3; 4], normal: Vec3| {
            let base = self.positions.len() as u32;
            let offset = uv_offset(corners[0]);
            for corner in corners {
                self.positions.push(corner.to_array());
                self.normals.push(normal.to_array());
                self.colors.push(color);
                self.uvs.push(offset.to_array());
            }
            self.indices.extend([base, base + 1, base + 2, base, base + 2, base + 3]);
        };
        face(c.map(|p| at(p, prism.top)), Vec3::Y);
        for i in 0..4 {
            let (p, q) = (c[i], c[(i + 1) % 4]);
            let e = (q - p).normalize_or_zero();
            face(
                [at(p, 0.0), at(q, 0.0), at(q, prism.top), at(p, prism.top)],
                Vec3::new(-e.y, 0.0, e.x),
            );
        }
    }

    /// Adds the faces of an arch that can be seen. The round ones are
    /// shaded as a curve rather than as the flat pieces they are.
    fn push_arch(&mut self, arch: &Arch, color: [f32; 4]) {
        let Arch { centre, outward, from, to, kind } = *arch;
        let side = Vec3::new(outward.z, 0.0, -outward.x);
        let step = std::f32::consts::PI / ARCH_FACETS as f32;
        // Outwards from the centre, at the start of piece `i`.
        let dir = |i: usize| {
            let angle = i as f32 * step;
            side * angle.cos() + Vec3::Y * angle.sin()
        };
        // How far out the arch reaches in that direction: a frame is as
        // wide all round, a fill reaches the square the doorway is cut to.
        let reach = |d: Vec3| match kind {
            ArchKind::Fill => ARCH_R / d.dot(side).abs().max(d.y),
            _ => ARCH_R + FRAME_W,
        };
        let offset = uv_offset(centre + outward * from);
        for i in 0..ARCH_FACETS {
            let (d0, d1) = (dir(i), dir(i + 1));
            // A round face `r0`, `r1` out from the centre at the piece's
            // two ends, running from `from` to `to`.
            let mut round = |r0: f32, r1: f32, facing: f32| {
                let (p0, p1) = (centre + d0 * r0, centre + d1 * r1);
                let (v0, v1) = (i as f32 * step * r0, (i + 1) as f32 * step * r1);
                self.quad(
                    [p0 + outward * from, p0 + outward * to, p1 + outward * to, p1 + outward * from],
                    [d0 * facing, d0 * facing, d1 * facing, d1 * facing],
                    [(0.0, v0), (to - from, v0), (to - from, v1), (0.0, v1)].map(|uv| offset + Vec2::from(uv)),
                    color,
                );
            };
            round(ARCH_R, ARCH_R, -1.0);
            if kind == ArchKind::Frame {
                round(reach(d0), reach(d1), 1.0);
            }
            // The flat faces across the arch, at its ends.
            let ends: &[(f32, f32)] = match kind {
                ArchKind::Frame => &[(from, -1.0)],
                ArchKind::Fill => &[(from, -1.0), (to, 1.0)],
                ArchKind::Vault => &[],
            };
            for &(at, facing) in ends {
                let radial = [d0 * ARCH_R, d0 * reach(d0), d1 * reach(d1), d1 * ARCH_R];
                self.quad(
                    radial.map(|r| centre + r + outward * at),
                    [outward * facing; 4],
                    radial.map(|r| offset + Vec2::new(r.dot(side), r.y)),
                    color,
                );
            }
        }
    }

    /// Adds a flat four-cornered face, its corners given in order around
    /// it, wound to be seen from the side its normals point to.
    fn quad(&mut self, corners: [Vec3; 4], normals: [Vec3; 4], uvs: [Vec2; 4], color: [f32; 4]) {
        let base = self.positions.len() as u32;
        for i in 0..4 {
            self.positions.push(corners[i].to_array());
            self.normals.push(normals[i].to_array());
            self.colors.push(color);
            self.uvs.push(uvs[i].to_array());
        }
        // Along the normal of a face whose corners run counter-clockwise.
        let facing = (corners[2] - corners[0]).cross(corners[3] - corners[1]);
        let order = if facing.dot(normals.iter().sum()) >= 0.0 { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
        self.indices.extend(order.map(|i| base + i));
    }

    /// The corners of its triangles.
    fn triangles(&self) -> impl Iterator<Item = [Vec3; 3]> + '_ {
        self.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| Vec3::from(self.positions[i as usize])))
    }

    fn finish(self) -> Mesh {
        Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::default())
            .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, self.positions)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, self.normals)
            .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, self.colors)
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, self.uvs)
            .with_inserted_indices(Indices::U32(self.indices))
    }
}

/// Where in a texture a piece at `t` starts.
fn uv_offset(t: Vec3) -> Vec2 {
    Vec2::new((t.x * 3.7 + t.z * 5.3).fract(), (t.y * 2.9 + t.z * 1.3).fract())
}

/// A tongue of flame, in room space: an entity of its own, so it can
/// move (see `animate_fires`).
#[derive(Component, Clone, Copy)]
struct Flame {
    /// Where it stands.
    base: Vec3,
    width: f32,
    height: f32,
    /// One of the brighter, shorter flames at the heart of the fire.
    core: bool,
}

/// One of the `LICKS` licks of flame that keep climbing out of a fire and
/// dwindling away above it, each time from somewhere else.
#[derive(Component)]
struct Lick {
    /// The middle of the fire, at the foot of its flames, in room space.
    from: Vec3,
    index: usize,
}

/// Licks of flame climbing out of each fire (not all at any one moment).
const LICKS: usize = 18;

/// Smoke rising from a fire, in room space.
#[derive(Clone, Copy)]
struct Smoke {
    /// Where the puffs appear: the middle of a strip `spread` wide (along
    /// z).
    from: Vec3,
    spread: f32,
    /// How far they rise before they are gone (up the chimney).
    rise: f32,
}

/// One of the `SMOKE_PUFFS` puffs of a fire's smoke.
#[derive(Component)]
struct SmokePuff {
    smoke: Smoke,
    index: usize,
}

/// Puffs of smoke in the air over each fire.
const SMOKE_PUFFS: usize = 9;
/// Seconds a puff takes to rise up the chimney.
const SMOKE_SECS: f32 = 3.6;

/// The mesh of a tongue of flame (see `Assets3d::tongue`): square pieces
/// set cornerwise, narrowing to a tip.
fn tongue_mesh() -> Mesh {
    // Each piece: from and to which height, and its width.
    const PIECES: [(f32, f32, f32); 9] = [
        (0.0, 0.1, 0.7),
        (0.1, 0.22, 0.92),
        (0.22, 0.36, 1.0),
        (0.36, 0.5, 0.88),
        (0.5, 0.62, 0.72),
        (0.62, 0.73, 0.55),
        (0.73, 0.83, 0.39),
        (0.83, 0.92, 0.24),
        (0.92, 1.0, 0.1),
    ];
    let boxes = PIECES.map(|(y0, y1, w)| {
        // The width is across the corners.
        let side = w / std::f32::consts::SQRT_2;
        let tf = Transform::from_xyz(0.0, (y0 + y1) / 2.0, 0.0)
            .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4))
            .with_scale(Vec3::new(side, y1 - y0, side));
        (tf, [1.0; 4])
    });
    boxes_mesh(&boxes)
}

/// Makes licks of flame climb out of the fires, and the smoke rise.
fn animate_fires(
    time: Res<Time>,
    mut flames: Query<(&Flame, &mut Transform), (Without<Lick>, Without<SmokePuff>)>,
    mut licks: Query<(&Lick, &mut Transform), (Without<Flame>, Without<SmokePuff>)>,
    mut puffs: Query<(&SmokePuff, &mut Transform), (Without<Flame>, Without<Lick>)>,
) {
    let t = time.elapsed_secs();
    for (flame, mut tf) in &mut flames {
        // Out of step with its neighbours. The tongues hardly move: they
        // lean and swell a very little, slowly.
        let ph = flame.base.z * 9.1 + flame.base.x * 5.3;
        tf.rotation = Quat::from_rotation_x(0.018 * (t * 0.9 + ph).sin() + 0.008 * (t * 1.9 + ph * 2.3).sin())
            * Quat::from_rotation_z(0.01 * (t * 1.3 + ph * 1.3).sin());
        let swell = 1.0 + 0.035 * (t * 1.5 + ph).sin() + 0.02 * (t * 2.6 + ph * 1.7).sin();
        tf.scale = Vec3::new(flame.width, flame.height * swell, flame.width);
    }
    for (lick, mut tf) in &mut licks {
        let i = lick.index as i32;
        // A number in 0..1 of the lick's own, or of one of its climbs.
        let of = |climb: i32, salt: u32| flagstone::hash(i, climb, salt);
        // Each lick climbs again and again at its own pace, each time
        // somewhere else, to a different height, and after a different
        // pause.
        let turn = t / (1.3 + 1.1 * of(-1, 1)) + of(-1, 2) + lick.from.z * 3.1 + lick.from.x * 1.7;
        let climb = turn.floor() as i32;
        let age = (turn - turn.floor()) / (0.5 + 0.5 * of(climb, 3));
        if age >= 1.0 {
            tf.scale = Vec3::ZERO;
            continue;
        }
        let z = (of(climb, 4) - 0.5) * 0.86;
        let x = (of(climb, 5) - 0.5) * 0.12;
        // The fire is highest in the middle: there the licks start from
        // anywhere inside it, and climb furthest.
        let middle = 1.0 - z.abs() / 0.5;
        let start = of(climb, 6) * 0.5 * middle;
        let rise = (0.5 + 0.5 * of(climb, 7)) * (0.45 + 0.55 * middle);
        let drift = 0.04 * (t * 1.1 + i as f32 * 2.4).sin() * age;
        tf.translation = lick.from + Vec3::new(x, start + rise * age, z + drift);
        // It swells out of nothing, then thins away as it climbs.
        let width = (0.07 + 0.08 * of(climb, 8)) * (age * 5.0).min(1.0) * (1.0 - age).powf(0.7);
        let height = (0.17 + 0.15 * of(climb, 9)) * (0.6 + 0.7 * age) * (1.0 - age * age);
        tf.scale = Vec3::new(width, height, width);
        tf.rotation = Quat::from_rotation_x(0.12 * (t * 1.7 + i as f32).sin() * age);
    }
    for (puff, mut tf) in &mut puffs {
        let Smoke { from, spread, rise } = puff.smoke;
        let i = puff.index as f32;
        let ph = from.z * 3.1 + from.x * 1.7;
        // How far through its rise the puff is; each starts at its own
        // moment and place.
        let age = (t / SMOKE_SECS + i / SMOKE_PUFFS as f32 + ph).rem_euclid(1.0);
        let side = ((i * 0.618 + ph).rem_euclid(1.0) - 0.5) * spread;
        let drift = 0.05 * (t * 1.3 + i * 2.4).sin() * (0.3 + age);
        tf.translation = from + Vec3::new(0.04 * (t * 0.9 + i * 1.9).sin() * age, age * rise, side * (1.0 - 0.4 * age) + drift);
        // It swells as it rises, appearing out of nothing.
        tf.scale = Vec3::splat((0.05 + 0.15 * age) * (age * 8.0).min(1.0));
        tf.rotation = Quat::from_rotation_y(t * 0.7 + i * 1.3) * Quat::from_rotation_x(t * 0.5 + i * 2.1);
    }
}

/// A fireplace against the east wall (`x = hw`), centred on `hz`: a
/// flagstone chimney breast up to `breast_top` with a firebox holding a log
/// fire, a mantel shelf around it, and a raised hearthstone in front.
fn build_fireplace(b: &mut Builder, assets: &Assets3d, hw: f32, hz: f32, breast_top: f32) {
    let (stone, soot, trim) = (&assets.stone, &assets.soot, &assets.trim);
    let hh = HEARTH_W / 2.0;
    let front = hw - HEARTH_D;
    // Firebox opening: half width, height of its top, and the depth of its
    // back wall. Its floor is level with the hearthstone.
    let (oh, open_h, back) = (0.8, 1.4, hw - 0.15);
    let base = HEARTH_STEP;

    // Chimney breast: jambs either side of the opening and the breast above.
    b.block(Vec3::new(front, 0.0, hz - hh), Vec3::new(hw, open_h, hz - oh), stone, false);
    b.block(Vec3::new(front, 0.0, hz + oh), Vec3::new(hw, open_h, hz + hh), stone, false);
    b.block(Vec3::new(front, open_h, hz - hh), Vec3::new(hw, breast_top, hz + hh), stone, false);
    // Inside of the firebox.
    b.block(Vec3::new(back, 0.0, hz - oh), Vec3::new(hw, open_h, hz + oh), soot, false);
    b.block(Vec3::new(front, 0.0, hz - oh), Vec3::new(back, base, hz + oh), soot, false);
    // The whole breast is solid: no walking into the fire.
    b.solids.push(b.place.boxed(Vec3::new(front, 0.0, hz - hh), Vec3::new(hw, breast_top, hz + hh)));

    // Hearthstone, a step to stand on (see `RoomLayout::surfaces_local`).
    let inset = HEARTH_STONE_INSET;
    b.block(
        Vec3::new(front - HEARTH_STONE, 0.0, hz - hh + inset),
        Vec3::new(front, base, hz + hh - inset),
        stone,
        false,
    );
    // The mantel shelf, which runs round the sides of the breast to the
    // wall.
    let (m0, m1, over, side) = (1.6, 1.71, 0.25, 0.2);
    b.block(
        Vec3::new(front - over, m0, hz - hh - side),
        Vec3::new(front, m1, hz + hh + side),
        trim,
        false,
    );
    for (z0, z1) in [(hz - hh - side, hz - hh), (hz + hh, hz + hh + side)] {
        b.block(Vec3::new(front, m0, z0), Vec3::new(hw, m1, z1), trim, false);
    }

    // The fire, in the middle of the firebox's floor.
    let cx = back - 0.27;
    // A pair of fire dogs: a bar from an upright with a knob at the front
    // to a foot at the back, for the logs to lie across.
    let iron = &assets.iron;
    let bar = base + 0.1;
    for dz in [-0.36, 0.36] {
        let z = hz + dz;
        let (x0, x1) = (cx - 0.25, back - 0.03);
        b.block(Vec3::new(x0, bar, z - 0.015), Vec3::new(x1, bar + 0.03, z + 0.015), iron, false);
        b.block(Vec3::new(x1 - 0.04, base, z - 0.02), Vec3::new(x1, bar, z + 0.02), iron, false);
        b.block(Vec3::new(x0 - 0.04, base, z - 0.02), Vec3::new(x0, base + 0.36, z + 0.02), iron, false);
        b.block(
            Vec3::new(x0 - 0.055, base + 0.36, z - 0.035),
            Vec3::new(x0 + 0.015, base + 0.43, z + 0.035),
            iron,
            false,
        );
    }
    // Embers heaped under the logs.
    let ember = &assets.ember;
    b.block(Vec3::new(cx - 0.2, base, hz - 0.33), Vec3::new(cx + 0.19, base + 0.04, hz + 0.31), ember, false);
    b.block(Vec3::new(cx - 0.12, base + 0.04, hz - 0.2), Vec3::new(cx + 0.11, base + 0.075, hz + 0.22), ember, false);

    // Split logs piled across the fire dogs: two below and two on top of
    // them, none quite straight. Each as `(x, y, z)` of its middle (y above
    // the bars), length, thickness, and how it is turned and tipped.
    let on = bar + 0.03;
    for (at, len, thick, yaw, tip) in [
        (Vec3::new(cx - 0.12, 0.075, 0.02), 1.02, 0.15, 0.05, 0.0),
        (Vec3::new(cx + 0.11, 0.07, -0.03), 0.94, 0.14, -0.07, 0.0),
        (Vec3::new(cx + 0.0, 0.185, -0.05), 0.8, 0.13, 0.16, 0.03),
        (Vec3::new(cx - 0.05, 0.29, 0.1), 0.56, 0.1, -0.3, -0.09),
    ] {
        let turn = Quat::from_rotation_y(yaw) * Quat::from_rotation_x(tip);
        let centre = Vec3::new(at.x, on + at.y, hz + at.z);
        // Two square beams, one set cornerwise on the other, make an
        // eight-sided log; a paler one inside them shows at the cut ends.
        for corner in [0.0, std::f32::consts::FRAC_PI_4] {
            let rot = turn * Quat::from_rotation_z(corner + 0.2);
            let side = thick * 0.88;
            // The paler one is only needed once.
            let cut = (corner == 0.0).then_some((&assets.end_grain, side * 0.86, len + 0.01));
            for (mat, side, len) in [(&assets.bark, side, len)].into_iter().chain(cut) {
                b.meshes.push((
                    Transform::from_translation(centre)
                        .with_rotation(rot)
                        .with_scale(Vec3::new(side, side, len)),
                    mat.clone(),
                ));
            }
        }
    }

    // Flames licking up between the logs: tall ones behind, and a brighter,
    // shorter heart in front of them. Each as its z, height and width.
    let tall = [
        (-0.42, 0.3, 0.16),
        (-0.28, 0.52, 0.24),
        (-0.1, 0.76, 0.3),
        (0.09, 0.64, 0.28),
        (0.27, 0.47, 0.23),
        (0.41, 0.27, 0.15),
    ];
    let heart = [(-0.21, 0.36, 0.17), (-0.03, 0.5, 0.2), (0.16, 0.4, 0.18)];
    for (row, x, y, core) in [(&tall[..], cx + 0.03, base + 0.1, false), (&heart[..], cx - 0.05, base + 0.14, true)] {
        b.flames.extend(row.iter().map(|&(dz, height, width)| Flame {
            base: Vec3::new(x, y, hz + dz),
            width,
            height,
            core,
        }));
    }
    b.licks = Some(Vec3::new(cx, base + 0.14, hz));
    // The smoke is gone from sight once it is up behind the breast.
    let from = Vec3::new(cx + 0.03, base + 0.6, hz);
    b.smoke = Some(Smoke {
        from,
        spread: 0.5,
        rise: open_h + 0.2 - from.y,
    });
    b.fire = Some(Vec3::new(front - 0.4, 0.9, hz));
}

/// Half the width (across both pages) and half the length (along the spine)
/// of the open README.
const OPEN_BOOK_HALF: Vec2 = Vec2::new(0.31, 0.21);
/// How far each half of the open book tilts up from the spine, in radians.
const OPEN_BOOK_TILT: f32 = 0.16;

/// How far the plinth's top (and the book on it) slopes down towards the
/// entrance, in radians.
const PLINTH_TILT: f32 = 20.0 * std::f32::consts::PI / 180.0;

/// The box around the open book on the plinth at `pos` (room space): what
/// the player looks at to read it.
fn open_book_box(pos: Vec3) -> (Vec3, Vec3) {
    let half = Vec3::new(OPEN_BOOK_HALF.x, OPEN_BOOK_HALF.y * PLINTH_TILT.sin(), OPEN_BOOK_HALF.y);
    (pos + Vec3::Y * PLINTH_H - half, pos + Vec3::Y * (PLINTH_H + 0.12) + half)
}

/// A stone plinth with the room's README lying open on it, its spine along
/// z so that it reads the right way up coming from the entrance, which the
/// plinth's top slopes down towards: two halves tilted up from the spine,
/// each a cover board with a block of pages on it and lines of writing on
/// the top page.
fn build_lectern(b: &mut Builder, assets: &Assets3d, readme: &Readme) {
    let p = readme.pos;
    let (stone, paper, leather, ink) = (&assets.stone, &assets.paper, &assets.leather, &assets.soot);

    // Plinth: a base and a shaft, upright, and a sloping top. The top's
    // pieces are given in its own frame: the middle of its upper face is the
    // origin (at the plinth's nominal height), y is square to that face.
    let slab = |b: &mut Builder, hx: f32, hz: f32, y0: f32, y1: f32| {
        b.block(p + Vec3::new(-hx, y0, -hz), p + Vec3::new(hx, y1, hz), stone, false);
    };
    let top = p + Vec3::Y * PLINTH_H;
    let tilt = Quat::from_rotation_x(PLINTH_TILT);
    let tilted = |b: &mut Builder, min: Vec3, max: Vec3| {
        b.meshes.push((
            Transform::from_translation(top + tilt * ((min + max) / 2.0))
                .with_rotation(tilt)
                .with_scale(max - min),
            stone.clone(),
        ));
    };
    slab(b, PLINTH_HALF.x - 0.03, PLINTH_HALF.y - 0.03, 0.0, 0.14);
    // The shaft stops short of the top's low edge; a neck, sunk into it and
    // sloping with the top, fills the wedge between them.
    slab(b, PLINTH_HALF.x - 0.13, PLINTH_HALF.y - 0.11, 0.14, PLINTH_H - 0.17);
    tilted(b, Vec3::new(-(PLINTH_HALF.x - 0.15), -0.24, -0.13), Vec3::new(PLINTH_HALF.x - 0.15, -0.08, 0.13));
    tilted(b, Vec3::new(-PLINTH_HALF.x, -0.08, -PLINTH_HALF.y), Vec3::new(PLINTH_HALF.x, 0.0, PLINTH_HALF.y));
    // A ledge below the book, to keep it from sliding off.
    let ledge = OPEN_BOOK_HALF.y + 0.005;
    tilted(b, Vec3::new(-OPEN_BOOK_HALF.x, 0.0, ledge), Vec3::new(OPEN_BOOK_HALF.x, 0.03, ledge + 0.03));
    let half = Vec3::new(PLINTH_HALF.x, 0.0, PLINTH_HALF.y);
    let rise = PLINTH_HALF.y * PLINTH_TILT.sin();
    b.solids.push(b.place.boxed(p - half, p + half + Vec3::Y * (PLINTH_H + rise)));

    // The book. Pieces of each half are given in the half's own frame: x
    // outwards from the spine, y up from the cover's underside.
    let spine = top + tilt * (Vec3::Y * 0.002);
    let (cover_w, cover_t, cover_l) = (OPEN_BOOK_HALF.x - 0.01, 0.012, 2.0 * OPEN_BOOK_HALF.y - 0.02);
    let (page_w, page_t, page_l) = (cover_w - 0.025, 0.034, cover_l - 0.03);
    // Lines of writing: this far apart, the first this far from the top.
    let (pitch, margin) = (0.028, 0.035);
    let lines = ((page_l - 2.0 * margin) / pitch) as usize + 1;
    for (side, salt) in [(-1.0f32, 3u64), (1.0, 4)] {
        let rot = tilt * Quat::from_rotation_z(side * OPEN_BOOK_TILT);
        let mut piece = |x0: f32, x1: f32, y0: f32, y1: f32, z: f32, len: f32, mat: &Mat| {
            let centre = Vec3::new(side * (x0 + x1) / 2.0, (y0 + y1) / 2.0, z);
            b.meshes.push((
                Transform::from_translation(spine + rot * centre)
                    .with_rotation(rot)
                    .with_scale(Vec3::new(x1 - x0, y1 - y0, len)),
                mat.clone(),
            ));
        };
        piece(0.0, cover_w, 0.0, cover_t, 0.0, cover_l, leather);
        piece(0.004, 0.004 + page_w, cover_t, cover_t + page_t, 0.0, page_l, paper);
        let top = cover_t + page_t;
        for i in 0..lines {
            // Ragged line ends; the last line of each page is a short one.
            let full = page_w - 2.0 * margin;
            let fill = if i + 1 == lines { 0.4 } else { 0.7 + 0.3 * line_len(&readme.entry.name, salt, i) };
            // Writing starts at the left: the outer edge of the left page,
            // the spine side of the right one.
            let x0 = 0.004 + if side < 0.0 { margin + full * (1.0 - fill) } else { margin };
            let z = -page_l / 2.0 + margin + pitch * i as f32;
            piece(x0, x0 + full * fill, top - 0.001, top + 0.0015, z, 0.011, ink);
        }
    }
}

/// A stable pseudo-random number in `0..1` for line `i` of a page.
fn line_len(name: &str, salt: u64, i: usize) -> f32 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (name, salt, i).hash(&mut h);
    (h.finish() % 1000) as f32 / 1000.0
}

/// The staircase along the west wall of a multi-floor room: straight
/// flights stacked one above the other, open to the gallery passing beside
/// them. Each flight has a stringer and a balustrade on its open side; the
/// ground-floor flight is a solid block of joinery.
///
/// The strip between stairs and gallery never holds two balustrades at once:
/// in each storey the flight's stringer divides it, with the flight's own
/// balustrade above (up to the floor above) and the gallery's railing, in
/// front of the drop onto the flight below, underneath.
fn build_stairwell(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, floors: usize, top: f32) {
    let (wood, trim) = (assets.wood.clone(), assets.trim.clone());
    let (n, s) = (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF);
    let (x0, x1) = l.stair_x();
    let mid = x1 + STAIR_RAIL_T / 2.0;
    let top_floor = (floors - 1) as f32 * FLOOR_H;

    // Nothing can be walked through between the stairs and the gallery
    // beside them, at any height, nor into the back of the first flight.
    b.solids.push(b.place.boxed(Vec3::new(x1, 0.0, n), Vec3::new(x1 + STAIR_RAIL_T, top, s)));
    b.solids.push(b.place.boxed(Vec3::new(x0, 0.0, n), Vec3::new(x1, FLOOR_H - 1.0, n + 0.15)));

    // Sloping parts follow the line through the steps' inner corners,
    // which rises by FLOOR_H along the flight; heights below are relative
    // to it or to the flight's lower floor.
    const STRINGER: f32 = 0.45;
    let rail = FLOOR_H / ((FLOOR_H / 0.2).round()) + RAIL_H - 0.04;
    let z_at = |f: f32| s + (n - s) * f;

    let steps = (FLOOR_H / 0.2).round() as usize;
    let run = 2.0 * STAIR_HALF / steps as f32;
    let riser = FLOOR_H / steps as f32;
    for stair in &l.stairs(floors) {
        let base = stair.from_floor as f32 * FLOOR_H;
        // The steps. Walking uses a smooth ramp through them (see
        // `RoomLayout::surfaces_local`).
        for i in 0..steps {
            let y = base + riser * (i + 1) as f32;
            let za = s - run * (i + 1) as f32;
            // The first flight is solid down to the floor; the others are
            // open underneath, and their lowest steps rest on the gallery
            // floor rather than sinking into it.
            let bottom = if stair.from_floor == 0 { base } else { (y - 0.3).max(base) };
            b.block(Vec3::new(x0, bottom, za), Vec3::new(x1, y, za + run), &wood, false);
        }
        let point = |f: f32| Vec2::new(z_at(f), base + FLOOR_H * f);
        // Where along the flight a sloping part (`sloped`'s `lift` and
        // `thick`, with `trim`) has to start so that its foot stays within
        // the thickness of the floor the flight stands on, rather than
        // hanging down below it.
        let foot = |lift: f32, thick: f32| {
            let slope_len = (2.0 * STAIR_HALF).hypot(FLOOR_H);
            // The square-cut end's lower corner lies this far up the flight.
            let inset = thick * FLOOR_H / (slope_len * slope_len);
            ((thick / 2.0 - lift - (SLAB_T - 0.02)) / FLOOR_H - inset).max(0.0)
        };
        if stair.from_floor > 0 {
            // A soffit hiding the steps' undersides.
            b.sloped(&wood, x0, x1, point(foot(-0.2, 0.3)), point(1.0), -0.2, 0.3, true);
        }
        // The stringer laps over the ends of the steps a little, so its
        // face is not in the plane of the gallery floor's edge.
        let stringer_foot = foot(-STRINGER / 2.0, STRINGER);
        b.sloped(
            &trim,
            x1 - 0.01,
            x1 + STAIR_RAIL_T - 0.01,
            point(stringer_foot),
            point(1.0),
            -STRINGER / 2.0,
            STRINGER,
            true,
        );

        // The flight's balustrade: a newel at the foot, a handrail that
        // runs up until it meets the underside of the floor above, and a
        // baluster on every step, cut off by that floor too.
        let ceiling = base + FLOOR_H - SLAB_T;
        b.block(
            Vec3::new(x1, base, s - STAIR_RAIL_T),
            Vec3::new(x1 + STAIR_RAIL_T, base + rail + 0.14, s),
            &trim,
            false,
        );
        let rail_end = 1.0 - (rail + SLAB_T) / FLOOR_H;
        b.sloped(&trim, mid - 0.04, mid + 0.04, point(0.0), point(rail_end), rail, 0.08, false);
        for i in 0..steps {
            let p = point((i as f32 + 0.5) / steps as f32);
            let y1 = (p.y + rail).min(ceiling);
            if y1 - p.y > 0.1 {
                b.block(
                    Vec3::new(mid - 0.02, p.y - 0.03, p.x - 0.02),
                    Vec3::new(mid + 0.02, y1, p.x + 0.02),
                    &trim,
                    false,
                );
            }
        }

        // The gallery's railing on this flight's lower floor, in front of
        // the drop onto the flight below: it fills the space under the
        // stringer, its balusters cut off by it, and gets a top rail from
        // where the stringer has risen above rail height.
        if stair.from_floor == 0 {
            continue;
        }
        let under = |f: f32| FLOOR_H * f - STRINGER;
        let count = (2.0 * STAIR_HALF / 0.9).ceil() as usize;
        for i in 0..=count {
            let f = i as f32 / count as f32;
            let h = (under(f) + 0.03).min(RAIL_H - 0.07);
            if h > 0.1 {
                let z = z_at(f).clamp(n + 0.03, s - 0.03);
                b.block(
                    Vec3::new(mid - 0.03, base, z - 0.03),
                    Vec3::new(mid + 0.03, base + h, z + 0.03),
                    &trim,
                    false,
                );
            }
        }
        // It starts just inside the stringer.
        let from = z_at((RAIL_H - 0.07 + STRINGER) / FLOOR_H);
        b.block(
            Vec3::new(mid - 0.04, base + RAIL_H - 0.07, n),
            Vec3::new(mid + 0.04, base + RAIL_H, from),
            &trim,
            false,
        );
    }

    // On the top floor nothing covers the last flight: railings along it
    // and across its low end.
    b.railing(&trim, top_floor, false, mid, n, s - 0.05, true);
    b.railing(&trim, top_floor, true, s - 0.05, x0, mid - 0.05, false);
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
            web: Handle::default(),
            stone: Handle::default(),
            soot: Handle::default(),
            iron: Handle::default(),
            bark: Handle::default(),
            end_grain: Handle::default(),
            ember: Handle::default(),
            fire: Handle::default(),
            fire_core: Handle::default(),
            smoke: Handle::default(),
            tongue: Handle::default(),
            puff: Handle::default(),
            marble: Handle::default(),
            marble_pale: Handle::default(),
            marble_dark: Handle::default(),
            paper: Handle::default(),
            leather: Handle::default(),
            book: Handle::default(),
            circuit: Handle::default(),
            random: default(),
            screen: Handle::default(),
            screen_image: Handle::default(),
            gilt: Handle::default(),
            blank: Handle::default(),
            canvas: Handle::default(),
            steel: Handle::default(),
            cast: Handle::default(),
            copper: Handle::default(),
            brass: Handle::default(),
            dial: Handle::default(),
            needle: Handle::default(),
            void: Handle::default(),
            drum: Handle::default(),
            plaster: Handle::default(),
            coffer: Handle::default(),
            umber: Handle::default(),
            rosette: Handle::default(),
            water: Handle::default(),
            spray: Handle::default(),
        }
    }

    /// A doorway's screen outline: exact in front of the camera, nothing
    /// behind it, and unbounded towards the side where it passes the camera.
    #[test]
    fn screen_points_clip_at_camera() {
        // Camera at the origin looking down -z, as Bevy's perspective sets up.
        #[allow(deprecated)]
        let proj = Mat4::perspective_infinite_reverse_rh(1.0, 1.0, 0.1);
        let quad = |z0: f32, z1: f32, x0: f32, x1: f32| {
            [
                Vec3::new(x0, -1.0, z0),
                Vec3::new(x1, -1.0, z1),
                Vec3::new(x1, 1.0, z1),
                Vec3::new(x0, 1.0, z0),
            ]
        };
        let pts = convex_hull(screen_points(proj, &quad(-5.0, -5.0, -1.0, 1.0)));
        assert_eq!(pts.len(), 4);
        assert!(polygon_contains(&pts, Vec2::ZERO));
        assert!(pts.iter().all(|p| p.abs().max_element() < 1.0));
        assert!(polygon_area(&pts) > 0.0);
        assert!(screen_points(proj, &quad(5.0, 5.0, -1.0, 1.0)).is_empty());
        // A wall to the right running from behind the camera to in front.
        let pts = screen_points(proj, &quad(2.0, -2.0, 1.0, 1.0));
        assert!(pts.iter().all(|p| p.x > 0.0) && pts.iter().any(|p| p.x > 100.0));
    }

    /// Windows narrow to the overlap, and their shader encoding keeps
    /// exactly the inside.
    #[test]
    fn windows_clip_and_encode() {
        let square = |lo: f32, hi: f32| {
            vec![Vec2::new(lo, lo), Vec2::new(hi, lo), Vec2::new(hi, hi), Vec2::new(lo, hi)]
        };
        let w = clip_polygon(&square(-0.5, 0.5), &square(0.0, 2.0));
        assert!((polygon_area(&w) - 0.25).abs() < 1e-6);
        assert!(polygon_area(&clip_polygon(&square(-0.5, -0.1), &square(0.0, 1.0))) < 1e-9);
        // A triangle: the hull of a square's corners and a point inside it.
        let tri = convex_hull(vec![Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::splat(0.2)]);
        assert_eq!(tri.len(), 3);
        assert!(polygon_area(&tri) > 0.0);

        let mut slot = [[0.0; 4]; MAX_EDGES + 1];
        write_window(&mut slot, &tri);
        assert_eq!(slot[0][0], 3.0);
        let inside = |p: Vec2| slot[1..4].iter().all(|e| e[0] * p.x + e[1] * p.y + e[2] >= 0.0);
        assert!(inside(Vec2::splat(0.1)));
        assert!(!inside(Vec2::splat(0.6)));
        assert!(!inside(Vec2::new(-0.1, 0.5)));
    }

    /// Seen from anywhere in a multi-floor room, the windows of two
    /// doorways stacked above each other don't overlap, so the rooms behind
    /// them (which overlap in space) don't show through each other.
    #[test]
    fn stacked_doorways_have_disjoint_windows() {
        let wall_x = 6.0;
        let doorway = |floor: usize| {
            let p = Vec3::new(wall_x, floor as f32 * FLOOR_H, -20.0);
            let corners = doorway_corners(Place::IDENTITY, p, Vec3::X);
            let far = corners.map(|c| c + Vec3::X * WALL_T);
            (corners, far)
        };
        let eyes = [
            Vec3::new(4.0, EYE_HEIGHT, -20.0),
            Vec3::new(-5.0, EYE_HEIGHT, -5.0),
            Vec3::new(3.5, FLOOR_H + EYE_HEIGHT, -30.0),
            Vec3::new(4.5, 2.0 * FLOOR_H + EYE_HEIGHT, -12.0),
        ];
        for eye in eyes {
            let target = Vec3::new(wall_x, FLOOR_H, -20.0);
            #[allow(deprecated)]
            let view = Mat4::look_at_rh(eye, target, Vec3::Y);
            #[allow(deprecated)]
            let clip_from_world = Mat4::perspective_infinite_reverse_rh(1.3, 1.3, 0.1) * view;
            let window = |floor: usize| {
                let (a, b) = doorway(floor);
                let pts = screen_points(clip_from_world, &a)
                    .into_iter()
                    .chain(screen_points(clip_from_world, &b))
                    .collect();
                convex_hull(pts)
            };
            for (lo, hi) in [(0, 1), (1, 2)] {
                let (a, b) = (window(lo), window(hi));
                assert!(polygon_area(&a) > 0.0 && polygon_area(&b) > 0.0);
                let overlap = polygon_area(&clip_polygon(&a, &b));
                assert!(overlap < 1e-6, "eye {eye}: floors {lo}/{hi} overlap by {overlap}");
            }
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

    /// A room of `n` subfolders (each a room of its own), with a fireplace
    /// added between the first two east doorways (or mid-wall).
    fn room_with_fireplace(n: usize) -> RoomLayout {
        let root = std::env::temp_dir().join(format!("fv3d-zfight-{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..n {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let mut l = layout::compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        let east: Vec<f32> = l
            .doors
            .iter()
            .filter(|d| d.wall == Wall::East && d.floor == 0)
            .map(|d| d.point.z)
            .collect();
        l.hearth_z = Some(match east[..] {
            [a, b, ..] => (a + b) / 2.0,
            _ => -l.depth / 2.0,
        });
        l
    }

    /// A multi-floor room with its stairwell, galleries, railings and a
    /// fireplace must not contain coplanar overlapping faces, except on the
    /// outside of its walls, which is never seen.
    #[test]
    fn multi_floor_room_has_no_z_fighting() {
        let l = room_with_fireplace(20);
        assert!(l.floors > 1);
        assert_no_z_fighting(&l);
    }

    #[test]
    fn room_with_fireplace_has_no_z_fighting() {
        let l = room_with_fireplace(0);
        assert_eq!(l.floors, 1);
        assert_no_z_fighting(&l);
    }

    /// Arches have only the faces that can be seen, each facing the way
    /// its normals say, whichever way the doorway leads.
    #[test]
    fn arch_faces_point_outwards() {
        for outward in [Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z] {
            for (kind, faces) in [(ArchKind::Frame, 3), (ArchKind::Fill, 3), (ArchKind::Vault, 1)] {
                let centre = Vec3::new(1.0, DOOR_H - ARCH_R, -2.0);
                let arch = Arch { centre, outward, from: -0.1, to: 0.2, kind };
                let mut buf = MeshBuf::default();
                buf.push_arch(&arch, [1.0; 4]);
                assert_eq!(buf.indices.len(), ARCH_FACETS * faces * 6, "{kind:?}");
                let side = Vec3::new(outward.z, 0.0, -outward.x);
                let reach = if kind == ArchKind::Fill { ARCH_R } else { ARCH_R + FRAME_W };
                for p in &buf.positions {
                    let p = Vec3::from(*p) - centre;
                    assert!((-0.1001..=0.2001).contains(&p.dot(outward)), "{kind:?} {p}");
                    assert!(p.dot(side).abs() <= reach + 1e-4 && (-1e-4..=reach + 1e-4).contains(&p.y));
                    assert!(p.dot(side).hypot(p.y) >= ARCH_R - 1e-4, "{kind:?} {p}");
                }
                for tri in buf.indices.chunks(3) {
                    let [a, b, c] = [0, 1, 2].map(|i| Vec3::from(buf.positions[tri[i] as usize]));
                    let n = (b - a).cross(c - a);
                    // The fill's faces come to a point where the half
                    // circle touches the square.
                    if n.length() < 1e-6 {
                        assert_eq!(kind, ArchKind::Fill);
                        continue;
                    }
                    for &i in tri {
                        let normal = Vec3::from(buf.normals[i as usize]);
                        assert!((normal.length() - 1.0).abs() < 1e-4);
                        assert!(n.normalize().dot(normal) > 0.9, "{kind:?} {outward}");
                    }
                }
                // The underside faces the middle of the doorway.
                let under = Vec3::from(buf.normals[0]);
                assert!(under.dot(Vec3::from(buf.positions[0]) - centre) < 0.0);
            }
        }
    }

    /// A round room's wall keeps the player in all the way round and on
    /// every floor, except in the doorways, which can be walked through;
    /// the pile in the middle is solid too.
    #[test]
    fn round_rooms_are_closed_all_round() {
        for rooms in [0, 4, 19] {
            let Some(l) = layout::tests::repo_room(300, 3, 100, rooms) else { return };
            let shape = l.round.as_ref().expect("not round");
            let (b, lights) = build_room(&test_assets(), &l, Place::IDENTITY, l.floors);
            assert!(lights.is_empty() && b.ring.is_some());
            // The spotlights hang over the floor around the pile, under the
            // dome, and are aimed at the pile, which their shadow maps
            // take in all of.
            let pile = l.pile.as_ref().unwrap();
            assert_eq!(b.spots.len(), pile.spots.len());
            for s in &b.spots {
                let off = (s.at - pile.centre).xz().length();
                assert!(off > pile.radius + 1.0 && off < shape.radius - 1.0 && s.at.y < l.ceiling(l.floors));
                assert!((s.target - pile.centre).xz().length() < 1e-4 && s.target.y <= pile.height);
                assert!(s.inner < s.outer && s.outer < std::f32::consts::FRAC_PI_2 && s.light > 0.0);
                assert!(s.tan >= s.outer.tan() && s.far > s.at.distance(s.target) + pile.radius);
            }
            assert!(b.spots.len() <= MAX_SPOTS);
            let finite = |tf: &Transform| tf.translation.is_finite() && tf.scale.is_finite() && tf.rotation.is_finite();
            assert!(b.meshes.iter().chain(&b.corridor).all(|(tf, _)| finite(tf)));
            assert!(b.quads.iter().all(|(q, _)| q.corners.iter().chain(&q.normals).all(|v| v.is_finite())));
            // Whether a player standing at `p` (at their feet) is in
            // something solid, as `player::move_step` has it.
            let blocked = |p: Vec3| {
                b.solids.iter().any(|s| {
                    let q = s.frame.to_local(p);
                    let (q, min, max) = (q.xz(), s.min.xz() - 0.3, s.max.xz() + 0.3);
                    s.max.y > p.y - s.frame.pos.y + 0.6
                        && s.min.y < p.y - s.frame.pos.y + 1.9
                        && q.cmpgt(min).all()
                        && q.cmplt(max).all()
                })
            };
            for level in 0..l.floors {
                let y = level as f32 * FLOOR_H;
                let doors: Vec<Place> = l
                    .doors
                    .iter()
                    .filter(|d| d.floor == level)
                    .map(Door::frame)
                    .chain((level == 0).then_some(Place::new(Vec3::ZERO, 2)))
                    .collect();
                for i in 0..1440 {
                    let bearing = i as f32 / 1440.0 * std::f32::consts::TAU;
                    let p = shape.centre + bearing_dir(bearing) * (shape.radius - 0.02) + Vec3::Y * y;
                    let in_door = doors.iter().any(|d| d.to_local(p).x.abs() < DOOR_W / 2.0);
                    assert!(in_door || blocked(p), "{rooms} rooms, floor {level}: a way out at {bearing}");
                }
                for d in &doors {
                    for z in [0.5, 0.0, -0.15, -WALL_T] {
                        let p = d.apply(Vec3::new(0.0, 0.0, z));
                        assert!(!blocked(p), "{rooms} rooms, floor {level}: doorway blocked");
                    }
                }
            }
            let pile = l.pile.as_ref().unwrap();
            assert!(blocked(pile.centre) && !blocked(pile.centre + Vec3::X * (pile.radius + 0.7)));
        }
    }

    /// A grand rotunda is closed all round as well; its fountain is
    /// solid, with room to walk round it; its stairs can be walked up from
    /// the foot, and not into from the side; and its lamps are in it.
    #[test]
    fn grand_rotundas_can_be_walked() {
        for rooms in [0, 5, 12, 20, 30] {
            let l = layout::tests::grand_room(30, rooms);
            let shape = l.round.as_ref().expect("not round");
            let grand = shape.grand.expect("not grand");
            let (b, lights) = build_room(&test_assets(), &l, Place::IDENTITY, l.floors);
            assert!(lights.is_empty());
            let finite = |tf: &Transform| tf.translation.is_finite() && tf.scale.is_finite() && tf.rotation.is_finite();
            assert!(b.meshes.iter().chain(&b.corridor).all(|(tf, _)| finite(tf)));
            assert!(b.quads.iter().all(|(q, _)| q.corners.iter().chain(&q.normals).all(|v| v.is_finite())));
            // Faces know which way they face.
            assert!(b.quads.iter().all(|(q, _)| q.normals.iter().all(|n| (n.length() - 1.0).abs() < 1e-3)));
            for ring in [b.ring, b.crown] {
                let ring = ring.expect("no lamps");
                assert!(ring.count > 0 && ring.count <= 16);
                for i in 0..ring.count {
                    assert!(l.contains(ring.at(i), l.floors), "{rooms} rooms: a lamp outside");
                }
            }
            let blocked = |p: Vec3| {
                b.solids.iter().any(|s| {
                    let q = s.frame.to_local(p);
                    let (q, min, max) = (q.xz(), s.min.xz() - 0.3, s.max.xz() + 0.3);
                    s.max.y > p.y - s.frame.pos.y + 0.6
                        && s.min.y < p.y - s.frame.pos.y + 1.9
                        && q.cmpgt(min).all()
                        && q.cmplt(max).all()
                })
            };
            for level in 0..l.floors {
                let y = level as f32 * FLOOR_H;
                let doors: Vec<Place> = l.doors.iter().filter(|d| d.floor == level).map(Door::frame).collect();
                for i in 0..1440 {
                    let bearing = i as f32 / 1440.0 * std::f32::consts::TAU;
                    let p = shape.centre + bearing_dir(bearing) * (shape.radius - 0.02) + Vec3::Y * y;
                    let in_door = doors.iter().any(|d| d.to_local(p).x.abs() < DOOR_W / 2.0);
                    assert!(in_door || blocked(p), "{rooms} rooms, floor {level}: a way out at {bearing}");
                    // And all round the fountain, past the plinth in
                    // front of it.
                    let p = shape.centre + bearing_dir(bearing) * (FOUNTAIN_R + 2.1);
                    assert!(!blocked(p), "{rooms} rooms: no way round the fountain at {bearing}");
                    assert!(blocked(shape.centre + bearing_dir(bearing) * (FOUNTAIN_R - 0.5)), "{rooms} rooms: into the fountain");
                }
                for d in &doors {
                    for z in [0.5, 0.0, -0.15, -WALL_T] {
                        assert!(!blocked(d.apply(Vec3::new(0.0, 0.0, z))), "{rooms} rooms, floor {level}: doorway blocked");
                    }
                }
            }
            for flight in shape.grand_flights(l.floors) {
                let hw = grand.flight_w / 2.0;
                for i in 0..=60 {
                    // Up the flight and on to the gallery, in the middle
                    // of it and near its sides.
                    let z = GRAND_RUN + 1.0 - (GRAND_RUN + 2.5) * i as f32 / 60.0;
                    let y = FLOOR_H * (1.0 - z / GRAND_RUN).clamp(0.0, 1.0);
                    for x in [0.0, hw - 0.6, 0.6 - hw] {
                        assert!(!blocked(flight.apply(Vec3::new(x, y, z))), "{rooms} rooms: stairs blocked at {z}");
                    }
                    // Not on or off it sideways, on the ground or on it.
                    for y in [0.0, y] {
                        assert!(blocked(flight.apply(Vec3::new(hw, y, z.clamp(0.0, GRAND_RUN)))), "{rooms} rooms: a way in at the side");
                    }
                }
                // Nor into it from behind, under the gallery.
                assert!(blocked(flight.apply(Vec3::new(0.0, 0.0, -0.1))));
            }
        }
    }

    /// The lights of a ring are where the shader, which is given the ring
    /// in world space, takes them to be.
    #[test]
    fn ring_lights_are_placed_as_the_shader_has_them() {
        let ring = RingLight { centre: Vec3::new(1.0, 0.0, -9.0), count: 6, radius: 4.0, height: 5.0, first: 0.4 };
        for place in [Place::IDENTITY, Place::new(Vec3::new(3.0, 4.8, 2.0), 3), Place::turned(Vec3::new(-7.0, 0.0, 1.0), 1.1)] {
            let [c, shape] = ring.rows(place);
            assert_eq!(c[3], 6.0);
            for i in 0..ring.count {
                let angle = shape[2] + i as f32 * std::f32::consts::TAU / 6.0;
                let at = Vec3::new(c[0] + shape[0] * angle.cos(), c[1] + shape[1], c[2] + shape[0] * angle.sin());
                assert!(at.abs_diff_eq(place.apply(ring.at(i)), 1e-4), "light {i}");
            }
        }
    }

    /// The shader is given the spotlights in world space, and looks things
    /// up in shadow maps that were drawn in room space: wherever the room
    /// is, both see a point in the same place.
    #[test]
    fn spotlights_are_placed_as_the_shader_has_them() {
        let spot = |x: f32| Spot {
            at: Vec3::new(x, 9.0, -14.0),
            target: Vec3::new(0.0, 2.0, -9.0),
            outer: 0.5,
            inner: 0.3,
            light: 7.0,
            tan: 0.6,
            far: 30.0,
        };
        let spots = [spot(4.0), spot(-5.0), spot(1.0)];
        let layers = [Some(0), None, Some(7)];
        assert_eq!(spot_rows(&[], &[], Place::IDENTITY), [[0.0; 4]; SPOT_ROWS]);
        for place in [Place::IDENTITY, Place::new(Vec3::new(3.0, 4.8, 2.0), 3), Place::turned(Vec3::new(-7.0, 0.0, 1.0), 1.1)] {
            let rows = spot_rows(&spots, &layers, place);
            assert_eq!([rows[0][3], rows[1][3], rows[2][3], rows[3][3]], [1.0, -1.0, 8.0, 0.0]);
            let [.., aim, shape] = rows;
            assert_eq!((aim[3], shape[2], shape[3]), (7.0, 0.6, 30.0));
            assert!(shape[0] < shape[1] && (shape[0] - 0.5f32.cos()).abs() < 1e-6);
            for (spot, row) in spots.iter().zip(rows) {
                let world = shadow::View::new(Vec3::new(row[0], row[1], row[2]), Vec3::new(aim[0], aim[1], aim[2]), shape[2], shape[3]);
                for p in [Vec3::new(0.3, 0.0, -8.0), Vec3::new(-6.0, 3.0, -2.0), spot.target] {
                    let (here, there) = (spot.view().local(p), world.local(place.apply(p)));
                    assert!(here.abs_diff_eq(there, 1e-3), "{here} {there}");
                }
            }
        }
    }

    /// A repository's room has a shadow map for each spotlight while there
    /// are layers left, and none after that; the maps have the pile in
    /// them.
    #[test]
    fn repo_rooms_get_shadow_maps_while_there_are_layers() {
        let Some(l) = layout::tests::repo_room(3000, 3, 20, 4) else { return };
        let spots = l.pile.as_ref().unwrap().spots.len();
        assert!(spots >= 2);
        let mut world = World::new();
        let mut meshes = Assets::<Mesh>::default();
        let mut free = vec![5];
        let started = std::time::Instant::now();
        let (s, maps) = spawn_room(&mut world.commands(), &test_assets(), &mut meshes, &l, Place::IDENTITY, (1, 2), &mut free);
        println!("spawned with {} of {spots} shadow maps in {:?}", maps.len(), started.elapsed());
        assert!(free.is_empty() && s.layers == [5] && maps.len() == 1);
        let (layer, map) = &maps[0];
        assert_eq!((*layer, map.len()), (5, shadow::LAYER_WORDS));
        // Most of what the spotlight looks at is there, and at more than
        // one distance.
        let seen = map.iter().filter(|w| **w != u32::MAX).count();
        assert!(seen > shadow::LAYER_WORDS / 2, "{seen}");
        let depths: HashSet<u32> = map.iter().map(|w| (w & 0xffff) >> 8).collect();
        assert!(depths.len() > 8);
        let with_map = s.spots[..MAX_SPOTS].iter().filter(|r| r[3] == 6.0).count();
        let without = s.spots[..MAX_SPOTS].iter().filter(|r| r[3] == -1.0).count();
        assert_eq!((with_map, without), (1, spots - 1));
    }

    fn assert_no_z_fighting(l: &RoomLayout) {
        let (b, _) = build_room(&test_assets(), l, Place::IDENTITY, l.floors);
        assert!(b.fire.is_some());
        let boxes: Vec<(Vec3, Vec3)> = b
            .meshes
            .iter()
            .chain(&b.corridor)
            // Sloping beams (of the staircase) are never coplanar with
            // the axis-aligned boxes.
            .filter(|(tf, _)| tf.rotation == Quat::IDENTITY)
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

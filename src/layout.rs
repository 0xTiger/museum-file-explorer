//! Pure layout computation: turns a directory listing into a library room.
//!
//! Coordinate system of a room ("local" space):
//! * the origin is the centre of the entrance doorway, on the floor;
//! * the room interior spans `x ∈ [-width/2, width/2]`, `z ∈ [-depth, 0]`;
//! * the entrance corridor (leading back to the parent room) spans
//!   `z ∈ [0, CORRIDOR_LEN]`.
//!
//! Subdirectories become doorways on the north (-z), east (+x) and west (-x)
//! walls, each leading through a corridor to the child room. The layout rules
//! guarantee that a room, its parent and all its children never overlap, so
//! the world can be generated on the fly as the player walks around.
//!
//! Small leaf directories (no subfolders, few files) become a labelled
//! bookcase in the parent room instead of a room of their own.

use std::collections::HashSet;
use std::f32::consts::FRAC_PI_2;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use bevy::prelude::*;

use crate::fsread::{self, EntryKind, FsEntry};

pub const WALL_T: f32 = 0.3;
pub const ROOM_H: f32 = 4.2;
pub const DOOR_W: f32 = 1.8;
pub const DOOR_H: f32 = 2.5;
pub const CORRIDOR_LEN: f32 = 3.0;
/// Rooms are at most this wide, so children always fit into their slots.
pub const MAX_ROOM_W: f32 = 12.0;
const MIN_ROOM_W: f32 = 8.0;
/// Spacing of doorways along the east/west walls.
const SIDE_SLOT: f32 = MAX_ROOM_W + 1.5;
const SIDE_MARGIN: f32 = 1.0;

/// Free space just inside the entrance.
const ENTRY_ZONE: f32 = 2.5;
const ROW_PITCH: f32 = 2.7;
const SIDE_AISLE: f32 = 1.7;

pub const UNIT_W: f32 = 1.2;
pub const BOARD_T: f32 = 0.03;
const BOOK_SPAN: f32 = UNIT_W / 2.0 - 0.05;
/// Free space kept on each side of a doorway when lining walls with bookcases.
const DOOR_CLEARANCE: f32 = 0.35;

/// A folder becomes a bookcase (instead of a room) if it has at most this
/// many files, counting files in its subfolders, provided those subfolders
/// contain no further folders.
const SHELF_DIR_MAX_FILES: usize = 300;
const MAX_BOOKS: usize = 900;
const MAX_CHILD_ROOMS: usize = 150;

/// A rigid placement restricted to quarter-turn rotations about +Y, so world
/// space boxes stay axis-aligned and composition is exact.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub pos: Vec3,
    pub quarter: i32,
}

impl Place {
    pub const IDENTITY: Place = Place {
        pos: Vec3::ZERO,
        quarter: 0,
    };

    /// Same convention as `Quat::from_rotation_y(quarter * 90°)`.
    pub fn rotate(quarter: i32, v: Vec3) -> Vec3 {
        match quarter.rem_euclid(4) {
            0 => v,
            1 => Vec3::new(v.z, v.y, -v.x),
            2 => Vec3::new(-v.x, v.y, -v.z),
            _ => Vec3::new(-v.z, v.y, v.x),
        }
    }

    pub fn apply(&self, v: Vec3) -> Vec3 {
        self.pos + Self::rotate(self.quarter, v)
    }

    pub fn compose(&self, child: Place) -> Place {
        Place {
            pos: self.apply(child.pos),
            quarter: (self.quarter + child.quarter).rem_euclid(4),
        }
    }

    pub fn inverse(&self) -> Place {
        Place {
            pos: -Self::rotate(-self.quarter, self.pos),
            quarter: (-self.quarter).rem_euclid(4),
        }
    }

    pub fn yaw(&self) -> f32 {
        self.quarter as f32 * FRAC_PI_2
    }

    pub fn transform(&self) -> Transform {
        Transform::from_translation(self.pos).with_rotation(Quat::from_rotation_y(self.yaw()))
    }

    /// Maps a local axis-aligned box (min, max) into world space.
    pub fn aabb(&self, min: Vec3, max: Vec3) -> Aabb {
        let a = self.apply(min);
        let b = self.apply(max);
        Aabb {
            min: a.min(b),
            max: a.max(b),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.0
    }
    pub fn half(&self) -> Vec3 {
        (self.max - self.min) / 2.0
    }
    pub fn contains_xz(&self, p: Vec3) -> bool {
        p.x >= self.min.x && p.x <= self.max.x && p.z >= self.min.z && p.z <= self.max.z
    }
    pub fn distance_xz(&self, p: Vec3) -> f32 {
        let dx = (self.min.x - p.x).max(p.x - self.max.x).max(0.0);
        let dz = (self.min.z - p.z).max(p.z - self.max.z).max(0.0);
        (dx * dx + dz * dz).sqrt()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wall {
    North,
    East,
    West,
}

pub struct Door {
    pub entry: FsEntry,
    pub wall: Wall,
    /// Centre of the doorway on the inner wall surface (local).
    pub point: Vec3,
    /// Direction from this room through the doorway (local).
    pub outward: Vec3,
    /// Placement of the child room relative to this room.
    pub child_place: Place,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    /// Double-sided bookcase standing in a row in the middle of the room.
    Freestanding,
    /// Tall single-sided bookcase against a wall.
    Wall,
}

impl UnitKind {
    pub fn depth(self) -> f32 {
        match self {
            UnitKind::Freestanding => 0.5,
            UnitKind::Wall => 0.34,
        }
    }

    pub fn height(self) -> f32 {
        match self {
            UnitKind::Freestanding => 2.1,
            UnitKind::Wall => 3.1,
        }
    }

    /// Shelf board heights, in the order they are filled with books.
    pub fn shelves(self) -> &'static [f32] {
        match self {
            UnitKind::Freestanding => &[1.58, 1.08, 0.58, 0.08],
            UnitKind::Wall => &[1.58, 1.08, 2.08, 0.58, 2.58, 0.08],
        }
    }

    fn faces(self) -> usize {
        match self {
            UnitKind::Freestanding => 2,
            UnitKind::Wall => 1,
        }
    }
}

pub struct Unit {
    pub kind: UnitKind,
    /// Centre of the footprint on the floor, in room space. The unit's own
    /// +z axis is its front (for wall units, pointing into the room).
    pub place: Place,
    pub label: Option<String>,
}

pub struct Book {
    pub entry: FsEntry,
    /// Local centre and full size.
    pub center: Vec3,
    pub size: Vec3,
}

pub struct RoomLayout {
    pub path: PathBuf,
    pub width: f32,
    pub depth: f32,
    pub has_entrance: bool,
    pub doors: Vec<Door>,
    pub units: Vec<Unit>,
    pub books: Vec<Book>,
    pub shelf_dirs: usize,
    pub books_not_shown: usize,
    pub rooms_not_shown: usize,
    pub error: Option<String>,
}

impl RoomLayout {
    /// Interior plus the entrance corridor, in local space.
    pub fn walkable_local(&self) -> [(Vec3, Vec3); 2] {
        [
            (
                Vec3::new(-self.width / 2.0, 0.0, -self.depth),
                Vec3::new(self.width / 2.0, ROOM_H, 0.0),
            ),
            (
                Vec3::new(-DOOR_W / 2.0, 0.0, 0.0),
                Vec3::new(DOOR_W / 2.0, DOOR_H, CORRIDOR_LEN),
            ),
        ]
    }

    /// Whole footprint including walls and corridor, in local space.
    pub fn footprint_local(&self) -> (Vec3, Vec3) {
        (
            Vec3::new(-self.width / 2.0 - WALL_T, 0.0, -self.depth - WALL_T),
            Vec3::new(
                self.width / 2.0 + WALL_T,
                ROOM_H,
                if self.has_entrance { CORRIDOR_LEN } else { WALL_T },
            ),
        )
    }

    pub fn door_to(&self, child: &Path) -> Option<&Door> {
        self.doors.iter().find(|d| d.entry.path == child)
    }
}

fn hash01(s: &str, salt: u64) -> f32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut h);
    s.hash(&mut h);
    (h.finish() % 10_000) as f32 / 10_000.0
}

fn book_size(e: &FsEntry) -> Vec3 {
    let thickness = (0.03 + 0.012 * ((e.size as f32) + 1.0).log10()).min(0.14);
    let height = 0.26 + 0.12 * hash01(&e.name, 1);
    let depth = 0.18 + 0.05 * hash01(&e.name, 2);
    Vec3::new(thickness, height, depth)
}

/// Books laid out within one bookcase, in bookcase-local coordinates.
struct UnitFill {
    kind: UnitKind,
    books: Vec<(FsEntry, Vec3, Vec3)>,
    face: usize,
    shelf: usize,
    cursor: f32,
}

impl UnitFill {
    fn new(kind: UnitKind) -> Self {
        UnitFill {
            kind,
            books: Vec::new(),
            face: 0,
            shelf: 0,
            cursor: -BOOK_SPAN,
        }
    }

    /// Tries to place a book; returns false when the bookcase is full.
    fn push(&mut self, entry: &FsEntry) -> bool {
        let size = book_size(entry);
        let shelves = self.kind.shelves();
        loop {
            if self.face >= self.kind.faces() {
                return false;
            }
            if self.cursor + size.x <= BOOK_SPAN {
                break;
            }
            self.cursor = -BOOK_SPAN;
            self.shelf += 1;
            if self.shelf >= shelves.len() {
                self.shelf = 0;
                self.face += 1;
            }
        }
        let y = shelves[self.shelf] + BOARD_T / 2.0 + size.y / 2.0;
        let z = match self.kind {
            // Books stand against the central divider, on either face.
            UnitKind::Freestanding => {
                let sign = if self.face == 0 { 1.0 } else { -1.0 };
                sign * (0.02 + size.z / 2.0)
            }
            // Books stand against the back panel.
            UnitKind::Wall => -self.kind.depth() / 2.0 + 0.03 + size.z / 2.0,
        };
        let center = Vec3::new(self.cursor + size.x / 2.0, y, z);
        self.books.push((entry.clone(), center, size));
        self.cursor += size.x + 0.004;
        true
    }
}

/// Splits `[from, to]` around the given cut intervals and returns the centres
/// of as many bookcases as fit in each free stretch (centred in the stretch).
fn cases_along(from: f32, to: f32, cuts: &[(f32, f32)]) -> Vec<f32> {
    let mut cuts = cuts.to_vec();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut free = Vec::new();
    let mut start = from;
    for (c0, c1) in cuts {
        free.push((start, c0.min(to)));
        start = start.max(c1);
    }
    free.push((start, to));

    let mut out = Vec::new();
    for (a, b) in free {
        let len = b - a;
        if len < UNIT_W {
            continue;
        }
        let n = (len / UNIT_W).floor() as usize;
        let first = a + (len - n as f32 * UNIT_W) / 2.0 + UNIT_W / 2.0;
        out.extend((0..n).map(|i| first + i as f32 * UNIT_W));
    }
    out
}

/// Where the doorways are, before the room depth is known.
struct DoorPlan {
    entrance: bool,
    north: bool,
    east_z: Vec<f32>,
    west_z: Vec<f32>,
}

fn door_cut(center: f32) -> (f32, f32) {
    let h = DOOR_W / 2.0 + DOOR_CLEARANCE;
    (center - h, center + h)
}

/// All bookcase slots for a room: wall units (nearest the entrance first),
/// then `rows` rows of freestanding units.
fn bookcase_slots(width: f32, depth: f32, rows: usize, doors: &DoorPlan) -> Vec<(UnitKind, Place)> {
    let hw = width / 2.0;
    let wd = UnitKind::Wall.depth();
    let mut wall = Vec::new();

    let entrance_cut: Vec<_> = doors.entrance.then(|| door_cut(0.0)).into_iter().collect();
    let north_cut: Vec<_> = doors.north.then(|| door_cut(0.0)).into_iter().collect();
    let east_cuts: Vec<_> = doors.east_z.iter().map(|z| door_cut(*z)).collect();
    let west_cuts: Vec<_> = doors.west_z.iter().map(|z| door_cut(*z)).collect();

    // The end walls run the full width; the side walls stop short of the
    // corners so the units never overlap there.
    for x in cases_along(-hw, hw, &entrance_cut) {
        wall.push(Place { pos: Vec3::new(x, 0.0, -wd / 2.0), quarter: 2 });
    }
    for z in cases_along(-depth + wd, -wd, &east_cuts) {
        wall.push(Place { pos: Vec3::new(hw - wd / 2.0, 0.0, z), quarter: 3 });
    }
    for z in cases_along(-depth + wd, -wd, &west_cuts) {
        wall.push(Place { pos: Vec3::new(-hw + wd / 2.0, 0.0, z), quarter: 1 });
    }
    for x in cases_along(-hw, hw, &north_cut) {
        wall.push(Place { pos: Vec3::new(x, 0.0, -depth + wd / 2.0), quarter: 0 });
    }
    let has_child_rooms = doors.north || !doors.east_z.is_empty() || !doors.west_z.is_empty();
    if has_child_rooms {
        // Fill the walls starting near the entrance and working inwards.
        wall.sort_by(|a, b| b.pos.z.total_cmp(&a.pos.z).then(a.pos.x.total_cmp(&b.pos.x)));
    } else {
        // No doorways to walk on to: start with the wall facing the entrance,
        // so the books are in view without turning around, and work back
        // towards the entrance.
        wall.sort_by(|a, b| a.pos.z.total_cmp(&b.pos.z).then(a.pos.x.total_cmp(&b.pos.x)));
    }

    let mut slots: Vec<_> = wall.into_iter().map(|p| (UnitKind::Wall, p)).collect();
    let per_row = units_per_row(width);
    let row_w = per_row as f32 * UNIT_W;
    for row in 0..rows {
        for col in 0..per_row {
            let pos = Vec3::new(
                -row_w / 2.0 + UNIT_W * (col as f32 + 0.5),
                0.0,
                -(ENTRY_ZONE + UnitKind::Freestanding.depth() / 2.0 + row as f32 * ROW_PITCH),
            );
            slots.push((UnitKind::Freestanding, Place { pos, quarter: 0 }));
        }
    }
    slots
}

fn units_per_row(width: f32) -> usize {
    (((width - 2.0 * SIDE_AISLE) / UNIT_W).floor() as usize).max(1)
}

/// Puts each group of books into consecutive bookcases, each group starting
/// on a fresh one. Returns `None` if there are not enough slots. Unused slots
/// are dropped, so no empty bookcases are built.
fn fill_slots(
    groups: &[(Option<String>, Vec<FsEntry>)],
    slots: &[(UnitKind, Place)],
) -> Option<(Vec<Unit>, Vec<Book>)> {
    let mut units = Vec::new();
    let mut books = Vec::new();
    let mut next = 0;

    let mut finish = |fill: UnitFill, place: Place, label: Option<String>, books: &mut Vec<Book>| {
        for (entry, c, size) in fill.books {
            books.push(Book {
                entry,
                center: place.apply(c),
                size: Place::rotate(place.quarter, size).abs(),
            });
        }
        units.push(Unit {
            kind: fill.kind,
            place,
            label,
        });
    };

    for (label, group) in groups {
        let &(kind, place) = slots.get(next)?;
        next += 1;
        let mut current = (UnitFill::new(kind), place);
        for f in group {
            if !current.0.push(f) {
                let &(kind, place) = slots.get(next)?;
                next += 1;
                let full = std::mem::replace(&mut current, (UnitFill::new(kind), place));
                finish(full.0, full.1, label.clone(), &mut books);
                current.0.push(f);
            }
        }
        finish(current.0, current.1, label.clone(), &mut books);
    }
    Some((units, books))
}

enum Child {
    Room(FsEntry),
    Shelf(FsEntry, Vec<FsEntry>),
}

fn classify(e: &FsEntry, show_hidden: bool, always_show: &HashSet<PathBuf>) -> Child {
    let mut e = e.clone();
    // Unreadable directories become (empty) rooms that show the error.
    let Ok(children) = fsread::list_dir(&e.path, show_hidden, always_show) else {
        return Child::Room(e);
    };
    e.child_count = Some(children.len());
    if always_show.contains(&e.path) {
        return Child::Room(e);
    }

    let mut top_files = Vec::new();
    let mut sub_files = Vec::new();
    for c in &children {
        if top_files.len() + sub_files.len() > SHELF_DIR_MAX_FILES {
            return Child::Room(e);
        }
        if c.kind != EntryKind::Dir {
            top_files.push(c.clone());
            continue;
        }
        // One level of subfolders is fine, as long as they hold only files.
        if always_show.contains(&c.path) {
            return Child::Room(e);
        }
        let Ok(sub) = fsread::list_dir(&c.path, show_hidden, always_show) else {
            return Child::Room(e);
        };
        if sub.iter().any(|s| s.kind == EntryKind::Dir) {
            return Child::Room(e);
        }
        sub_files.extend(sub.into_iter().map(|mut s| {
            s.name = format!("{}/{}", c.name, s.name);
            s
        }));
    }
    if top_files.len() + sub_files.len() > SHELF_DIR_MAX_FILES {
        return Child::Room(e);
    }
    top_files.extend(sub_files);
    Child::Shelf(e, top_files)
}

pub fn compute(
    path: &Path,
    show_hidden: bool,
    always_show: &HashSet<PathBuf>,
) -> RoomLayout {
    let has_entrance = path.parent().is_some();

    let (entries, error) = match fsread::list_dir(path, show_hidden, always_show) {
        Ok(e) => (e, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };

    let mut rooms = Vec::new();
    let mut shelves = Vec::new();
    let mut files = Vec::new();
    for e in &entries {
        match e.kind {
            EntryKind::Dir => match classify(e, show_hidden, always_show) {
                Child::Room(r) => rooms.push(r),
                Child::Shelf(d, f) => shelves.push((d, f)),
            },
            _ => files.push(e.clone()),
        }
    }

    // Keep forced rooms (ancestors of the start directory) when truncating.
    let mut rooms_not_shown = 0;
    if rooms.len() > MAX_CHILD_ROOMS {
        let (forced, normal): (Vec<_>, Vec<_>) =
            rooms.into_iter().partition(|r| always_show.contains(&r.path));
        let keep = MAX_CHILD_ROOMS.saturating_sub(forced.len());
        rooms_not_shown = normal.len().saturating_sub(keep);
        rooms = normal.into_iter().take(keep).chain(forced).collect();
        rooms.sort_by_key(|r| r.name.to_lowercase());
    }

    // Book groups: loose files first, then one group per bookcase-folder.
    let mut groups: Vec<(Option<String>, Vec<FsEntry>)> = Vec::new();
    let mut placed = 0usize;
    let mut not_shown = 0usize;
    let all = std::iter::once((None, files)).chain(
        shelves
            .iter()
            .map(|(d, f)| (Some(format!("{}/", d.name)), f.clone())),
    );
    for (label, group) in all {
        // Empty folders get an empty, labelled bookcase. But no bookcase for
        // "no loose files", or for folders cut off by the book limit.
        let empty_folder = label.is_some() && group.is_empty();
        let room_left = MAX_BOOKS.saturating_sub(placed);
        not_shown += group.len().saturating_sub(room_left);
        let group: Vec<_> = group.into_iter().take(room_left).collect();
        if group.is_empty() && !empty_folder {
            continue;
        }
        placed += group.len();
        groups.push((label, group));
    }

    let (north, sides) = match rooms.split_first() {
        Some((n, rest)) => (Some(n.clone()), rest.to_vec()),
        None => (None, Vec::new()),
    };
    let side_z = |slot: usize| -(SIDE_MARGIN + SIDE_SLOT * (slot as f32 + 0.5));
    let plan = DoorPlan {
        entrance: has_entrance,
        north: north.is_some(),
        east_z: (0..sides.len()).step_by(2).map(|i| side_z(i / 2)).collect(),
        west_z: (1..sides.len()).step_by(2).map(|i| side_z(i / 2)).collect(),
    };
    let min_depth = (plan.east_z.len() as f32 * SIDE_SLOT + 2.0 * SIDE_MARGIN).max(8.0);

    // Use the wall bookcases first and add freestanding rows (making the room
    // deeper, and wider if it needs many rows) only when they run out.
    let arrange = |width: f32| {
        (0usize..)
            .find_map(|rows| {
                let depth = if rows == 0 {
                    min_depth
                } else {
                    (ENTRY_ZONE + rows as f32 * ROW_PITCH + 1.5).max(min_depth)
                };
                let slots = bookcase_slots(width, depth, rows, &plan);
                fill_slots(&groups, &slots).map(|(u, b)| (rows, depth, u, b))
            })
            .unwrap()
    };
    let (mut width, mut arranged) = (MIN_ROOM_W, arrange(MIN_ROOM_W));
    if arranged.0 > 2 {
        width = MAX_ROOM_W;
        arranged = arrange(MAX_ROOM_W);
    }
    let (_, depth, units, books) = arranged;

    // Doorways.
    let mut doors = Vec::new();
    if let Some(n) = north {
        let point = Vec3::new(0.0, 0.0, -depth);
        doors.push(Door {
            entry: n,
            wall: Wall::North,
            point,
            outward: Vec3::NEG_Z,
            child_place: Place {
                pos: point + Vec3::NEG_Z * CORRIDOR_LEN,
                quarter: 0,
            },
        });
    }
    for (i, e) in sides.into_iter().enumerate() {
        let z = side_z(i / 2);
        let (wall, outward, quarter) = if i % 2 == 0 {
            (Wall::East, Vec3::X, 3)
        } else {
            (Wall::West, Vec3::NEG_X, 1)
        };
        let point = Vec3::new(outward.x * width / 2.0, 0.0, z);
        doors.push(Door {
            entry: e,
            wall,
            point,
            outward,
            child_place: Place {
                pos: point + outward * CORRIDOR_LEN,
                quarter,
            },
        });
    }

    RoomLayout {
        path: path.to_path_buf(),
        width,
        depth,
        has_entrance,
        doors,
        units,
        books,
        shelf_dirs: shelves.len(),
        books_not_shown: not_shown,
        rooms_not_shown,
        error,
    }
}

/// Hue (degrees) for a file type. Common types get hand-picked colours,
/// everything else a stable hue derived from the extension.
fn ext_hue(ext: &str) -> Option<f32> {
    let h = match ext {
        "" => return None,
        "rs" => 22.0,
        "py" => 210.0,
        "js" | "mjs" | "cjs" => 52.0,
        "ts" | "tsx" => 200.0,
        "jsx" => 190.0,
        "c" | "h" => 230.0,
        "cpp" | "hpp" | "cc" => 250.0,
        "go" => 185.0,
        "java" | "kt" => 15.0,
        "rb" => 355.0,
        "sh" | "bash" | "zsh" | "fish" => 100.0,
        "html" | "htm" => 12.0,
        "css" | "scss" => 280.0,
        "md" | "rst" => 40.0,
        "txt" => 60.0,
        "pdf" => 0.0,
        "json" => 75.0,
        "toml" => 32.0,
        "yaml" | "yml" => 160.0,
        "lock" => 300.0,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" => 320.0,
        "mp3" | "wav" | "flac" | "ogg" => 270.0,
        "mp4" | "mkv" | "webm" | "mov" => 290.0,
        "zip" | "tar" | "gz" | "xz" | "zst" | "7z" => 28.0,
        other => hash01(other, 7) * 360.0,
    };
    Some(h)
}

/// Book colour key: (hue in 5° steps, saturation bucket 0..=7).
/// Newer files are vivid, older ones faded.
pub fn book_color_key(e: &FsEntry) -> (u16, u8) {
    let ext = Path::new(&e.name)
        .extension()
        .map(|x| x.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let hue = if e.kind == EntryKind::Other {
        0.0
    } else {
        ext_hue(&ext).unwrap_or(30.0)
    };
    let age_days = e
        .modified
        .and_then(|m| std::time::SystemTime::now().duration_since(m).ok())
        .map_or(3650.0, |d| d.as_secs_f32() / 86400.0);
    // 0 = modified just now, 1 = ten years or older (log scale).
    let age_t = ((age_days + 1.0).log10() / 3651f32.log10()).clamp(0.0, 1.0);
    let mut bucket = ((1.0 - age_t) * 7.0).round() as u8;
    if ext.is_empty() || e.kind == EntryKind::Other {
        bucket = bucket.min(2);
    }
    (((hue / 5.0).round() as u16) % 72, bucket)
}

pub fn book_color(key: (u16, u8)) -> Color {
    let hue = key.0 as f32 * 5.0;
    let fresh = key.1 as f32 / 7.0;
    let saturation = 0.06 + 0.84 * fresh;
    // Old books are faded: paler as well as greyer.
    let lightness = 0.62 - 0.17 * fresh;
    Color::hsl(hue, saturation, lightness)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overlaps(a: &Aabb, b: &Aabb) -> bool {
        let eps = 1e-3;
        a.min.x < b.max.x - eps
            && b.min.x < a.max.x - eps
            && a.min.z < b.max.z - eps
            && b.min.z < a.max.z - eps
    }

    /// Room interior plus its walls (without the entrance corridor).
    fn body(l: &RoomLayout, place: Place) -> Aabb {
        let h = l.width / 2.0 + WALL_T;
        place.aabb(Vec3::new(-h, 0.0, -l.depth - WALL_T), Vec3::new(h, ROOM_H, WALL_T))
    }

    /// The entrance corridor including its side walls.
    fn corridor(place: Place) -> Aabb {
        let h = DOOR_W / 2.0 + WALL_T;
        place.aabb(Vec3::new(-h, 0.0, 0.0), Vec3::new(h, DOOR_H, CORRIDOR_LEN))
    }

    #[test]
    fn place_inverse_and_compose() {
        let p = Place { pos: Vec3::new(3.0, 0.0, -7.0), quarter: 3 };
        let q = Place { pos: Vec3::new(-1.0, 0.0, 2.5), quarter: 1 };
        let v = Vec3::new(0.3, 1.0, -2.0);
        assert!(p.compose(p.inverse()).apply(v).abs_diff_eq(v, 1e-5));
        assert!(p.compose(q).apply(v).abs_diff_eq(p.apply(q.apply(v)), 1e-5));
        // Quarter turns must agree with Bevy's rotation convention.
        for k in 0..4 {
            let quat = Quat::from_rotation_y(k as f32 * FRAC_PI_2);
            assert!(Place::rotate(k, v).abs_diff_eq(quat * v, 1e-5));
        }
    }

    /// The streaming world relies on a room, its parent and its children
    /// never overlapping. Check that on real (read-only) directories.
    #[test]
    fn room_parent_and_children_do_not_overlap() {
        let mut dirs: Vec<PathBuf> = vec!["/usr".into(), "/usr/share".into(), "/etc".into()];
        dirs.extend(std::env::current_dir().unwrap().ancestors().map(Path::to_path_buf));
        let always = HashSet::new();
        for dir in dirs.iter().filter(|d| d.is_dir()) {
            let room = compute(dir, false, &always);
            // (name, body, corridor, index of the room the corridor connects to)
            let mut rooms = vec![(dir.clone(), body(&room, Place::IDENTITY), None)];
            for d in &room.doors {
                let child = compute(&d.entry.path, false, &always);
                rooms.push((
                    d.entry.path.clone(),
                    body(&child, d.child_place),
                    Some((corridor(d.child_place), 0)),
                ));
            }
            if let Some(parent) = dir.parent() {
                let pl = compute(parent, false, &always);
                if let Some(d) = pl.door_to(dir) {
                    let place = d.child_place.inverse();
                    let idx = rooms.len();
                    rooms.push((parent.to_path_buf(), body(&pl, place), None));
                    // The current room's corridor joins it to the parent.
                    rooms[0].2 = Some((corridor(Place::IDENTITY), idx));
                }
            }
            for i in 0..rooms.len() {
                for j in 0..rooms.len() {
                    if i == j {
                        continue;
                    }
                    assert!(
                        i > j || !overlaps(&rooms[i].1, &rooms[j].1),
                        "{:?}: room {:?} overlaps room {:?}",
                        dir,
                        rooms[i].0,
                        rooms[j].0
                    );
                    if let Some((c, joined)) = rooms[i].2
                        && j != joined
                    {
                        assert!(
                            !overlaps(&c, &rooms[j].1),
                            "{:?}: corridor of {:?} overlaps room {:?}",
                            dir,
                            rooms[i].0,
                            rooms[j].0
                        );
                    }
                }
            }
        }
    }

    fn unit_box(u: &Unit) -> Aabb {
        let half = Vec3::new(UNIT_W / 2.0, 0.0, u.kind.depth() / 2.0);
        let a = u.place.apply(-half);
        let b = u.place.apply(half + Vec3::Y * u.kind.height());
        Aabb { min: a.min(b), max: a.max(b) }
    }

    /// Bookcases must stay inside the room, never overlap each other, only be
    /// empty when they stand for an empty folder, and leave every doorway
    /// (and the approach to it) clear.
    #[test]
    fn bookcases_fit_and_keep_doorways_clear() {
        let mut dirs: Vec<PathBuf> = vec!["/usr".into(), "/usr/share".into(), "/etc".into()];
        dirs.extend(std::env::current_dir().unwrap().ancestors().map(Path::to_path_buf));
        let always = HashSet::new();
        for dir in dirs.iter().filter(|d| d.is_dir()) {
            let l = compute(dir, false, &always);
            let hw = l.width / 2.0;
            let boxes: Vec<Aabb> = l.units.iter().map(unit_box).collect();

            // A 1 m deep zone in front of each doorway, door-width wide.
            let mut approaches = vec![];
            if l.has_entrance {
                approaches.push(Aabb {
                    min: Vec3::new(-DOOR_W / 2.0, 0.0, -1.0),
                    max: Vec3::new(DOOR_W / 2.0, DOOR_H, 0.0),
                });
            }
            for d in &l.doors {
                let side = Vec3::new(d.outward.z, 0.0, -d.outward.x).abs();
                let a = d.point + side * DOOR_W / 2.0;
                let b = d.point - side * DOOR_W / 2.0 - d.outward * 1.0 + Vec3::Y * DOOR_H;
                approaches.push(Aabb { min: a.min(b), max: a.max(b) });
            }

            for (i, b) in boxes.iter().enumerate() {
                let eps = 1e-3;
                assert!(
                    b.min.x >= -hw - eps && b.max.x <= hw + eps && b.min.z >= -l.depth - eps && b.max.z <= eps,
                    "{dir:?}: bookcase {i} outside room"
                );
                for (j, o) in boxes.iter().enumerate().skip(i + 1) {
                    assert!(!overlaps(b, o), "{dir:?}: bookcases {i} and {j} overlap");
                }
                for a in &approaches {
                    assert!(!overlaps(b, a), "{dir:?}: bookcase {i} blocks a doorway");
                }
            }
            for (i, b) in boxes.iter().enumerate() {
                let has_books = l
                    .books
                    .iter()
                    .any(|book| book.center.cmpge(b.min).all() && book.center.cmple(b.max).all());
                let empty_folder = l.units[i].label.as_ref().is_some_and(|name| {
                    let path = dir.join(name.trim_end_matches('/'));
                    // No files as the viewer sees them: hidden files not
                    // shown, files in (empty) subfolders included.
                    let list = |p: &Path| fsread::list_dir(p, false, &always).unwrap_or_default();
                    list(&path).iter().all(|e| {
                        e.kind == EntryKind::Dir
                            && list(&e.path).iter().all(|s| s.kind == EntryKind::Dir)
                    })
                });
                assert!(
                    has_books || empty_folder,
                    "{dir:?}: bookcase {i} ({:?}) is empty",
                    l.units[i].label
                );
            }
            // Every book sits inside some bookcase.
            for book in &l.books {
                let c = book.center;
                assert!(
                    boxes.iter().any(|b| c.cmpge(b.min).all() && c.cmple(b.max).all()),
                    "{dir:?}: book {:?} is not in a bookcase",
                    book.entry.name
                );
            }
        }
    }
}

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
//! Rooms with more than [`DOORS_PER_FLOOR`] subfolders get several floors:
//! galleries run along the walls around an open centre, each floor holds at
//! most [`DOORS_PER_FLOOR`] doorways (on the east and west walls), and a
//! staircase along the west wall, between the second and third west
//! doorways, connects the floors: one straight flight per floor, stacked
//! above each other, with the gallery passing alongside. Child rooms sit at the
//! height of their doorway's floor.
//!
//! Small leaf directories (no subfolders, few files) become a labelled
//! bookcase in the parent room instead of a room of their own.
//!
//! Bookcases line the walls of the ground floor; what those can't hold goes
//! into two rows of back-to-back bookcases down the length of the room,
//! with gaps to cross between facing doorways, and then along the walls of
//! the galleries (see [`bookcase_slots`]).
//!
//! Video files are not books but video tapes, lying flat on the shelves
//! among the books, in stacks of up to [`TAPE_STACK`] where there are
//! several one after the other (see [`Book::tape`]).
//!
//! PDF files are not books either but untidy stacks of loose paper, lying
//! flat on the shelves likewise (see [`Book::papers`]).
//!
//! Home directories (`/home/<user>`) get a fireplace on the east wall,
//! which never has the stairwell.
//!
//! Image files are not books but framed pictures (see [`Picture`]). The
//! bookcases come first: the pictures hang on the walls where a wall
//! bookcase could have stood and none does, and when the walls are full,
//! on both faces of freestanding panels ("stands") where the freestanding
//! bookcases could have stood; the room is made larger until there is a
//! place for each of them. A picture is as large as its image deserves:
//! a large one takes up the wall (or the stands) of up to [`MAX_SPAN`]
//! bookcases side by side, where those are free; the room is large enough
//! for most to have two. A room with more than [`ROTUNDA_PICTURES`] of
//! them is a rotunda: a round room like a repository's, without what
//! belongs to the repository, with a ring of stands inside it, in
//! straight rows with gaps between them to walk through: their outer
//! faces are a ring of pictures facing the wall, their inner faces one
//! facing the middle (see [`ring_stands`]). A folder with images in it is always a room, never a
//! bookcase.
//!
//! The root of a git repository gets one more doorway, the first, to a hall
//! showing its history, which is laid out by `gitlog.rs`, and a heap of
//! cubes in the middle of the room, one for each commit (see `pile.rs`).
//! What else it gets depends on how many commits it has:
//!
//! * fewer than 50 (small): nothing, but the room is large enough for the
//!   heap;
//! * 50 or more (medium), 200 or more (large), 1000 or more (massive): a
//!   round room under a dome, larger for each of those, with spotlights on
//!   the heap and statues of the authors round it. Its doorways and
//!   bookcases stand round the wall, and the rooms behind the doorways
//!   lead straight out from it, so they (and all beyond them) are turned
//!   by angles other than quarter turns. See [`round_room`].
//!
//! The root of the filesystem (`/`, or a drive's `C:\`) is a grand rotunda:
//! a round room like a large repository's, with a fountain in the middle
//! of it under a steep, coffered dome. It has no parent to keep clear of,
//! so its doorways are spread all the way round the wall. With several
//! floors, the galleries stand on arcades (columns round the open middle,
//! with arches between them), the dome springs from the highest arcade, and
//! two grand staircases come down from the first gallery towards the
//! fountain, one from the east and one from the west. See [`round_room`]
//! and [`Grand`]; it is built by `world/grand.rs`.
//!
//! glTF models (`.gltf`, `.glb`) are not books but the things they are
//! models of, each on a plinth of its own (see [`Model`]). A folder with
//! [`HALL_MODELS`] or more of them is a sculpture hall: a square room with
//! a floor of marble squares, the plinths (of up to [`MAX_MODELS`] models)
//! evenly spaced in a square grid in the middle of it, and bookcases only
//! along its walls; its README's plinth is beside the entrance. The hall
//! is as large as the grid needs, or the
//! doorways, or the books; in a hall larger than the grid needs, the
//! plinths stand further apart, up to [`HALL_MAX_PITCH`]. Elsewhere (with
//! fewer models, or in a room that is special for another reason: a
//! repository's, the root's, the engine room, a hall of machinery) the
//! plinths of up to [`WALL_MODELS`] models stand against the wall where
//! bookcases would, those facing the entrance first (see
//! [`wall_plinths`]); any more stay books. A folder with models in it is
//! always a room, never a bookcase.
//!
//! `/proc` (on Linux) is an engine room: the folders of the processes are
//! not doorways, of which there would be hundreds, but machines in racks
//! standing in rows down the room where the freestanding bookcases would
//! be. Only where they can stand ("bays") is laid out here, with some to
//! spare: which process stands where changes all the time, and is the
//! business of `world/engine.rs`. A bay holds a rack of up to
//! [`BAY_LEVELS`] processes of the same name, one above the other. The
//! room always has at least two floors, for the height: a screen hangs
//! from its ceiling (see `world/htop.rs`).
//!
//! `/dev`, `/boot` and `/sys` (on Linux) are halls of machinery: some of
//! what is in them stands on the floor as machines ("fixtures") instead of
//! on the shelves as books, in the middle of the room where the
//! freestanding bookcases would be. Which, and where, is the business of
//! `plant.rs`.

use std::collections::HashSet;
use std::f32::consts::FRAC_PI_2;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use bevy::prelude::*;

use crate::fsread::{self, EntryKind, FsEntry};
use crate::gitlog;
use crate::perf;
use crate::pile::Heap;
use crate::plant::{self, Fixture};
use crate::procfs;

pub const WALL_T: f32 = 0.3;
pub const ROOM_H: f32 = 4.2;
pub const DOOR_W: f32 = 1.8;
pub const DOOR_H: f32 = 2.5;
pub const CORRIDOR_LEN: f32 = 3.0;

/// Height from one floor of a multi-floor room to the next. More than
/// `ROOM_H` (plus slabs), so single-storey child rooms on neighbouring floors
/// never overlap.
pub const FLOOR_H: f32 = 4.8;
/// Rooms with more subfolders than this get several floors.
pub const DOORS_PER_FLOOR: usize = 8;
/// Width of the walkways along the walls of the upper floors.
pub const GALLERY_W: f32 = 3.0;
/// Width of a flight of stairs, which runs along the west wall; the rest of
/// the gallery's width passes alongside it.
pub const STAIR_W: f32 = 1.4;
/// Width of the strip between the stairs and the gallery beside them, which
/// holds the balustrades.
pub const STAIR_RAIL_T: f32 = 0.1;
/// Half the length of a flight of stairs, leaving the gallery in front of the
/// neighbouring doorways free.
pub const STAIR_HALF: f32 = (SIDE_SLOT - DOOR_W) / 2.0 - 1.2;
/// Centre (z) of the stairwell: halfway between the second and third
/// doorways on the west wall.
pub const STAIR_CENTER_Z: f32 = (side_z(1) + side_z(2)) / 2.0;
pub const RAIL_H: f32 = 1.05;

/// Interior height of a room with `floors` floors.
pub fn room_height(floors: usize) -> f32 {
    floors.saturating_sub(1) as f32 * FLOOR_H + ROOM_H
}
/// Rooms are at most this wide, so children always fit into their slots.
pub const MAX_ROOM_W: f32 = 12.0;
pub const MIN_ROOM_W: f32 = 8.0;
/// Spacing of doorways along the east/west walls.
const SIDE_SLOT: f32 = MAX_ROOM_W + 1.5;
const SIDE_MARGIN: f32 = 1.0;

/// z of the doorways in side-wall slot `slot` (0 = nearest the entrance).
const fn side_z(slot: usize) -> f32 {
    -(SIDE_MARGIN + SIDE_SLOT * (slot as f32 + 0.5))
}

/// Free space just inside the entrance.
const ENTRY_ZONE: f32 = 2.5;
/// Free space between the far wall and the rows of freestanding bookcases.
const ROW_END_ZONE: f32 = 2.0;

pub const UNIT_W: f32 = 1.2;
pub const BOARD_T: f32 = 0.03;
const BOOK_SPAN: f32 = UNIT_W / 2.0 - 0.05;
/// Free space kept on each side of a doorway when lining walls with bookcases.
const DOOR_CLEARANCE: f32 = 0.35;
/// Free space kept around the stairwell (on the ground floor), so its
/// entrance can be reached.
const STAIR_CLEARANCE: f32 = 1.2;

/// Width of the fireplace's chimney breast along the wall.
pub const HEARTH_W: f32 = 3.0;
/// How far the chimney breast stands out from the wall.
pub const HEARTH_D: f32 = 0.7;
/// How far the hearthstone reaches into the room in front of the breast.
pub const HEARTH_STONE: f32 = 0.6;
/// How far the hearthstone stops short of the breast's sides.
pub const HEARTH_STONE_INSET: f32 = 0.3;
/// Height of the hearthstone, a step up from the floor, and of the floor
/// of the firebox behind it.
pub const HEARTH_STEP: f32 = 0.2;
/// Wall kept free of bookcases on either side of the fireplace's centre
/// (the mantel is a little wider than the breast).
const HEARTH_CUT: f32 = HEARTH_W / 2.0 + 0.3;
/// Free space kept in front of the fireplace.
const HEARTH_CLEARANCE: f32 = 1.2;

/// Spacing of an engine room's racks along their rows, and how far a
/// rack reaches from front to back.
pub const BAY_PITCH: f32 = 0.7;
pub const BAY_DEPTH: f32 = 0.6;
/// Gap between the backs of the two lines of racks in a row.
const BAY_BACK_GAP: f32 = 0.1;
/// Rows of racks across an engine room, each two lines back to back:
/// an even number, so an aisle runs down the middle from the entrance.
const BAY_ROWS: usize = 2;
/// Processes that share a bay, as the units of a rack.
pub const BAY_LEVELS: usize = 5;
/// Bays an engine room has beyond those its processes need when it is laid
/// out, for the ones started later: this share of them, and at least this
/// many.
const BAY_SPARE_SHARE: usize = 3;
const BAY_SPARE_MIN: usize = 24;

/// Half the footprint (x, z) of the plinth that a room's `README.md` lies
/// open on, and the height of its top.
pub const PLINTH_HALF: Vec2 = Vec2::new(0.45, 0.32);
pub const PLINTH_H: f32 = 1.0;
/// Free floor kept between the plinth and freestanding bookcases: beside it
/// (along a row), and in front of and behind it.
const PLINTH_CLEARANCE: Vec2 = Vec2::new(0.8, 0.7);

/// Half the side of the square plinth a model stands on, and its height.
pub const MODEL_PLINTH_HALF: f32 = 0.38;
pub const MODEL_PLINTH_H: f32 = 0.95;
/// What a model on its plinth is made to fit in: how wide (and deep) it
/// is at most, and how high.
pub const MODEL_BOX: Vec2 = Vec2::new(1.0, 1.25);
/// Most models a room shows as such: the plinths of a sculpture hall.
pub const MAX_MODELS: usize = 100;
/// A folder with this many models or more is a sculpture hall.
pub const HALL_MODELS: usize = 3;
/// Most models that stand against the wall of a room that isn't a
/// sculpture hall.
pub const WALL_MODELS: usize = 12;
/// A sculpture hall: from its walls to the middle of the nearest plinths,
/// and from the middle of one plinth to the next, at least and at most.
const HALL_MARGIN: f32 = 3.0;
const HALL_PITCH: f32 = 2.4;
pub const HALL_MAX_PITCH: f32 = 4.5;
/// Where a sculpture hall's README's plinth stands: so far to the right
/// of who comes in, and so far inside, in front of the grid and out of
/// the way in.
const HALL_README: Vec2 = Vec2::new(1.6, 1.5);
/// Between the wall and the plinth of a model that stands against it:
/// room for a model wider than its plinth.
const MODEL_WALL_GAP: f32 = 0.14;

/// z of the plinth, which stands on the room's centre line: level with the
/// first side doorways if the room has any, else halfway down the room.
fn plinth_z(depth: f32, doors: &DoorPlan) -> f32 {
    if doors.pile.is_some() {
        // In front of the pile of commits.
        -PILE_PLINTH_Z
    } else if doors.east_z.is_empty() && doors.west_z.is_empty() {
        -depth / 2.0
    } else {
        side_z(0)
    }
}

/// In a small repository's room, which is not round: how far in from the
/// entrance the plinth stands (if there is one), the free floor between it
/// and the pile of commits, and the free floor beyond the pile.
const PILE_PLINTH_Z: f32 = 3.4;
const PILE_GAP: f32 = 1.5;
const PILE_BEYOND: f32 = 2.6;
/// Width of a small repository's room, at least.
const PILE_ROOM_W: f32 = 10.0;
/// Free floor kept between the pile and freestanding bookcases.
const PILE_CLEARANCE: f32 = 0.9;

/// Round rooms (those of all but small repositories). Their radius is at
/// least this, by the size of the repository, and leaves this much floor
/// around the pile of commits; the wall is made of facets about `FACET_W`
/// long, each wide enough for a bookcase, and ones `DOOR_FACET` long for the
/// doorways.
const ROUND_MIN_R: [f32; 3] = [8.0, 11.0, 14.0];
const ROUND_AROUND_PILE: f32 = 5.8;
/// Least height of the top of a round room's dome above the top of the
/// pile.
const PILE_HEADROOM: f32 = 2.5;
const FACET_W: f32 = 1.35;
const DOOR_FACET: f32 = DOOR_W + 0.9;
/// Half the width kept free for the room behind each doorway of a round
/// room, where it starts.
const ROUND_SLOT_HALF: f32 = MAX_ROOM_W / 2.0 + WALL_T + 0.1;
/// From the edge of the pile to the ring of statues round it.
const STATUE_RING: f32 = 1.7;
/// Floor each statue needs along the ring, and the most there are.
const STATUE_PITCH: f32 = 1.7;
const MAX_STATUES: usize = 12;

/// Round rooms that are round for their pictures alone are at least this
/// large.
const GALLERY_MIN_R: f32 = 6.0;

/// A room with more pictures than this is round (see [`round_room`]).
pub const ROTUNDA_PICTURES: usize = 20;
/// Most pictures a room has; the images beyond them stand on the shelves
/// as books, like other files.
const MAX_PICTURES: usize = 100;
/// The highest a picture's canvas gets. It is at most as wide as the
/// bookcases it takes the place of, less [`PICTURE_MARGIN`], which leaves
/// room for its frame and some wall between it and the next.
pub const PICTURE_MAX_H: f32 = 1.8;
pub const PICTURE_MARGIN: f32 = 0.25;
/// How many bookcases' worth of wall, side by side, a picture takes up at
/// most.
pub const MAX_SPAN: usize = 3;
/// How many of them the room is made large enough for each picture to
/// have (if it is large enough to want them).
const ROOMY_SPAN: usize = 2;
/// Height of the middle of a picture above the floor.
pub const PICTURE_Y: f32 = 1.6;
/// Width of a picture's frame, round its canvas.
pub const PICTURE_FRAME: f32 = 0.06;
/// A stand: a freestanding panel with a picture on either face. As wide as
/// a bookcase, so it stands where one could.
pub const STAND_W: f32 = UNIT_W;
pub const STAND_T: f32 = 0.12;
pub const STAND_H: f32 = 2.75;
/// A round room's ring of stands: how far inside the wall it is, how many
/// stands there are in a row at most, and the gap to walk through after
/// them, at least.
const RING_AISLE: f32 = 3.6;
/// In a repository's room, how far outside the ring of statues the ring
/// of stands is at least.
const RING_FROM_STATUES: f32 = 1.3;
/// A round room grows upwards only if its radius is at least this, which
/// leaves its wall room for the stairs between the entrance and the
/// doorways, and to this many floors at most (it may have more for its
/// doorways).
const TALL_MIN_R: f32 = 10.0;
const MAX_GROWN_FLOORS: usize = 4;
const RING_RUN: usize = 3;
const RING_GAP: f32 = 1.5;
/// The grand rotunda at the root of the filesystem (see [`Grand`]). Its
/// wall has this many places for doorways on each floor, all the way round
/// it: the fewer if those hold all its subfolders on two floors. Always a
/// multiple of four, so that the grand staircases, due east and west, come
/// down between two of them.
const GRAND_SLOTS: [usize; 2] = [8, 12];
/// Its radius at least, with one floor.
const GRAND_MIN_R: f32 = 12.0;
/// Radius of its fountain's basin, and the floor kept free round that, to
/// walk round the fountain past the feet of the stairs.
pub const FOUNTAIN_R: f32 = 2.4;
const FOUNTAIN_AROUND: f32 = 2.6;
/// How far a flight of its grand staircases reaches from the edge of the
/// gallery towards the middle of the room, and how wide it is at most.
pub const GRAND_RUN: f32 = 7.2;
const GRAND_FLIGHT_W: f32 = 4.0;
/// How far in from the edge of its galleries the middles of the columns
/// under them are, half the width of a column with its base, and about how
/// far apart the columns stand.
pub const COLUMN_INSET: f32 = 0.3;
pub const COLUMN_HALF: f32 = 0.3;
const COLUMN_PITCH: f32 = 4.2;
/// How high its dome is for its width: a steep one.
const GRAND_DOME: f32 = 1.15;
/// From the middle of the fountain to the README's plinth in front of it.
const FOUNTAIN_PLINTH: f32 = FOUNTAIN_R + 1.3;

/// Images smaller than this many pixels (on their longer side) make
/// smaller pictures: icons aren't blown up to the size of paintings.
const PICTURE_FULL_PX: f32 = 768.0;

/// A folder becomes a bookcase (instead of a room) if it has at most this
/// many files, counting files in its subfolders, provided those subfolders
/// contain no further folders, and none of the files is an image.
const SHELF_DIR_MAX_FILES: usize = 300;
const MAX_BOOKS: usize = 1800;
const MAX_CHILD_ROOMS: usize = 150;

/// A rigid placement: a position and a rotation about +Y, kept as its cosine
/// and sine. Rooms off straight walls are a quarter turn from their parent,
/// for which composition is exact and boxes stay axis-aligned; only the
/// rooms off a round room's wall (and whatever lies beyond them) are turned
/// by other angles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub pos: Vec3,
    cos: f32,
    sin: f32,
}

impl Place {
    pub const IDENTITY: Place = Place {
        pos: Vec3::ZERO,
        cos: 1.0,
        sin: 0.0,
    };

    /// At `pos`, turned by `quarter` quarter turns: the same convention as
    /// `Quat::from_rotation_y(quarter * 90°)`.
    pub const fn new(pos: Vec3, quarter: i32) -> Place {
        let (cos, sin) = match quarter.rem_euclid(4) {
            0 => (1.0, 0.0),
            1 => (0.0, 1.0),
            2 => (-1.0, 0.0),
            _ => (0.0, -1.0),
        };
        Place { pos, cos, sin }
    }

    /// At `pos`, turned by `yaw` radians, as `Quat::from_rotation_y(yaw)`.
    pub fn turned(pos: Vec3, yaw: f32) -> Place {
        let (sin, cos) = yaw.sin_cos();
        Place { pos, cos, sin }
    }

    /// Turns a direction (or a size) from this frame into its parent's.
    pub fn rotate(&self, v: Vec3) -> Vec3 {
        Vec3::new(v.x * self.cos + v.z * self.sin, v.y, v.z * self.cos - v.x * self.sin)
    }

    /// The other way: from the parent's frame into this one.
    pub fn unrotate(&self, v: Vec3) -> Vec3 {
        Vec3::new(v.x * self.cos - v.z * self.sin, v.y, v.z * self.cos + v.x * self.sin)
    }

    pub fn apply(&self, v: Vec3) -> Vec3 {
        self.pos + self.rotate(v)
    }

    /// Where a point of the parent's frame is in this one.
    pub fn to_local(&self, v: Vec3) -> Vec3 {
        self.unrotate(v - self.pos)
    }

    pub fn compose(&self, child: Place) -> Place {
        let mut cos = self.cos * child.cos - self.sin * child.sin;
        let mut sin = self.sin * child.cos + self.cos * child.sin;
        // Quarter turns stay exact; other angles are kept from drifting.
        let len = cos.hypot(sin);
        if (len - 1.0).abs() > 1e-6 {
            cos /= len;
            sin /= len;
        }
        Place {
            pos: self.apply(child.pos),
            cos,
            sin,
        }
    }

    pub fn inverse(&self) -> Place {
        Place {
            pos: -self.unrotate(self.pos),
            cos: self.cos,
            sin: -self.sin,
        }
    }

    pub fn yaw(&self) -> f32 {
        self.sin.atan2(self.cos)
    }

    /// Whether this is a whole number of quarter turns.
    pub fn is_square(&self) -> bool {
        self.cos == 0.0 || self.sin == 0.0
    }

    pub fn rotation(&self) -> Quat {
        Quat::from_rotation_y(self.yaw())
    }

    pub fn transform(&self) -> Transform {
        Transform::from_translation(self.pos).with_rotation(self.rotation())
    }

    /// The box (min, max) of this frame.
    pub fn boxed(&self, min: Vec3, max: Vec3) -> Obb {
        Obb { frame: *self, min, max }
    }

    /// A box of this frame (min, max) as one of the parent's, if this is a
    /// quarter turn; else the box around it.
    pub fn aabb(&self, min: Vec3, max: Vec3) -> Aabb {
        let (c, h) = ((min + max) / 2.0, (max - min) / 2.0);
        let c = self.apply(c);
        let h = Vec3::new(
            h.x * self.cos.abs() + h.z * self.sin.abs(),
            h.y,
            h.z * self.cos.abs() + h.x * self.sin.abs(),
        );
        Aabb { min: c - h, max: c + h }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Aabb {
    pub min: Vec3,
    pub max: Vec3,
}

impl Aabb {
    pub fn distance(&self, p: Vec3) -> f32 {
        (p.clamp(self.min, self.max) - p).length()
    }
    pub fn center(&self) -> Vec3 {
        (self.min + self.max) / 2.0
    }
}

/// A box that needn't be square to the world: (`min`, `max`) in `frame`.
#[derive(Clone, Copy, Debug)]
pub struct Obb {
    pub frame: Place,
    pub min: Vec3,
    pub max: Vec3,
}

impl Obb {
    pub fn center(&self) -> Vec3 {
        self.frame.apply((self.min + self.max) / 2.0)
    }
    pub fn size(&self) -> Vec3 {
        self.max - self.min
    }
    /// Distance on the ground from `p` to the box.
    pub fn distance_xz(&self, p: Vec3) -> f32 {
        let p = self.frame.to_local(p);
        let dx = (self.min.x - p.x).max(p.x - self.max.x).max(0.0);
        let dz = (self.min.z - p.z).max(p.z - self.max.z).max(0.0);
        dx.hypot(dz)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wall {
    North,
    East,
    West,
    /// Somewhere round a round room's wall.
    Round,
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
    /// Floor the doorway is on (0 = ground floor).
    pub floor: usize,
    /// A round arch instead of a square doorway: the way into a git
    /// repository's history rather than into a folder.
    pub arched: bool,
    /// Not a doorway at all but an open join (its x range, local): the
    /// child room starts right where this one ends, with no wall or
    /// corridor between them, so the two look like one room. `point` is on
    /// the line where they meet.
    pub open: Option<(f32, f32)>,
    /// Why the folder can't be read, if it can't: the doorway is then shut
    /// by a locked door, and there is no room behind it.
    pub locked: Option<String>,
}

/// The error from reading the folder at `path`, if it can't be read.
fn lock_error(path: &Path) -> Option<String> {
    if gitlog::is_log_room(path) {
        return None;
    }
    fsread::read_dir(path).err().map(|e| e.to_string())
}

impl Door {
    /// A frame with its origin at the doorway's `point`, +x along the wall
    /// and +z back into the room.
    pub fn frame(&self) -> Place {
        Place { pos: self.point, cos: -self.outward.z, sin: -self.outward.x }
    }
}

/// One flight of stairs in a multi-floor room's stairwell, rising along z
/// from `from_floor` to the floor above.
pub struct Stair {
    pub from_floor: usize,
    /// z of the bottom end (`STAIR_CENTER_Z ± STAIR_HALF`); the top end is
    /// at the other one.
    pub low_z: f32,
    pub x0: f32,
    pub x1: f32,
}

impl Stair {
    /// +1 if the bottom end is the south end (nearer the entrance), else -1.
    pub fn low_end(&self) -> f32 {
        (self.low_z - STAIR_CENTER_Z).signum()
    }
}

/// The direction (on the floor) at `bearing`: an angle from north (-z)
/// that grows towards east (+x), by which things round a round room are
/// placed. The entrance is due south, at a bearing of π.
pub fn bearing_dir(bearing: f32) -> Vec3 {
    let (sin, cos) = bearing.sin_cos();
    Vec3::new(sin, 0.0, -cos)
}

/// A walkable surface: an xz rectangle, flat or sloping (stairs), or part
/// of a ring.
#[derive(Clone, Copy, Debug)]
pub struct Surface {
    pub min: Vec2,
    pub max: Vec2,
    /// A point on the surface (x, height, z).
    pub origin: Vec3,
    /// Rise per metre along x and z.
    pub grad: Vec2,
    /// Set if it is part of a ring instead of the rectangle.
    pub sector: Option<Sector>,
}

/// Part of a ring about `centre` (x, z): between two radii and from one
/// bearing to another (the second the greater, by a whole turn for all of
/// the ring), rising evenly by `rise` on the way (a curved flight of
/// stairs).
#[derive(Clone, Copy, Debug)]
pub struct Sector {
    pub centre: Vec2,
    pub r0: f32,
    pub r1: f32,
    pub from: f32,
    pub to: f32,
    pub rise: f32,
}

impl Surface {
    fn flat(min: Vec2, max: Vec2, y: f32) -> Self {
        Surface {
            min,
            max,
            origin: Vec3::new(min.x, y, min.y),
            grad: Vec2::ZERO,
            sector: None,
        }
    }

    /// Part of a ring at height `y` where it starts.
    fn sector(sector: Sector, y: f32) -> Self {
        let reach = Vec2::splat(sector.r1);
        Surface {
            min: sector.centre - reach,
            max: sector.centre + reach,
            origin: Vec3::new(sector.centre.x, y, sector.centre.y),
            grad: Vec2::ZERO,
            sector: Some(sector),
        }
    }

    /// Height of the surface at `p` (xz), if `p` is over it.
    pub fn height_at(&self, p: Vec2) -> Option<f32> {
        let eps = 1e-4;
        let Some(s) = self.sector else {
            return (p.cmpge(self.min - eps).all() && p.cmple(self.max + eps).all())
                .then(|| self.origin.y + self.grad.dot(p - self.origin.xz()));
        };
        let d = p - s.centre;
        let r = d.length();
        if r < s.r0 - eps || r > s.r1 + eps {
            return None;
        }
        let span = s.to - s.from;
        let mut turn = (d.x.atan2(-d.y) - s.from).rem_euclid(std::f32::consts::TAU);
        if turn > std::f32::consts::TAU - eps {
            turn = 0.0;
        }
        (turn <= span + eps).then(|| self.origin.y + s.rise * (turn / span).min(1.0))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnitKind {
    /// Double-sided bookcase (two back to back) standing in one of the
    /// rows down the length of the room.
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

impl Unit {
    /// The floor it stands on.
    pub fn floor(&self) -> usize {
        floor_at(self.place.pos.y)
    }
}

impl Book {
    /// The floor its bookcase stands on.
    pub fn floor(&self) -> usize {
        floor_at(self.place.pos.y)
    }
}

pub struct Book {
    pub entry: FsEntry,
    /// Its centre in the room, turned as its bookcase is.
    pub place: Place,
    /// Full size, in its own frame.
    pub size: Vec3,
    /// Which way along its own z axis (1 or -1) is out of the bookcase.
    pub front: f32,
    /// Set if it is no book but a video tape, lying flat: which way along
    /// its own z axis (1 or -1) its labelled edge faces, out of the
    /// bookcase.
    pub tape: Option<f32>,
    /// Set if it is a file of secrets (see [`fsread::is_secret`]), a book
    /// clasped shut with a padlock on its spine: which way along its own
    /// z axis (1 or -1) the spine faces, out of the bookcase.
    pub sealed: Option<f32>,
    /// Set if it is no book but a PDF, an untidy stack of loose paper
    /// lying flat (see [`paper_sheets`]): which way along its own z axis
    /// (1 or -1) is out of the bookcase, where the reader stands.
    pub papers: Option<f32>,
}

/// Size of a sheet of the paper PDFs are stacks of, lying flat: along the
/// shelf, and from front to back.
pub const SHEET: Vec2 = Vec2::new(0.28, 0.2);
/// The room a stack takes up on the shelf, which its sheets, askew as
/// they are, stay within: along the shelf, and from front to back.
const PAPERS: Vec2 = Vec2::new(0.31, 0.225);
/// The most a sheet is turned, in radians, and moved along the shelf and
/// from front to back, out of line with the stack.
const SHEET_TURN: f32 = 0.075;
const SHEET_SLIP: Vec2 = Vec2::new(0.006, 0.002);

/// Whether a file is shown as a stack of paper.
fn is_papers(e: &FsEntry) -> bool {
    e.kind == EntryKind::File && fsread::is_pdf(&e.name)
}

/// The room a PDF's stack of paper takes up: the larger the file, the
/// higher.
fn papers_size(e: &FsEntry) -> Vec3 {
    let height = (0.012 + 0.012 * ((e.size as f32) + 1.0).log10()).min(0.12);
    Vec3::new(PAPERS.x, height, PAPERS.y)
}

/// The wads of sheets a stack of paper (a book for which
/// [`Book::papers`] is set) is made of, from the bottom up: for each its
/// centre in the stack's frame, its thickness, and how far it is turned
/// about the vertical, in radians. No two stacks are untidy the same way.
pub fn paper_sheets(book: &Book) -> Vec<(Vec3, f32, f32)> {
    let count = ((book.size.y / 0.009).round() as usize).clamp(3, 12);
    let thick = book.size.y / count as f32;
    (0..count)
        .map(|i| {
            let rand = |salt: u64| hash01(&book.entry.name, 20 + i as u64 * 3 + salt) * 2.0 - 1.0;
            let at = Vec3::new(rand(0) * SHEET_SLIP.x, (i as f32 + 0.5) * thick - book.size.y / 2.0, rand(1) * SHEET_SLIP.y);
            (at, thick, rand(2) * SHEET_TURN)
        })
        .collect()
}

/// Size of a video tape lying flat: along the shelf, its thickness, and
/// from front to back.
pub const TAPE: Vec3 = Vec3::new(0.24, 0.032, 0.132);
/// The most tapes in one stack.
pub const TAPE_STACK: usize = 12;

/// Whether a file is shown as a video tape.
fn is_tape(e: &FsEntry) -> bool {
    e.kind == EntryKind::File && fsread::is_video(&e.name)
}

/// An image file, hung as a framed picture: on the wall, or on a stand.
pub struct Picture {
    pub entry: FsEntry,
    /// The middle of its canvas, on the face of the wall (or the stand):
    /// +x along that, +z out into the room.
    pub place: Place,
    /// Size of the canvas (width, height).
    pub size: Vec2,
}

impl Picture {
    /// The floor it hangs on.
    pub fn floor(&self) -> usize {
        floor_at(self.place.pos.y - PICTURE_Y)
    }
}

/// Size of the canvas of an image of so many pixels on the wall of `span`
/// bookcases side by side: its shape (within reason), as large as fits
/// there and as it would be with all the wall it could want, which is
/// smaller for small images.
fn picture_size(pixels: (u32, u32), span: usize) -> Vec2 {
    let (w, h) = (pixels.0.max(1) as f32, pixels.1.max(1) as f32);
    let aspect = (w / h).clamp(0.25, 4.0);
    let widest = MAX_SPAN as f32 * UNIT_W - PICTURE_MARGIN;
    let fit = if aspect > widest / PICTURE_MAX_H {
        Vec2::new(widest, widest / aspect)
    } else {
        Vec2::new(PICTURE_MAX_H * aspect, PICTURE_MAX_H)
    };
    let wanted = fit * (w.max(h) / PICTURE_FULL_PX).clamp(0.2, 1.0);
    wanted * ((span as f32 * UNIT_W - PICTURE_MARGIN) / wanted.x).min(1.0)
}

/// How many bookcases' worth of wall the picture of such an image takes
/// up, given the choice.
fn wanted_span(pixels: (u32, u32)) -> usize {
    let width = picture_size(pixels, MAX_SPAN).x + PICTURE_MARGIN;
    ((width / UNIT_W - 1e-3).ceil() as usize).clamp(1, MAX_SPAN)
}

/// Somewhere a picture can hang: the wall behind a bookcase's slot, or a
/// face of a stand in one.
#[derive(Clone, Copy)]
struct Spot {
    /// Where the middle of the picture would be.
    place: Place,
    /// The stand it is on there, if it isn't on the wall.
    stand: Option<Place>,
    /// Which of a round room's facets it is on, if it is one that can be
    /// joined to its neighbours (see [`round_room`]).
    facet: Option<usize>,
    /// Which unbroken row of spots it is in, among those of its tier: a
    /// picture can take up several next to each other in a row.
    run: usize,
}

impl Spot {
    /// Whether `next` is the spot beside this one on its right (as seen by
    /// who looks at it), in the same row.
    fn then(&self, next: &Spot) -> bool {
        match (self.facet, next.facet) {
            (Some(a), Some(b)) => b == a + 1,
            (None, None) => {
                let (a, b) = (self.place, next.place);
                self.stand.is_some() == next.stand.is_some()
                    && (a.cos - b.cos).abs() < 1e-4
                    && (a.sin - b.sin).abs() < 1e-4
                    && a.apply(Vec3::X * UNIT_W).distance(b.pos) < 1e-3
            }
            _ => false,
        }
    }
}

/// Puts the spots of a tier in order row by row, each row from left to
/// right, the rows as they first come up, and says which row each is in.
fn link_runs(tier: &mut Vec<Spot>) {
    let n = tier.len();
    let right: Vec<Option<usize>> = (0..n).map(|i| (0..n).find(|&j| j != i && tier[i].then(&tier[j]))).collect();
    let mut first = vec![true; n];
    for &j in right.iter().flatten() {
        first[j] = false;
    }
    let mut ordered = Vec::with_capacity(n);
    for (run, start) in (0..n).filter(|&i| first[i]).enumerate() {
        let mut at = Some(start);
        while let Some(i) = at {
            ordered.push(Spot { run, ..tier[i] });
            at = right[i];
        }
    }
    *tier = ordered;
}

/// Where the pictures can hang, given the slots no bookcase took (and
/// which facet each is on, in a round room: see [`Spot::facet`]), in the
/// order they are to be used, as tiers: the walls behind the slots of the
/// ground floor's wall bookcases, then both faces of stands in the slots
/// of freestanding ones, then the walls of the galleries, floor by floor.
/// With `mixed`, the first two are one tier: walls and stands are used
/// alike.
fn picture_tiers(free: &[(UnitKind, Place)], facets: &[Option<usize>], mixed: bool) -> Vec<Vec<Spot>> {
    // From the middle of a bookcase's footprint to the wall behind it,
    // and from the middle of a stand's to its faces.
    let back = Place::new(Vec3::new(0.0, PICTURE_Y, -UnitKind::Wall.depth() / 2.0), 0);
    let faces = [
        Place::new(Vec3::new(0.0, PICTURE_Y, STAND_T / 2.0), 0),
        Place::new(Vec3::new(0.0, PICTURE_Y, -STAND_T / 2.0), 2),
    ];
    let walls = |floor: usize| -> Vec<Spot> {
        free.iter()
            .enumerate()
            .filter(|(_, (kind, p))| *kind == UnitKind::Wall && floor_at(p.pos.y) == floor)
            .map(|(i, (_, p))| Spot { place: p.compose(back), stand: None, facet: facets.get(i).copied().flatten(), run: 0 })
            .collect()
    };
    // One face of all the stands, then the other.
    let stands: Vec<Spot> = faces
        .iter()
        .flat_map(|face| {
            free.iter()
                .filter(|(kind, _)| *kind == UnitKind::Freestanding)
                .map(|(_, p)| Spot { place: p.compose(*face), stand: Some(*p), facet: None, run: 0 })
        })
        .collect();
    let top = free.iter().map(|(_, p)| floor_at(p.pos.y)).max().unwrap_or(0);
    let mut tiers = vec![walls(0)];
    if mixed {
        tiers[0].extend(stands);
    } else {
        tiers.push(stands);
    }
    tiers.extend((1..=top).map(walls));
    tiers.iter_mut().for_each(link_runs);
    tiers
}

/// Gives each picture (an image file and its size in pixels) the spots it
/// hangs on, of those the bookcases have left (see [`picture_tiers`]):
/// one, or several side by side for a large picture. A tier is only used
/// once those before it are full, which is when the next picture would no
/// longer have the room it should (see [`ROOMY_SPAN`]); the pictures of a
/// tier are spread evenly over it, and then take up what is free beside
/// them, as far as they want it. `None` if there are too few places.
fn hang_pictures(pictures: &[(FsEntry, (u32, u32))], tiers: &[Vec<Spot>]) -> Option<Vec<Vec<Spot>>> {
    let mut hung = Vec::new();
    for tier in tiers {
        let rest = &pictures[hung.len()..];
        let (mut n, mut room) = (0, tier.len());
        while let Some(want) = rest.get(n).map(|(_, pixels)| wanted_span(*pixels).min(ROOMY_SPAN)) {
            if want > room {
                break;
            }
            room -= want;
            n += 1;
        }
        // The first and the last spot of each picture.
        let mut spans: Vec<(usize, usize)> = (0..n).map(|i| (2 * i + 1) * tier.len() / (2 * n)).map(|at| (at, at)).collect();
        let mut taken = vec![false; tier.len()];
        for &(at, _) in &spans {
            taken[at] = true;
        }
        // One more spot for each that wants it, then another.
        for size in 2..=MAX_SPAN {
            for (span, (_, pixels)) in spans.iter_mut().zip(rest) {
                if wanted_span(*pixels) < size || span.1 - span.0 + 2 != size {
                    continue;
                }
                // How many spots are free on either side of it, in its
                // row; it takes one from the side with fewer, which leaves
                // more for the picture on the other side.
                let run = tier[span.0].run;
                let free = |j: usize| j < tier.len() && !taken[j] && tier[j].run == run;
                let left = (1..=span.0).take_while(|d| free(span.0 - d)).count();
                let right = (1..).take_while(|d| free(span.1 + d)).count();
                let pick = match (left, right) {
                    (0, 0) => None,
                    (l, r) if r == 0 || (l > 0 && l <= r) => Some(span.0 - 1),
                    _ => Some(span.1 + 1),
                };
                if let Some(j) = pick {
                    taken[j] = true;
                    *span = (span.0.min(j), span.1.max(j));
                }
            }
        }
        hung.extend(spans.into_iter().map(|(a, b)| tier[a..=b].to_vec()));
    }
    (hung.len() == pictures.len()).then_some(hung)
}

/// The picture of an image on spots that are in a straight line (those
/// it was given by [`hang_pictures`]): in the middle of them.
fn flat_picture((entry, pixels): &(FsEntry, (u32, u32)), spots: &[Spot]) -> Picture {
    let middle = spots.iter().map(|s| s.place.pos).sum::<Vec3>() / spots.len() as f32;
    Picture { entry: entry.clone(), place: Place { pos: middle, ..spots[0].place }, size: picture_size(*pixels, spots.len()) }
}

/// The stands that the pictures on the given spots need.
fn stands_of(hung: &[Vec<Spot>]) -> Vec<Place> {
    let mut stands: Vec<Place> = Vec::new();
    for stand in hung.iter().flatten().filter_map(|s| s.stand) {
        if !stands.contains(&stand) {
            stands.push(stand);
        }
    }
    stands
}

/// Where the stands of a round room's ring can be: in straight rows of up
/// to [`RING_RUN`], each row [`RING_AISLE`] inside the wall at its middle
/// (but no nearer the middle of the room than `inside`) and square to the
/// way there, with gaps of at least [`RING_GAP`] between
/// the rows to walk through, one of the gaps straight ahead of the
/// entrance; none beside the stairs. Their fronts are towards the middle
/// of the room: so their backs are a ring of pictures that faces
/// outwards, their fronts one that faces inwards.
fn ring_stands(round: &Round, inside: f32) -> Vec<Place> {
    use std::f32::consts::{PI, TAU};
    let r = (round.radius - RING_AISLE).max(inside);
    let runs = ((TAU * r / (RING_RUN as f32 * STAND_W + RING_GAP)) as usize).max(2);
    let span = TAU / runs as f32;
    // As many as leave the gap between the ends of two rows.
    let reach = r * ((span - RING_GAP / r) / 2.0).max(0.0).tan();
    let count = ((2.0 * reach / STAND_W) as usize).min(RING_RUN);
    let mut out = Vec::new();
    for run in 0..runs {
        let row = round.frame(PI + span * (run as f32 + 0.5), r);
        for i in 0..count {
            let stand = row.compose(Place::new(Vec3::X * ((i as f32 - (count as f32 - 1.0) / 2.0) * STAND_W), 0));
            let off = stand.pos - round.centre;
            let bearing = off.x.atan2(-off.z);
            let clear = (STAIR_CLEARANCE + STAND_W) / r;
            if round.stairs.is_some_and(|(low, high)| bearing > low - clear && bearing < high + clear) {
                continue;
            }
            out.push(stand);
        }
    }
    out
}

/// A round room: its wall is a ring of flat stretches (facets) whose
/// corners lie on a circle, under a dome.
pub struct Round {
    /// Centre of the circle, on the floor (local).
    pub centre: Vec3,
    pub radius: f32,
    /// In order round the wall, by bearing (see [`bearing_dir`]), starting
    /// just past the entrance.
    pub facets: Vec<Facet>,
    /// How far the dome rises above the top of the wall.
    pub dome: f32,
    /// Bearings of the low and the high end of the stairwell, which curves
    /// along the wall, if the room has several floors (a grand rotunda:
    /// more than two, the grand staircases being the way to the first
    /// gallery).
    pub stairs: Option<(f32, f32)>,
    /// Set if this is the grand rotunda at the root of the filesystem.
    pub grand: Option<Grand>,
}

/// What only the grand rotunda at the root of the filesystem has (see the
/// module docs), besides its fountain, which is in the middle of it.
#[derive(Clone, Copy, Debug)]
pub struct Grand {
    /// How many columns stand round the open middle on each floor, under
    /// the edge of the gallery above (or of the dome), if the room has
    /// several floors: evenly spaced, with the middle of a gap between
    /// two of them due north.
    pub columns: usize,
    /// Width of a flight of the grand staircases.
    pub flight_w: f32,
}

/// A flat stretch of a round room's wall, between two bearings.
#[derive(Clone, Copy, Debug)]
pub struct Facet {
    pub from: f32,
    pub to: f32,
    /// Whether doorways go here (on the floors that have one in this
    /// place), or the entrance.
    pub door: bool,
}

impl Facet {
    pub fn bearing(&self) -> f32 {
        (self.from + self.to) / 2.0
    }
}

impl Round {
    /// The point on the circle at `bearing`, on the floor.
    pub fn corner(&self, bearing: f32) -> Vec3 {
        self.centre + bearing_dir(bearing) * self.radius
    }

    /// A frame at `bearing`, `r` from the centre: +x runs on round the
    /// room (towards greater bearings), +z points at the centre.
    pub fn frame(&self, bearing: f32, r: f32) -> Place {
        Place::turned(self.centre + bearing_dir(bearing) * r, -bearing)
    }

    /// Half the length of a facet, and how far its middle is from the
    /// centre.
    pub fn chord(&self, f: &Facet) -> (f32, f32) {
        let (sin, cos) = ((f.to - f.from) / 2.0).sin_cos();
        (self.radius * sin, self.radius * cos)
    }

    /// The frame of a facet: its origin in the middle of it, on the floor
    /// and the inner face of the wall, +x along it, +z into the room.
    pub fn facet_frame(&self, f: &Facet) -> Place {
        self.frame(f.bearing(), self.chord(f).1)
    }

    /// Inner edge of the galleries of the upper floors.
    pub fn atrium(&self) -> f32 {
        self.radius - GALLERY_W
    }

    /// Radius of the dome where it starts, when built with `floors`
    /// floors: it rises from the wall, or in a grand rotunda with
    /// galleries from the arcade round the open middle.
    pub fn dome_radius(&self, floors: usize) -> f32 {
        if self.grand.is_some() && floors > 1 { self.atrium() } else { self.radius }
    }

    /// The flights of a grand rotunda's staircases when built with
    /// `floors` floors, each as a frame: its origin on the ground under
    /// the middle of the flight's top end, which is at the edge of the
    /// first gallery, +z down the flight towards the middle of the room,
    /// for [`GRAND_RUN`]. One comes from the east and one from the west,
    /// so they are square to the room.
    pub fn grand_flights(&self, floors: usize) -> Vec<Place> {
        if self.grand.is_none() || floors < 2 {
            return Vec::new();
        }
        [(1.0, 3), (-1.0, 1)]
            .into_iter()
            .map(|(side, quarter)| Place::new(self.centre + Vec3::X * (side * self.atrium()), quarter))
            .collect()
    }

    /// Bearings of the columns of a grand rotunda (see [`Grand::columns`]).
    pub fn column_bearings(&self) -> impl Iterator<Item = f32> + '_ {
        let count = self.grand.map_or(0, |g| g.columns);
        (0..count).map(move |i| (i as f32 + 0.5) * std::f32::consts::TAU / count as f32)
    }
}

/// The heap of cubes in the middle of a git repository's room, one for
/// each commit (the cubes themselves are in [`RoomLayout::faces`] and
/// [`RoomLayout::marks`]).
pub struct Pile {
    /// The middle of it, on the floor (local).
    pub centre: Vec3,
    /// How far it reaches from there, and how high.
    pub radius: f32,
    pub height: f32,
    /// Boxes (local) that keep the player out of it.
    pub solids: Vec<(Vec3, Vec3)>,
    /// Bearings from it of the spotlights on it.
    pub spots: Vec<f32>,
}

/// A statue of one of a repository's authors.
pub struct Statue {
    /// Where it stands (local), facing along its own +z.
    pub place: Place,
    /// Whether it is of a bot, which has an antenna.
    pub bot: bool,
    /// Height of its plinth: the more commits, the higher.
    pub plinth: f32,
}

/// A room's `README.md`, lying open on a plinth instead of standing on a
/// shelf.
pub struct Readme {
    pub entry: FsEntry,
    /// Centre of the plinth's footprint on the floor (local).
    pub pos: Vec3,
}

/// A glTF model, standing on a plinth instead of on a shelf.
pub struct Model {
    pub entry: FsEntry,
    /// The middle of the plinth's footprint on the floor (local); the
    /// model faces along its +z.
    pub place: Place,
}

/// Alpha that marks a box of [`RoomLayout::paint`] as one a glint sweeps
/// across. Must match `GLINT_ALPHA` in `portal_clip.wesl`, which draws it.
pub const GLINT_ALPHA: f32 = 0.5;

/// A flat piece standing on the floor whose sides needn't be square to one
/// another: a stretch of a branch path in a git history hall, cut to meet
/// the next one at a bend.
pub struct Prism {
    /// Its corners on the floor (x, z; local), in order round it.
    pub corners: [Vec2; 4],
    /// How high it stands.
    pub top: f32,
    pub color: Color,
}

/// A flat, coloured, four-cornered face that is only looked at: a side of
/// a cube in the pile of commits that isn't up against another cube.
pub struct Face {
    /// Its corners (local), in order round it.
    pub corners: [Vec3; 4],
    /// Which way it faces.
    pub normal: Vec3,
    pub color: Color,
}

/// A commit's mark on the floor of a git history hall, which can be read
/// like a book.
pub struct Mark {
    pub entry: FsEntry,
    /// The box that counts as looking at it (local).
    pub min: Vec3,
    pub max: Vec3,
}

/// A room's ceiling lamps where they aren't simply spread along its centre
/// line: `count` of them `step` apart along z, starting at (`x`, `z`).
/// The row is lit as if it went on by `before` and `after` more lamps at
/// either end: those of the rooms it is openly joined to.
#[derive(Clone, Copy, Debug)]
pub struct LampRow {
    pub x: f32,
    pub z: f32,
    pub step: f32,
    pub count: usize,
    pub before: usize,
    pub after: usize,
}

/// How a floating label looks: like any other, or one of those that mark
/// something to do with git.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabelStyle {
    Plain,
    /// The doorway of a git history hall, which says how many commits it
    /// has.
    Git,
    /// A milestone where the month changes.
    Month,
    /// The branches and tags that point at a commit, over its star.
    Ref,
    /// The name on a rack in the engine room: small, and only
    /// read from close by.
    Plate,
    /// What a gauge in the boiler room reads: as small, but read from as
    /// far away as the board of gauges can be made out.
    Gauge,
}

/// A floating label at a point in the room (local).
pub struct Caption {
    pub pos: Vec3,
    pub text: String,
    pub style: LabelStyle,
}

pub struct RoomLayout {
    pub path: PathBuf,
    pub width: f32,
    pub depth: f32,
    pub has_entrance: bool,
    /// Number of floors (1 for an ordinary room).
    pub floors: usize,
    pub doors: Vec<Door>,
    /// z of the centre of the fireplace on the east wall (ground floor), if
    /// the room has one.
    pub hearth_z: Option<f32>,
    pub units: Vec<Unit>,
    pub books: Vec<Book>,
    pub pictures: Vec<Picture>,
    /// The stands that some of the pictures are on: the middle of each
    /// one's footprint on the (ground) floor, its faces towards ±z.
    pub stands: Vec<Place>,
    pub readme: Option<Readme>,
    /// The models on their plinths.
    pub models: Vec<Model>,
    /// Whether the room is a sculpture hall (see the module docs), which
    /// has a floor of marble squares.
    pub sculpture: bool,
    pub shelf_dirs: usize,
    pub books_not_shown: usize,
    pub rooms_not_shown: usize,
    /// Mean age in days of the room's files (those of its bookcase-folders
    /// too), by when they were last modified; `None` if it has none.
    pub avg_age_days: Option<f32>,
    pub error: Option<String>,
    /// Not known yet (a git history gallery whose commits git is still
    /// listing): to be laid out again, not kept or built.
    pub pending: bool,
    /// Whether the entrance (and its corridor) is a round arch: a git
    /// history hall's.
    pub arched: bool,
    /// Set if the entrance is an open join with the parent room instead of
    /// a doorway and corridor (see [`Door::open`]): its x range (local).
    pub entrance: Option<(f32, f32)>,
    /// The ceiling lamps, if not the usual ones.
    pub lamps: Option<LampRow>,
    /// Coloured boxes (room space) that are only looked at: the graph on a
    /// git history hall's floor. Those with an alpha of [`GLINT_ALPHA`] are
    /// as opaque as the rest, but glint.
    pub paint: Vec<(Transform, Color)>,
    /// The same, for pieces that aren't boxes.
    pub prisms: Vec<Prism>,
    pub faces: Vec<Face>,
    pub marks: Vec<Mark>,
    pub captions: Vec<Caption>,
    /// Set if the room is round; `width` and `depth` are then both its
    /// diameter.
    pub round: Option<Round>,
    pub pile: Option<Pile>,
    pub statues: Vec<Statue>,
    /// Where an engine room's racks can stand (see the module docs):
    /// the middle of each one's footprint on the floor, its front towards
    /// +z of its frame, nearest the entrance first. Empty in other rooms.
    pub bays: Vec<Place>,
    /// The machines on the floor of a hall of machinery (see `plant.rs`).
    /// Empty in other rooms.
    pub fixtures: Vec<Fixture>,
}

impl RoomLayout {
    /// An empty room at `path`, to be filled in.
    pub fn blank(path: &Path) -> RoomLayout {
        RoomLayout {
            path: path.to_path_buf(),
            width: MIN_ROOM_W,
            depth: 8.0,
            has_entrance: true,
            floors: 1,
            doors: Vec::new(),
            hearth_z: None,
            units: Vec::new(),
            books: Vec::new(),
            pictures: Vec::new(),
            stands: Vec::new(),
            readme: None,
            models: Vec::new(),
            sculpture: false,
            shelf_dirs: 0,
            books_not_shown: 0,
            rooms_not_shown: 0,
            avg_age_days: None,
            error: None,
            pending: false,
            arched: false,
            entrance: None,
            lamps: None,
            paint: Vec::new(),
            prisms: Vec::new(),
            faces: Vec::new(),
            marks: Vec::new(),
            captions: Vec::new(),
            round: None,
            pile: None,
            statues: Vec::new(),
            bays: Vec::new(),
            fixtures: Vec::new(),
        }
    }

    /// Height of the highest point of the ceiling when built with `floors`
    /// floors.
    pub fn ceiling(&self, floors: usize) -> f32 {
        room_height(floors) + self.round.as_ref().map_or(0.0, |r| r.dome)
    }

    /// Whether `p` (local) is in the entrance corridor.
    pub fn in_corridor(&self, p: Vec3) -> bool {
        self.has_corridor() && p.x.abs() <= DOOR_W / 2.0 && (0.0..=CORRIDOR_LEN).contains(&p.z)
    }

    /// Whether `p` (local, at the feet) is in the room or its entrance
    /// corridor, when built with `floors` floors.
    pub fn contains(&self, p: Vec3, floors: usize) -> bool {
        let below = |top: f32| p.y >= -0.3 && p.y < top;
        if self.in_corridor(p) && below(DOOR_H) {
            return true;
        }
        let inside = match &self.round {
            Some(r) => (p - r.centre).xz().length() <= r.radius,
            None => p.x.abs() <= self.width / 2.0 && (-self.depth..=0.0).contains(&p.z),
        };
        inside && below(self.ceiling(floors))
    }

    /// Whether a corridor leads from the entrance back to the parent room.
    pub fn has_corridor(&self) -> bool {
        self.has_entrance && self.entrance.is_none()
    }

    pub fn door_to(&self, child: &Path) -> Option<&Door> {
        self.doors.iter().find(|d| d.entry.path == child)
    }

    pub fn has_stairs(&self) -> bool {
        self.floors > 1
    }

    /// Half-width of the open centre; the galleries lie outside it.
    pub fn atrium_half(&self) -> f32 {
        self.width / 2.0 - GALLERY_W
    }

    /// Floor areas of each upper floor (xz min/max): galleries along all
    /// four walls around the open centre, an unbroken loop. The west one
    /// narrows to pass beside the stairs.
    pub fn gallery_rects(&self) -> Vec<(Vec2, Vec2)> {
        let (hw, d, a) = (self.width / 2.0, self.depth, self.atrium_half());
        let (n, s) = (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF);
        vec![
            (Vec2::new(a, -d), Vec2::new(hw, 0.0)),
            (Vec2::new(-hw, -d), Vec2::new(-a, n)),
            (Vec2::new(self.stair_x().1, n), Vec2::new(-a, s)),
            (Vec2::new(-hw, s), Vec2::new(-a, 0.0)),
            (Vec2::new(-a, -d), Vec2::new(a, -d + GALLERY_W)),
            (Vec2::new(-a, -GALLERY_W), Vec2::new(a, 0.0)),
        ]
    }

    /// x range of the stairs, against the west wall.
    pub fn stair_x(&self) -> (f32, f32) {
        let x0 = -self.width / 2.0;
        (x0, x0 + STAIR_W)
    }

    /// Flights of stairs when built with `floors` floors, one above the
    /// other: each starts at the end nearer the entrance and rises
    /// northwards, so the way from the top of one to the bottom of the next
    /// is back along the gallery beside them.
    pub fn stairs(&self, floors: usize) -> Vec<Stair> {
        let (x0, x1) = self.stair_x();
        (0..floors.min(self.floors).saturating_sub(1))
            .map(|s| Stair {
                from_floor: s,
                low_z: STAIR_CENTER_Z + STAIR_HALF,
                x0,
                x1,
            })
            .collect()
    }

    /// Everything the player can stand on, in local space, when built with
    /// `floors` floors.
    pub fn surfaces_local(&self, floors: usize) -> Vec<Surface> {
        let hw = self.width / 2.0;
        let d = self.depth;
        let corridor = self.has_corridor().then(|| {
            Surface::flat(Vec2::new(-DOOR_W / 2.0, 0.0), Vec2::new(DOOR_W / 2.0, CORRIDOR_LEN), 0.0)
        });
        if let Some(round) = &self.round {
            // The floor, the galleries (which narrow to pass beside the
            // stairs) and the flights of stairs, one above the other.
            use std::f32::consts::TAU;
            let centre = round.centre.xz();
            let (wall, edge) = (round.radius + 0.05, round.atrium());
            let part = |r0: f32, r1: f32, from: f32, to: f32, y: f32, rise: f32| {
                Surface::sector(Sector { centre, r0, r1, from, to, rise }, y)
            };
            let mut out = vec![part(0.0, wall, 0.0, TAU, 0.0, 0.0)];
            out.extend(corridor);
            let floors = floors.min(self.floors);
            for k in 1..floors {
                let y = k as f32 * FLOOR_H;
                match round.stairs {
                    Some((low, high)) => {
                        out.push(part(edge, wall, high, low + TAU, y, 0.0));
                        out.push(part(edge, round.radius - STAIR_W, low, high, y, 0.0));
                    }
                    None => out.push(part(edge, wall, 0.0, TAU, y, 0.0)),
                }
            }
            if let Some((low, high)) = round.stairs {
                for k in 0..floors.saturating_sub(1) {
                    out.push(part(round.radius - STAIR_W, wall, low, high, k as f32 * FLOOR_H, FLOOR_H));
                }
            }
            // A grand rotunda's staircases: ramps from the ground up to the
            // edge of the first gallery.
            let half = round.grand.map_or(0.0, |g| g.flight_w / 2.0);
            for flight in round.grand_flights(floors) {
                let (a, b) = (flight.apply(Vec3::new(-half, 0.0, 0.0)), flight.apply(Vec3::new(half, 0.0, GRAND_RUN)));
                out.push(Surface {
                    min: a.xz().min(b.xz()),
                    max: a.xz().max(b.xz()),
                    origin: flight.apply(Vec3::Z * GRAND_RUN),
                    grad: -flight.rotate(Vec3::Z).xz() * (FLOOR_H / GRAND_RUN),
                    sector: None,
                });
            }
            return out;
        }
        let mut out = vec![Surface::flat(Vec2::new(-hw, -d), Vec2::new(hw, 0.0), 0.0)];
        out.extend(corridor);
        if let Some(hz) = self.hearth_z {
            // The hearthstone is a step to stand on.
            let half = HEARTH_W / 2.0 - HEARTH_STONE_INSET;
            let front = hw - HEARTH_D;
            out.push(Surface::flat(
                Vec2::new(front - HEARTH_STONE, hz - half),
                Vec2::new(front, hz + half),
                HEARTH_STEP,
            ));
        }
        let floors = floors.min(self.floors);
        for k in 1..floors {
            let y = k as f32 * FLOOR_H;
            out.extend(self.gallery_rects().into_iter().map(|(lo, hi)| Surface::flat(lo, hi, y)));
        }
        for s in self.stairs(floors) {
            out.push(Surface {
                min: Vec2::new(s.x0, STAIR_CENTER_Z - STAIR_HALF),
                max: Vec2::new(s.x1, STAIR_CENTER_Z + STAIR_HALF),
                origin: Vec3::new(s.x0, s.from_floor as f32 * FLOOR_H, s.low_z),
                grad: Vec2::new(0.0, -s.low_end() * FLOOR_H / (2.0 * STAIR_HALF)),
                sector: None,
            });
        }
        out
    }
}

/// z range of the stairs.
fn stairwell_z() -> (f32, f32) {
    (STAIR_CENTER_Z - STAIR_HALF, STAIR_CENTER_Z + STAIR_HALF)
}

pub fn hash01(s: &str, salt: u64) -> f32 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    salt.hash(&mut h);
    s.hash(&mut h);
    (h.finish() % 10_000) as f32 / 10_000.0
}

/// Whether a file is shown as a book clasped and locked.
fn is_sealed(e: &FsEntry) -> bool {
    e.kind == EntryKind::File && fsread::is_secret(&e.name)
}

/// The least thickness of a sealed book: room for the padlock on its spine.
pub const SEALED_MIN_T: f32 = 0.06;

fn book_size(e: &FsEntry) -> Vec3 {
    let thickness = (0.03 + 0.012 * ((e.size as f32) + 1.0).log10()).min(0.14);
    let thickness = if is_sealed(e) { thickness.max(SEALED_MIN_T) } else { thickness };
    let height = 0.26 + 0.12 * hash01(&e.name, 1);
    let depth = 0.18 + 0.05 * hash01(&e.name, 2);
    Vec3::new(thickness, height, depth)
}

/// Books laid out within one bookcase, in bookcase-local coordinates.
struct UnitFill {
    kind: UnitKind,
    /// Each with its centre, its size and, for a tape, for a sealed book
    /// and for a stack of paper, which way it faces.
    books: Vec<(FsEntry, Vec3, Vec3, Option<f32>, Option<f32>, Option<f32>)>,
    face: usize,
    shelf: usize,
    cursor: f32,
    /// If the last thing put on the shelf was a tape: where the bottom
    /// tape of its stack is, and how many are in the stack.
    stack: Option<(Vec3, usize)>,
}

impl UnitFill {
    fn new(kind: UnitKind) -> Self {
        UnitFill {
            kind,
            books: Vec::new(),
            face: 0,
            shelf: 0,
            cursor: -BOOK_SPAN,
            stack: None,
        }
    }

    /// Tries to place a book; returns false when the bookcase is full.
    fn push(&mut self, entry: &FsEntry) -> bool {
        let tape = is_tape(entry);
        // Out of the bookcase, on the face being filled.
        let front = if self.face == 0 { 1.0 } else { -1.0 };
        // A tape goes on top of the tape before it, a little askew, until
        // the stack is high enough.
        if let (true, Some((bottom, count))) = (tape, &mut self.stack)
            && *count < TAPE_STACK
        {
            let askew = (hash01(&entry.name, 7) - 0.5) * 0.012;
            let center = *bottom + Vec3::new(askew, *count as f32 * TAPE.y, 0.0);
            *count += 1;
            self.books.push((entry.clone(), center, TAPE, Some(front), None, None));
            return true;
        }
        let papers = !tape && is_papers(entry);
        let size = if tape {
            TAPE
        } else if papers {
            papers_size(entry)
        } else {
            book_size(entry)
        };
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
        let sealed = (!tape && !papers && is_sealed(entry)).then_some(front);
        self.books.push((entry.clone(), center, size, tape.then_some(front), sealed, papers.then_some(front)));
        self.cursor += size.x + if tape || papers { 0.012 } else { 0.004 };
        self.stack = tape.then_some((center, 1));
        true
    }
}

/// Splits `[from, to]` around the given cut intervals and returns the centres
/// of as many bookcases as fit in each free stretch (centred in the stretch).
fn cases_along(from: f32, to: f32, cuts: &[(f32, f32)]) -> Vec<f32> {
    let mut out = Vec::new();
    for (a, b) in free_stretches(from, to, cuts) {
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

/// The parts of `[from, to]` outside the given cut intervals (some may be
/// empty or negative in length).
fn free_stretches(from: f32, to: f32, cuts: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let mut cuts = cuts.to_vec();
    cuts.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut free = Vec::new();
    let mut start = from;
    for (c0, c1) in cuts {
        free.push((start, c0.min(to)));
        start = start.max(c1);
    }
    free.push((start, to));
    free
}

/// Where the doorways are, before the room depth is known.
struct DoorPlan {
    entrance: bool,
    north: bool,
    /// Ground-floor doorways only: bookcases stand on the ground floor.
    east_z: Vec<f32>,
    west_z: Vec<f32>,
    /// The doorways (east, west) of each upper floor, whose galleries have
    /// bookcases along the walls.
    upper: Vec<(Vec<f32>, Vec<f32>)>,
    /// Whether there is a stairwell (in the west gallery), kept free of
    /// bookcases.
    stairs: bool,
    /// Whether the room gets a fireplace (on the east wall).
    hearth: bool,
    /// Whether the room gets a plinth for its `README.md`.
    plinth: bool,
    /// A pile of commits on the room's centre line: z of its middle, and
    /// its radius.
    pile: Option<(f32, f32)>,
    /// Whether the room is an engine room, whose floor is kept for the
    /// racks (see [`engine_bays`]) instead of freestanding bookcases, or a
    /// hall of machinery, whose floor is kept for its fixtures.
    engine: bool,
}

/// Rooms that get a fireplace: home directories.
fn has_hearth(path: &Path) -> bool {
    path.parent().is_some_and(is_users_dir)
}

/// The folder that holds the users' home directories: `/home` on Linux and
/// other Unixes, `/Users` on macOS.
#[cfg(not(windows))]
fn is_users_dir(dir: &Path) -> bool {
    dir == Path::new(if cfg!(target_os = "macos") { "/Users" } else { "/home" })
}

/// The folder that holds the users' home directories: `\Users` at the root of
/// any drive, `C:\Users` or (as `canonicalize` gives it) `\\?\C:\Users`.
#[cfg(windows)]
fn is_users_dir(dir: &Path) -> bool {
    use std::path::Component;
    let mut c = dir.components();
    matches!(c.next(), Some(Component::Prefix(_)))
        && c.next() == Some(Component::RootDir)
        && matches!(c.next(), Some(Component::Normal(n)) if n.eq_ignore_ascii_case("Users"))
        && c.next().is_none()
}

/// Centre (z) of the fireplace on the east wall, if the room has one: the
/// middle of the longest stretch of wall between the ground-floor doorways.
/// The east wall because the stairwell, if any, is always on the west.
fn hearth_z(depth: f32, doors: &DoorPlan) -> Option<f32> {
    if !doors.hearth {
        return None;
    }
    let wd = UnitKind::Wall.depth();
    let cuts: Vec<_> = doors.east_z.iter().map(|z| door_cut(*z)).collect();
    free_stretches(-depth + wd, -wd, &cuts)
        .into_iter()
        .filter(|(a, b)| b - a >= 2.0 * HEARTH_CUT)
        .max_by(|x, y| (x.1 - x.0).total_cmp(&(y.1 - y.0)))
        .map(|(a, b)| (a + b) / 2.0)
}

fn door_cut(center: f32) -> (f32, f32) {
    let h = DOOR_W / 2.0 + DOOR_CLEARANCE;
    (center - h, center + h)
}

/// All bookcase slots for a room, in the order they are filled: the wall
/// units of the ground floor, then two rows of freestanding (back-to-back)
/// units running the length of the room on either side of its centre
/// line, then the wall units of the galleries, floor by floor.
///
/// The rows are broken level with every pair of side doorways, so one can
/// cross from a doorway to the one opposite, and keep clear of whatever
/// stands on the floor. The stairwell needs no gap: rooms with one are wide
/// enough for the rows to stand well clear of it.
fn bookcase_slots(width: f32, depth: f32, doors: &DoorPlan) -> Vec<(UnitKind, Place)> {
    let hw = width / 2.0;
    let wd = UnitKind::Wall.depth();
    let hearth = hearth_z(depth, doors);
    let has_child_rooms = doors.north || !doors.east_z.is_empty() || !doors.west_z.is_empty();

    // The wall units of one floor, given its doorways.
    let walls = |floor: usize, east_z: &[f32], west_z: &[f32]| {
        let ground = floor == 0;
        let y = floor as f32 * FLOOR_H;
        let end_cut = |door: bool| -> Vec<(f32, f32)> { (ground && door).then(|| door_cut(0.0)).into_iter().collect() };
        let mut east_cuts: Vec<_> = east_z.iter().map(|z| door_cut(*z)).collect();
        if let (true, Some(z)) = (ground, hearth) {
            east_cuts.push((z - HEARTH_CUT, z + HEARTH_CUT));
        }
        let mut west_cuts: Vec<_> = west_z.iter().map(|z| door_cut(*z)).collect();
        if doors.stairs {
            // Keep the stairwell and the way to its ends clear.
            let (z0, z1) = stairwell_z();
            west_cuts.push((z0 - STAIR_CLEARANCE, z1 + STAIR_CLEARANCE));
        }

        // The end walls run the full width; the side walls stop short of the
        // corners so the units never overlap there.
        let mut wall = Vec::new();
        for x in cases_along(-hw, hw, &end_cut(doors.entrance)) {
            wall.push(Place::new(Vec3::new(x, y, -wd / 2.0), 2));
        }
        for z in cases_along(-depth + wd, -wd, &east_cuts) {
            wall.push(Place::new(Vec3::new(hw - wd / 2.0, y, z), 3));
        }
        for z in cases_along(-depth + wd, -wd, &west_cuts) {
            wall.push(Place::new(Vec3::new(-hw + wd / 2.0, y, z), 1));
        }
        for x in cases_along(-hw, hw, &end_cut(doors.north)) {
            wall.push(Place::new(Vec3::new(x, y, -depth + wd / 2.0), 0));
        }
        if has_child_rooms {
            // Fill the walls starting near the entrance and working inwards.
            wall.sort_by(|a, b| b.pos.z.total_cmp(&a.pos.z).then(a.pos.x.total_cmp(&b.pos.x)));
        } else {
            // No doorways to walk on to: start with the wall facing the entrance,
            // so the books are in view without turning around, and work back
            // towards the entrance.
            wall.sort_by(|a, b| a.pos.z.total_cmp(&b.pos.z).then(a.pos.x.total_cmp(&b.pos.x)));
        }
        wall.into_iter().map(|p| (UnitKind::Wall, p))
    };

    let mut slots: Vec<_> = walls(0, &doors.east_z, &doors.west_z).collect();

    // The freestanding rows, with three aisles of the same width: one
    // down the middle and one along each wall's bookcases.
    let fd = UnitKind::Freestanding.depth();
    let row_x = (width - 2.0 * wd - 2.0 * fd) / 6.0 + fd / 2.0;
    let inner = row_x - fd / 2.0;
    // Crossings, level with the side doorways (and where those would be).
    let mut cuts: Vec<(f32, f32)> = (0..).map(side_z).take_while(|z| *z > -depth).map(door_cut).collect();
    if doors.plinth && inner < PLINTH_HALF.x + PLINTH_CLEARANCE.x {
        let (z, reach) = (plinth_z(depth, doors), PLINTH_HALF.y + PLINTH_CLEARANCE.y);
        cuts.push((z - reach, z + reach));
    }
    if let Some((z, r)) = doors.pile {
        let reach = r + PILE_CLEARANCE;
        if inner < reach {
            cuts.push((z - reach, z + reach));
        }
    }
    let mut rows = Vec::new();
    // An engine room's racks stand there instead.
    let sides: &[(f32, i32)] = if doors.engine { &[] } else { &[(-1.0, 1), (1.0, 3)] };
    for &(side, quarter) in sides {
        let mut cuts = cuts.clone();
        if let Some(hz) = hearth.filter(|_| side > 0.0) {
            // Leave space in front of the fireplace.
            if row_x + fd / 2.0 > hw - HEARTH_D - HEARTH_STONE - HEARTH_CLEARANCE {
                cuts.push((hz - HEARTH_CUT, hz + HEARTH_CUT));
            }
        }
        // Each faces the middle aisle (its other face the side aisle).
        for z in cases_along(-depth + ROW_END_ZONE, -ENTRY_ZONE, &cuts) {
            rows.push(Place::new(Vec3::new(side * row_x, 0.0, z), quarter));
        }
    }
    // Starting near the entrance: the stretch of one row up to a crossing,
    // then the stretch opposite, then on beyond the crossing.
    let stretch = |z: f32| ((-z - SIDE_MARGIN) / SIDE_SLOT + 0.5).floor();
    rows.sort_by(|a, b| {
        (stretch(a.pos.z).total_cmp(&stretch(b.pos.z)))
            .then(a.pos.x.total_cmp(&b.pos.x))
            .then(b.pos.z.total_cmp(&a.pos.z))
    });
    slots.extend(rows.into_iter().map(|p| (UnitKind::Freestanding, p)));

    for (i, (east_z, west_z)) in doors.upper.iter().enumerate() {
        slots.extend(walls(i + 1, east_z, west_z));
    }
    slots
}

/// Where the racks of an engine room can stand: [`BAY_ROWS`] rows down
/// the length of the room, each two lines back to back, with aisles of the
/// same width between them and along the walls' bookcases, which leaves
/// the stairwell clear. Like the rows of freestanding bookcases they are
/// broken level with the side doorways. Nearest the entrance first.
fn engine_bays(width: f32, depth: f32) -> Vec<Place> {
    let row_d = 2.0 * BAY_DEPTH + BAY_BACK_GAP;
    let inner = width - 2.0 * UnitKind::Wall.depth();
    let aisle = (inner - BAY_ROWS as f32 * row_d) / (BAY_ROWS + 1) as f32;
    let cuts: Vec<(f32, f32)> = (0..).map(side_z).take_while(|z| *z > -depth).map(door_cut).collect();
    let mut bays = Vec::new();
    for row in 0..BAY_ROWS {
        let x = -inner / 2.0 + aisle + row_d / 2.0 + row as f32 * (row_d + aisle);
        for (a, b) in free_stretches(-depth + ROW_END_ZONE, -ENTRY_ZONE, &cuts) {
            let n = ((b - a) / BAY_PITCH).floor().max(0.0) as usize;
            let first = a + (b - a - n as f32 * BAY_PITCH) / 2.0 + BAY_PITCH / 2.0;
            for z in (0..n).map(|i| first + i as f32 * BAY_PITCH) {
                // Back to back: one line faces west, the other east.
                for (side, quarter) in [(-1.0, 3), (1.0, 1)] {
                    let off = side * (BAY_BACK_GAP + BAY_DEPTH) / 2.0;
                    bays.push(Place::new(Vec3::new(x + off, 0.0, z), quarter));
                }
            }
        }
    }
    bays.sort_by(|a, b| b.pos.z.total_cmp(&a.pos.z).then(a.pos.x.total_cmp(&b.pos.x)));
    bays
}

/// How near the middle of a model's plinth against the wall the middle of
/// a bookcase can't be: less than from there to the slots beside its own.
const PLINTH_REACH: f32 = 1.0;

/// Takes the slots of `count` wall bookcases of the ground floor for the
/// plinths of models instead, and gives where those stand: the slots
/// nearest the far end of the room (which is `depth` long), so the models
/// face whoever comes in. `facets` (a round room's: which facet each slot
/// is on) loses what the slots lose. `None` if there are too few slots.
fn wall_plinths(
    slots: &mut Vec<(UnitKind, Place)>,
    mut facets: Option<&mut Vec<Option<usize>>>,
    count: usize,
    depth: f32,
) -> Option<Vec<Place>> {
    let far = Vec3::new(0.0, 0.0, -depth);
    let out_from_wall = MODEL_WALL_GAP + MODEL_PLINTH_HALF - UnitKind::Wall.depth() / 2.0;
    let mut plinths = Vec::with_capacity(count);
    for _ in 0..count {
        let (i, _) = slots
            .iter()
            .enumerate()
            .filter(|(_, (kind, p))| *kind == UnitKind::Wall && floor_at(p.pos.y) == 0)
            .min_by(|a, b| a.1.1.pos.distance(far).total_cmp(&b.1.1.pos.distance(far)))?;
        let plinth = slots[i].1.compose(Place::new(Vec3::Z * out_from_wall, 0));
        // Its own slot goes, and with it any that what stands out from the
        // wall here would be in the way of: the one round a corner.
        for j in (0..slots.len()).rev() {
            let (kind, p) = slots[j];
            let near = kind == UnitKind::Wall && floor_at(p.pos.y) == 0 && p.pos.distance(plinth.pos) < PLINTH_REACH;
            if j == i || near {
                slots.remove(j);
                if let Some(facets) = facets.as_mut().filter(|f| j < f.len()) {
                    facets.remove(j);
                }
            }
        }
        plinths.push(plinth);
    }
    Some(plinths)
}

/// Columns of a sculpture hall's grid of `count` plinths: as many as
/// there are rows, or one more.
fn hall_columns(count: usize) -> usize {
    (1..).find(|n| n * n >= count).unwrap()
}

/// Where the plinths of `count` models stand in a sculpture hall `side`
/// long and wide: in a square grid about the middle of it, as far apart
/// one way as the other, row by row from the entrance and each row from
/// the left. A last row that isn't full is in the middle of the hall's
/// width. The models face the entrance.
fn hall_grid(side: f32, count: usize) -> Vec<Place> {
    let columns = hall_columns(count);
    let rows = count.div_ceil(columns);
    let pitch = ((side - 2.0 * HALL_MARGIN) / (columns.max(2) - 1) as f32).clamp(HALL_PITCH, HALL_MAX_PITCH);
    (0..count)
        .map(|i| {
            let (row, column) = (i / columns, i % columns);
            let in_row = if row + 1 == rows { count - row * columns } else { columns };
            let x = (column as f32 - (in_row - 1) as f32 / 2.0) * pitch;
            let z = -side / 2.0 + ((rows - 1) as f32 / 2.0 - row as f32) * pitch;
            Place::new(Vec3::new(x, 0.0, z), 0)
        })
        .collect()
}

/// The floor that something at height `y` in a room is on.
pub fn floor_at(y: f32) -> usize {
    ((y + 0.01) / FLOOR_H) as usize
}

/// Puts each group of books into consecutive bookcases, each group starting
/// on a fresh one. Returns `None` if there are not enough slots. Unused slots
/// are dropped, so no empty bookcases are built: with the bookcases and
/// the books, returns how many of the slots (the first so many) were used.
fn fill_slots(
    groups: &[(Option<String>, Vec<FsEntry>)],
    slots: &[(UnitKind, Place)],
) -> Option<(Vec<Unit>, Vec<Book>, usize)> {
    let mut units = Vec::new();
    let mut books = Vec::new();
    let mut next = 0;

    let mut finish = |fill: UnitFill, place: Place, label: Option<String>, books: &mut Vec<Book>| {
        for (entry, c, size, tape, sealed, papers) in fill.books {
            books.push(Book {
                entry,
                place: Place { pos: place.apply(c), ..place },
                size,
                // A wall bookcase has one face, a freestanding one a
                // face on either side of its middle.
                front: if fill.kind == UnitKind::Wall { 1.0 } else { c.z.signum() },
                tape,
                sealed,
                papers,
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
    Some((units, books, next))
}

enum Child {
    Room(FsEntry),
    Shelf(FsEntry, Vec<FsEntry>),
}

fn classify(e: &FsEntry, show_hidden: bool, always_show: &HashSet<PathBuf>) -> Child {
    let mut e = e.clone();
    // Unreadable directories become doorways with a locked door.
    // Only the names of what is in the folder, and which of them are
    // folders, are needed to tell a room from a bookcase: the metadata of
    // the files is read once they are known to be books.
    let Ok(children) = fsread::scan_dir(&e.path, show_hidden, always_show) else {
        return Child::Room(e);
    };
    let children: Vec<fsread::Listed> = children.collect();
    e.child_count = Some(children.len());
    if always_show.contains(&e.path) {
        return Child::Room(e);
    }

    let (mut dirs, top_files): (Vec<_>, Vec<_>) = children.into_iter().partition(|c| c.is_dir);
    // Pictures want walls to hang on, and models a floor to stand on.
    let shown = |name: &str| fsread::is_image(name) || fsread::is_model(name);
    if top_files.len() > SHELF_DIR_MAX_FILES || top_files.iter().any(|c| shown(&c.name)) {
        return Child::Room(e);
    }
    // One level of subfolders is fine, as long as they hold only files.
    // Each is read only until it is known not to do: no further than the
    // first folder, picture or model in it, or the file that is one too many.
    dirs.sort_by_key(|c| c.name.to_lowercase());
    let mut files = top_files.len();
    let mut sub_files = Vec::new();
    for c in dirs {
        if always_show.contains(&c.path) {
            return Child::Room(e);
        }
        let Ok(sub) = fsread::scan_dir(&c.path, show_hidden, always_show) else {
            return Child::Room(e);
        };
        let mut found = Vec::new();
        for s in sub {
            files += 1;
            if s.is_dir || shown(&s.name) || files > SHELF_DIR_MAX_FILES {
                return Child::Room(e);
            }
            found.push(s);
        }
        sub_files.push((c.name, found));
    }

    // A bookcase: now the files are read, and put in order.
    let read = |files: Vec<fsread::Listed>| {
        let mut files: Vec<FsEntry> = files.into_iter().map(fsread::Listed::read).collect();
        fsread::sort_entries(&mut files);
        files
    };
    let mut books = read(top_files);
    for (dir, files) in sub_files {
        books.extend(read(files).into_iter().map(|mut s| {
            s.name = format!("{dir}/{}", s.name);
            s
        }));
    }
    Child::Shelf(e, books)
}

pub fn compute(
    path: &Path,
    show_hidden: bool,
    always_show: &HashSet<PathBuf>,
) -> RoomLayout {
    let timing = perf::span("lay out room");
    timing.note(|| path.display().to_string());
    let listed = perf::listed();
    let l = compute_timed(path, show_hidden, always_show);
    // A room whose layout isn't known yet is asked for every frame.
    if !l.pending {
        let now = perf::listed();
        perf::log(|| {
            format!(
                "laid out {} in {:.2} ms: {} directories listed, {} entries read; {} doors, {} books, {} pictures",
                path.display(),
                timing.elapsed().as_secs_f64() * 1000.0,
                now.0 - listed.0,
                now.1 - listed.1,
                l.doors.len(),
                l.books.len(),
                l.pictures.len(),
            )
        });
    }
    l
}

fn compute_timed(path: &Path, show_hidden: bool, always_show: &HashSet<PathBuf>) -> RoomLayout {
    if gitlog::is_log_room(path) {
        let _timing = perf::span("history hall");
        return gitlog::layout(path);
    }
    // The root of the filesystem: `/`, or a drive on Windows.
    compute_as(path, show_hidden, always_show, path.parent().is_none())
}

/// Lays out the room of the folder at `path`, as the root of the
/// filesystem (which has no way out, and is a grand rotunda) if `root`.
fn compute_as(path: &Path, show_hidden: bool, always_show: &HashSet<PathBuf>, root: bool) -> RoomLayout {
    let has_entrance = !root;
    // A repository's room depends on its history: until git has read that,
    // there is no telling what the room is like.
    let log = gitlog::door(path);
    let stats = match log.as_ref().map(|_| gitlog::stats(path)) {
        Some(gitlog::Known::Pending) => {
            return RoomLayout { has_entrance, pending: true, ..RoomLayout::blank(path) };
        }
        Some(gitlog::Known::Ready(stats)) => Some(stats),
        Some(gitlog::Known::Failed) | None => None,
    };

    let timing = perf::span("list the folder");
    let (entries, error) = match fsread::list_dir(path, show_hidden, always_show) {
        Ok(e) => (e, None),
        Err(e) => (Vec::new(), Some(e.to_string())),
    };
    timing.note(|| format!("{} entries", entries.len()));
    drop(timing);

    // The engine room: the folders of the processes are racks, which
    // come and go, not rooms (unless the way to where we started leads
    // through one).
    let engine = procfs::is_root(path);
    // How many processes there are of each name that shares racks.
    let mut processes: std::collections::HashMap<(bool, String), usize> = Default::default();
    let mut rooms = Vec::new();
    let mut shelves = Vec::new();
    let mut files = Vec::new();
    let timing = perf::span("list the subfolders and theirs (room or bookcase?)");
    timing.note(|| format!("{} subfolders", entries.iter().filter(|e| e.kind == EntryKind::Dir).count()));
    for e in &entries {
        match e.kind {
            EntryKind::Dir if engine && procfs::pid_of(&e.name).is_some() && !always_show.contains(&e.path) => {
                // Gone again already, or not to be read: a rack for it
                // all the same.
                let (name, kernel) = procfs::identity(&e.path).unwrap_or((e.name.clone(), false));
                *processes.entry((kernel, procfs::rack_name(&name, kernel).to_string())).or_default() += 1;
            }
            EntryKind::Dir => match classify(e, show_hidden, always_show) {
                Child::Room(r) => rooms.push(r),
                Child::Shelf(d, f) => shelves.push((d, f)),
            },
            _ => files.push(e.clone()),
        }
    }
    drop(timing);

    // The README lies open on a plinth rather than standing on a shelf.
    let is_readme = |f: &FsEntry, exact: bool| {
        f.kind == EntryKind::File
            && if exact { f.name == "README.md" } else { f.name.eq_ignore_ascii_case("README.md") }
    };
    let readme = files
        .iter()
        .position(|f| is_readme(f, true))
        .or_else(|| files.iter().position(|f| is_readme(f, false)))
        .map(|i| files.remove(i));

    // Images hang on the walls as pictures, each the shape of its image:
    // those that are what their names say, as far as their headers tell.
    let mut pictures: Vec<(FsEntry, (u32, u32))> = Vec::new();
    let timing = perf::span("read image headers");
    files.retain(|f| {
        let hangs = !engine
            && pictures.len() < MAX_PICTURES
            && f.kind == EntryKind::File
            && f.size <= fsread::MAX_IMAGE_BYTES
            && fsread::is_image(&f.name);
        match hangs.then(|| fsread::image_size(&f.path)).flatten() {
            Some(pixels) => {
                pictures.push((f.clone(), pixels));
                false
            }
            None => true,
        }
    });
    timing.note(|| format!("{} pictures", pictures.len()));
    drop(timing);

    // Models stand on plinths: in a grid in the middle of a sculpture
    // hall, if there are enough of them and the room isn't special
    // already; else a few against the wall.
    let is_model = |f: &FsEntry| {
        f.kind == EntryKind::File && f.size <= fsread::MAX_MODEL_BYTES && fsread::is_model(&f.name)
    };
    let sculpture = !root
        && log.is_none()
        && !engine
        && plant::Hall::of(path).is_none()
        && files.iter().filter(|f| is_model(f)).count() >= HALL_MODELS;
    let most = if sculpture { MAX_MODELS } else { WALL_MODELS };
    let mut models: Vec<FsEntry> = Vec::new();
    files.retain(|f| {
        let stands = models.len() < most && is_model(f);
        if stands {
            models.push(f.clone());
        }
        !stands
    });

    // A hall of machinery: what stands on its floor instead of on its
    // shelves. Not in a repository, whose heap of commits wants the floor,
    // nor in a rotunda.
    let hall = plant::Hall::of(path).filter(|_| log.is_none() && pictures.len() <= ROTUNDA_PICTURES);
    let (fixtures, hall_depth) = plant::arrange(match hall {
        Some(plant::Hall::Dev) => plant::dev_items(&mut files, plant::disk_bytes),
        Some(plant::Hall::Boot) => plant::boot_items(&mut files, plant::kernel_release().as_deref()),
        Some(plant::Hall::Sys) => plant::sys_items(plant::sensors()),
        None => Vec::new(),
    });
    let _timing = perf::span("place everything");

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
    // A repository's history comes first, where `.git` itself would be.
    if let Some(log) = log {
        rooms.insert(0, log);
    }

    let now = std::time::SystemTime::now();
    let ages: Vec<f32> = files
        .iter()
        .chain(&readme)
        .chain(pictures.iter().map(|(f, _)| f))
        .chain(&models)
        .chain(shelves.iter().flat_map(|(_, f)| f))
        .filter_map(|f| f.modified)
        .map(|m| now.duration_since(m).map_or(0.0, |d| d.as_secs_f32() / 86400.0))
        .collect();
    let avg_age_days = (!ages.is_empty()).then(|| ages.iter().sum::<f32>() / ages.len() as f32);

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

    // What is common to rooms of every shape.
    let common = RoomLayout {
        has_entrance,
        sculpture,
        shelf_dirs: shelves.len(),
        books_not_shown: not_shown,
        rooms_not_shown,
        avg_age_days,
        error,
        ..RoomLayout::blank(path)
    };
    // The commits, in a heap. All but small repositories get a round room
    // for it, and so does any room with many pictures that isn't a
    // sculpture hall.
    let heap = stats.as_ref().map(|s| Heap::new(s.commits.len(), &path.to_string_lossy()));
    let repo = stats.as_deref().zip(heap.as_ref());
    let size = stats.as_ref().map(|s| gitlog::RepoSize::of(s.count));
    // The root of the filesystem is a grand rotunda, unless it is a
    // repository, whose heap of commits wants the middle of the room.
    let grand = root && stats.is_none();
    let rotunda = pictures.len() > ROTUNDA_PICTURES && !sculpture;
    if grand || size.is_some_and(|s| s != gitlog::RepoSize::Small) || rotunda {
        return round_room(common, rooms, &groups, &pictures, models, readme, repo, size, grand);
    }

    // Many subfolders: stack the doorways into floors (east and west walls
    // only, so every floor has the same gallery layout). Otherwise one floor, with the
    // first subfolder straight ahead on the north wall.
    let floors = if rooms.len() > DOORS_PER_FLOOR {
        rooms.len().div_ceil(DOORS_PER_FLOOR)
    } else if engine {
        // Height for the screen that hangs over the racks (see
        // `world/htop.rs`), however few doorways there are.
        2
    } else {
        1
    };
    let (north, sides) = match rooms.split_first() {
        Some((n, rest)) if floors == 1 => (Some(n.clone()), rest.to_vec()),
        _ => (None, rooms.clone()),
    };
    // (floor, index within the floor) of each side doorway.
    let side_slot = |i: usize| {
        if floors > 1 {
            (i / DOORS_PER_FLOOR, i % DOORS_PER_FLOOR)
        } else {
            (0, i)
        }
    };
    let ground: Vec<usize> = (0..sides.len()).filter(|i| side_slot(*i).0 == 0).collect();
    // z of the doorways of one floor on the east (0) or west (1) wall.
    let doors_z = |floor: usize, side: usize| -> Vec<f32> {
        (0..sides.len())
            .map(side_slot)
            .filter(|(f, i)| *f == floor && i % 2 == side)
            .map(|(_, i)| side_z(i / 2))
            .collect()
    };
    let plan = DoorPlan {
        entrance: has_entrance,
        north: north.is_some(),
        east_z: doors_z(0, 0),
        west_z: doors_z(0, 1),
        upper: (1..floors).map(|f| (doors_z(f, 0), doors_z(f, 1))).collect(),
        stairs: floors > 1,
        hearth: has_hearth(path),
        // A sculpture hall's README is beside its entrance, and nothing
        // else stands on its floor but the grid.
        plinth: readme.is_some() && !sculpture,
        pile: heap
            .as_ref()
            .map(|h| (-(PILE_PLINTH_Z + PLINTH_HALF.y + PILE_GAP + h.radius), h.radius)),
        engine: engine || hall.is_some() || sculpture,
    };
    let bays_wanted = if engine {
        let taken: usize = processes.values().map(|n| n.div_ceil(BAY_LEVELS)).sum();
        taken + (taken / BAY_SPARE_SHARE).max(BAY_SPARE_MIN)
    } else {
        0
    };
    let side_slots = ground.len().div_ceil(2);
    let min_depth = (side_slots as f32 * SIDE_SLOT + 2.0 * SIDE_MARGIN)
        .max(8.0)
        // The stairwell is between the second and third doorways of the
        // west wall, whether those are there or not.
        .max(if floors > 1 { (DOORS_PER_FLOOR / 2) as f32 * SIDE_SLOT + 2.0 * SIDE_MARGIN } else { 0.0 })
        .max(plan.pile.map_or(0.0, |(z, r)| r + PILE_BEYOND - z))
        .max(hall_depth);

    // Whether a room so wide and deep has all it needs: bookcases that
    // hold all the books, room on what they leave free for all the
    // pictures, somewhere for the plinths of the models (and, in an engine
    // room, the bays it wants). If so, what stands where.
    let fit = |width: f32, depth: f32| {
        if engine && engine_bays(width, depth).len() < bays_wanted {
            return None;
        }
        let mut slots = bookcase_slots(width, depth, &plan);
        let plinths = if sculpture {
            hall_grid(depth, models.len())
        } else {
            wall_plinths(&mut slots, None, models.len(), depth)?
        };
        let (units, books, used) = fill_slots(&groups, &slots)?;
        let hung = hang_pictures(&pictures, &picture_tiers(&slots[used..], &[], false))?;
        let hung = (pictures.iter().zip(&hung).map(|(p, spots)| flat_picture(p, spots)).collect::<Vec<_>>(), stands_of(&hung));
        Some((depth, units, books, hung, plinths))
    };
    // The room is made deeper until it has: each step is room for one more
    // bookcase along every wall and row.
    let arrange = |width: f32| (0usize..).find_map(|step| fit(width, min_depth + step as f32 * UNIT_W)).unwrap();
    // Multi-floor rooms are always wide, so the stairs are not too steep,
    // and so are engine rooms, for their rows of racks, and halls of
    // machinery.
    let first_w = match plan.pile {
        _ if floors > 1 || engine || hall.is_some() => MAX_ROOM_W,
        Some(_) => PILE_ROOM_W,
        None => MIN_ROOM_W,
    };
    let (width, arranged) = if sculpture {
        // A square, large enough for the grid, and made larger either way
        // alike.
        let grid = 2.0 * HALL_MARGIN + (hall_columns(models.len()) - 1) as f32 * HALL_PITCH;
        let least = grid.max(min_depth).max(MIN_ROOM_W);
        (0usize..)
            .find_map(|step| {
                let side = least + step as f32 * UNIT_W;
                fit(side, side).map(|arranged| (side, arranged))
            })
            .unwrap()
    } else {
        let (mut width, mut arranged) = (first_w, arrange(first_w));
        // A room that books have made long is wide as well.
        if arranged.0 > min_depth.max(12.0) && width < MAX_ROOM_W {
            width = MAX_ROOM_W;
            arranged = arrange(MAX_ROOM_W);
        }
        (width, arranged)
    };
    let (depth, units, books, (pictures, stands), plinths) = arranged;
    let models = models.into_iter().zip(plinths).map(|(entry, place)| Model { entry, place }).collect();

    // Doorways.
    let mut doors = Vec::new();
    if let Some(n) = north {
        let point = Vec3::new(0.0, 0.0, -depth);
        doors.push(Door {
            arched: gitlog::is_log_room(&n.path),
            locked: lock_error(&n.path),
            open: None,
            entry: n,
            wall: Wall::North,
            point,
            outward: Vec3::NEG_Z,
            child_place: Place::new(point + Vec3::NEG_Z * CORRIDOR_LEN, 0),
            floor: 0,
        });
    }
    for (i, e) in sides.into_iter().enumerate() {
        let (floor, i) = side_slot(i);
        let z = side_z(i / 2);
        let (wall, outward, quarter) = if i % 2 == 0 {
            (Wall::East, Vec3::X, 3)
        } else {
            (Wall::West, Vec3::NEG_X, 1)
        };
        let point = Vec3::new(outward.x * width / 2.0, floor as f32 * FLOOR_H, z);
        doors.push(Door {
            arched: gitlog::is_log_room(&e.path),
            locked: lock_error(&e.path),
            open: None,
            entry: e,
            wall,
            point,
            outward,
            child_place: Place::new(point + outward * CORRIDOR_LEN, quarter),
            floor,
        });
    }

    let mut l = RoomLayout {
        width,
        depth,
        floors,
        doors,
        hearth_z: hearth_z(depth, &plan),
        units,
        books,
        pictures,
        stands,
        readme: readme.map(|entry| Readme {
            entry,
            pos: if sculpture {
                Vec3::new(HALL_README.x, 0.0, -HALL_README.y)
            } else {
                Vec3::new(0.0, 0.0, plinth_z(depth, &plan))
            },
        }),
        models,
        bays: if engine { engine_bays(width, depth) } else { Vec::new() },
        fixtures,
        ..common
    };
    if let (Some(stats), Some(heap), Some((z, _))) = (&stats, &heap, plan.pile) {
        heap.place(&mut l, stats, Vec3::new(0.0, 0.0, z), 0);
    }
    l
}

/// Lays out a round room. That of a repository that isn't small (`repo`:
/// what is known of its history, and the heap of its commits) has the heap
/// in the middle under spotlights, statues of its authors in a ring round
/// that, and doorways and bookcases round the wall. That of a folder with
/// many pictures, a rotunda, has the pictures round the wall where the
/// bookcases leave room and on a ring of stands inside it (see
/// [`ring_stands`]), as many on the one as on the other for the room they
/// have, and nothing in the middle but the README's plinth, if there is
/// one. In a repository's, the stands are only for the pictures the wall
/// has no room for. Where a large picture takes up several facets of the
/// wall, those become one, so the wall behind it is flat (in rooms of one
/// floor: the facets are the same on every floor).
///
/// A room with pictures whose wall is too little for them (and for the
/// books) grows upwards as well as outwards, three floors for every two
/// steps outwards, once it is large enough for the stairs (see [`TALL_MIN_R`]): the pictures the ground
/// floor has no room for hang along the galleries.
///
/// The doorways take up the far half of the wall, so the rooms behind them
/// stay clear of this room's parent, evenly spread about the point opposite
/// the entrance; the room is large enough for those rooms not to run into
/// each other. With more than [`DOORS_PER_FLOOR`] of them there are several
/// floors, as in other rooms: each has its doorways in the same places, the
/// galleries are a ring along the wall, and the stairs curve along it on
/// the entrance's left.
///
/// The root of the filesystem (`grand`) is a grand rotunda: see the module
/// docs. Nothing leads into it, so its doorways are all the way round the
/// wall, in [`GRAND_SLOTS`] places on each floor; where it has more than
/// two floors, stairs along the wall as in other round rooms take up one
/// of those places, the one nearest due south on the west side. Its
/// pictures hang on the wall alone, and it grows outwards only.
#[allow(clippy::too_many_arguments)]
fn round_room(
    common: RoomLayout,
    rooms: Vec<FsEntry>,
    groups: &[(Option<String>, Vec<FsEntry>)],
    pictures: &[(FsEntry, (u32, u32))],
    models: Vec<FsEntry>,
    readme: Option<FsEntry>,
    repo: Option<(&gitlog::Stats, &Heap)>,
    size: Option<gitlog::RepoSize>,
    grand: bool,
) -> RoomLayout {
    use std::f32::consts::{FRAC_PI_4, PI, TAU};
    // A grand rotunda: how many places for doorways there are round the
    // wall. Two floors of the fewer, if that will do; else two floors of
    // the more; else as many floors as it takes, with stairs along the wall
    // in one of the places.
    let grand_slots = grand.then(|| match rooms.len() {
        n if n <= 2 * GRAND_SLOTS[0] => GRAND_SLOTS[0],
        _ => GRAND_SLOTS[1],
    });
    // Doorways a floor holds, and how many floors there are of them.
    let (cap, door_floors) = match grand_slots {
        Some(slots) if rooms.len() <= 2 * slots => (slots, rooms.len().div_ceil(slots).max(1)),
        Some(slots) => (slots - 1, rooms.len().div_ceil(slots - 1)),
        None => (DOORS_PER_FLOOR, rooms.len().div_ceil(DOORS_PER_FLOOR).max(1)),
    };
    let per_floor = if door_floors > 1 { cap } else { rooms.len() };
    // An odd number of doorways has one in the middle, opposite the
    // entrance; the rest are on either side by turns, starting on the east.
    // (In a grand rotunda none is in the middle, whatever their number.)
    let centred = per_floor % 2 == 1 && !grand;
    let reach = if centred { (per_floor / 2) as f32 } else { per_floor as f32 / 2.0 - 0.5 };
    let spacing = match grand_slots {
        Some(slots) => TAU / slots as f32,
        None if reach > 0.0 => (FRAC_PI_2 / reach).min(FRAC_PI_4),
        None => FRAC_PI_4,
    };
    let slot_bearing = |i: usize| {
        let (steps, east) = if centred {
            (i.div_ceil(2) as f32, i % 2 == 1)
        } else {
            ((i / 2) as f32 + 0.5, i % 2 == 0)
        };
        if east { steps * spacing } else { -steps * spacing }
    };
    let mut bearings: Vec<f32> = (0..per_floor).map(slot_bearing).collect();
    bearings.sort_by(f32::total_cmp);

    let for_size = match size {
        // Room for the grand staircases between the galleries and the
        // fountain.
        None if grand && door_floors > 1 => GALLERY_W + GRAND_RUN + FOUNTAIN_AROUND + FOUNTAIN_R,
        None if grand => GRAND_MIN_R,
        None => GALLERY_MIN_R,
        Some(gitlog::RepoSize::Small | gitlog::RepoSize::Medium) => ROUND_MIN_R[0],
        Some(gitlog::RepoSize::Large) => ROUND_MIN_R[1],
        Some(gitlog::RepoSize::Massive) => ROUND_MIN_R[2],
    };
    let for_doors = if per_floor > 1 || grand {
        ROUND_SLOT_HALF / (spacing / 2.0).tan() - CORRIDOR_LEN + 0.1
    } else {
        0.0
    };
    // The dome rises no further than the room is wide, and has to clear
    // the pile.
    let for_dome = repo.map_or(0.0, |(_, heap)| heap.height + PILE_HEADROOM - room_height(door_floors));
    let for_pile = repo.map_or(0.0, |(_, heap)| heap.radius + ROUND_AROUND_PILE);
    let mut radius = for_size.max(for_pile).max(for_doors).max(for_dome);

    // The wall at a given radius, and the bookcases along it; the room
    // grows until those hold all its books and leave room for all its
    // pictures.
    let wall_depth = UnitKind::Wall.depth();
    let build = |radius: f32, floors: usize| {
        let mut round = Round {
            centre: Vec3::ZERO,
            radius,
            facets: Vec::new(),
            dome: if grand {
                GRAND_DOME * if floors > 1 { radius - GALLERY_W } else { radius }
            } else {
                (0.4 * radius).max(for_dome).min(radius)
            },
            stairs: (floors > if grand { 2 } else { 1 }).then(|| {
                let half = STAIR_HALF / (radius - STAIR_W / 2.0);
                // In the place the doorways leave free.
                let middle = if grand { spacing / 2.0 - PI } else { -3.0 * FRAC_PI_4 };
                (middle - half, middle + half)
            }),
            grand: None,
        };
        let door_half = (DOOR_FACET / 2.0 / radius).asin();
        let facet = 2.0 * (FACET_W / 2.0 / radius).asin();
        let mut from = -PI + door_half;
        for door in bearings.iter().copied().chain([PI]) {
            let to = door - door_half;
            // As many facets as fit between two doorways, all alike.
            let count = (((to - from) / facet) as usize).max(1);
            if to - from > 1e-3 {
                let step = (to - from) / count as f32;
                round.facets.extend((0..count).map(|i| Facet {
                    from: from + step * i as f32,
                    to: from + step * (i + 1) as f32,
                    door: false,
                }));
            }
            round.facets.push(Facet { from: to, to: door + door_half, door: true });
            from = door + door_half;
        }
        // The entrance is in the middle of the last facet.
        round.centre.z = -round.chord(round.facets.last().unwrap()).1;

        let clear = STAIR_CLEARANCE / radius;
        let stairs = round.stairs.map(|(low, high)| (low - clear, high + clear));
        let mut slots: Vec<(f32, Place, usize)> = round
            .facets
            .iter()
            .enumerate()
            .filter(|(_, f)| !f.door && round.chord(f).0 * 2.0 >= FACET_W - 1e-3)
            .filter(|(_, f)| !stairs.is_some_and(|(low, high)| f.to > low && f.from < high))
            .map(|(i, f)| (f.bearing(), round.facet_frame(f).compose(Place::new(Vec3::Z * (wall_depth / 2.0), 0)), i))
            .collect();
        // Fill the wall starting near the entrance and working round.
        slots.sort_by(|a, b| b.0.abs().total_cmp(&a.0.abs()).then(b.0.total_cmp(&a.0)));
        // The facet of each slot, where facets can be joined.
        let facets: Vec<Option<usize>> = slots.iter().map(|s| (floors == 1).then_some(s.2)).collect();
        // The ground floor first, then the galleries, floor by floor.
        let slots: Vec<_> = (0..floors)
            .flat_map(|floor| {
                let up = Vec3::Y * (floor as f32 * FLOOR_H);
                slots.iter().map(move |(_, p, _)| (UnitKind::Wall, Place { pos: p.pos + up, ..*p }))
            })
            .collect();
        (round, slots, facets)
    };
    // A room with pictures grows upwards as well, once it is large enough
    // for the stairs: by three floors for every two steps outwards (a
    // floor, a step, two floors, a step, and so on).
    let mut floors = door_floors;
    let top_floors = if pictures.is_empty() || grand { door_floors } else { door_floors.max(MAX_GROWN_FLOORS) };
    let mut step = 0;
    let (mut round, units, books, hung, plinths) = loop {
        let (round, mut slots, mut facets) = build(radius, floors);
        // The models' plinths stand against the wall, opposite the
        // entrance.
        let plinths = wall_plinths(&mut slots, Some(&mut facets), models.len(), 2.0 * radius);
        let hung = plinths.is_some().then(|| fill_slots(groups, &slots)).flatten().and_then(|(units, books, used)| {
            let mut free = slots[used..].to_vec();
            let mut facets = facets.get(used..).unwrap_or_default().to_vec();
            facets.resize(free.len(), None);
            let inside = repo.map_or(0.0, |(_, heap)| heap.radius + STATUE_RING + RING_FROM_STATUES);
            if !grand {
                free.extend(ring_stands(&round, inside).into_iter().map(|p| (UnitKind::Freestanding, p)));
            }
            Some((units, books, hang_pictures(pictures, &picture_tiers(&free, &facets, repo.is_none() && !grand))?))
        });
        if let (Some((units, books, hung)), Some(plinths)) = (hung, plinths) {
            break (round, units, books, hung, plinths);
        }
        let upwards = radius >= TALL_MIN_R && floors < top_floors;
        if upwards && ![1, 4].contains(&(step % 5)) {
            floors += 1;
        } else {
            radius += 1.5;
        }
        step += upwards as usize;
    };
    // The pictures. The facets one takes up on the wall become one facet,
    // which it hangs in the middle of.
    let stands = stands_of(&hung);
    let mut joined: Vec<(usize, usize)> = Vec::new();
    let pictures: Vec<Picture> = pictures
        .iter()
        .zip(&hung)
        .map(|(picture, spots)| {
            let (Some(first), Some(last)) = (spots[0].facet, spots[spots.len() - 1].facet) else {
                return flat_picture(picture, spots);
            };
            joined.push((first, last));
            let facet = Facet { from: round.facets[first].from, to: round.facets[last].to, door: false };
            Picture {
                entry: picture.0.clone(),
                place: round.facet_frame(&facet).compose(Place::new(Vec3::Y * PICTURE_Y, 0)),
                size: picture_size(picture.1, spots.len()),
            }
        })
        .collect();
    for (first, last) in joined {
        round.facets[first].to = round.facets[last].to;
        for f in &mut round.facets[first + 1..=last] {
            // Nothing is left of these.
            f.from = f.to;
        }
    }
    round.facets.retain(|f| f.to > f.from);
    let centre = round.centre;
    if let Some(slots) = grand_slots {
        // The columns: a whole number of them to each place for a doorway,
        // so the grand staircases come down between two of them, and are as
        // wide as the gap.
        let ring = round.atrium() + COLUMN_INSET;
        let columns = slots * ((TAU * ring / (slots as f32 * COLUMN_PITCH)).round() as usize).max(1);
        let gap = 2.0 * ring * (PI / columns as f32).sin() - 2.0 * COLUMN_HALF;
        round.grand = Some(Grand { columns: if floors > 1 { columns } else { 0 }, flight_w: (gap - 0.3).min(GRAND_FLIGHT_W) });
    }

    // All the doorway facets are alike: as far from the centre.
    let door_r = (radius * radius - DOOR_FACET * DOOR_FACET / 4.0).sqrt();
    let doors = rooms
        .into_iter()
        .enumerate()
        .map(|(i, entry)| {
            let (floor, slot) = (i / cap, i % cap);
            let bearing = slot_bearing(slot);
            let outward = bearing_dir(bearing);
            let point = centre + outward * door_r + Vec3::Y * (floor as f32 * FLOOR_H);
            Door {
                arched: gitlog::is_log_room(&entry.path),
                locked: lock_error(&entry.path),
                open: None,
                entry,
                wall: Wall::Round,
                point,
                outward,
                child_place: Place::turned(point + outward * CORRIDOR_LEN, -bearing),
                floor,
            }
        })
        .collect();

    // The README is in the ring of statues, on the side of the entrance;
    // with no pile to stand round, in the middle of the room, or in front
    // of the fountain that is there.
    let ring = repo.map_or(if grand { FOUNTAIN_PLINTH } else { 0.0 }, |(_, heap)| heap.radius + STATUE_RING);
    let mut l = RoomLayout {
        width: 2.0 * radius,
        depth: 2.0 * radius,
        floors,
        doors,
        units,
        books,
        pictures,
        stands,
        readme: readme.map(|entry| Readme { entry, pos: centre + Vec3::Z * ring }),
        models: models.into_iter().zip(plinths).map(|(entry, place)| Model { entry, place }).collect(),
        round: Some(round),
        ..common
    };
    let Some((stats, heap)) = repo else {
        return l;
    };
    let spots = match size {
        Some(gitlog::RepoSize::Massive) => 4,
        Some(gitlog::RepoSize::Large) => 3,
        _ => 2,
    };
    heap.place(&mut l, stats, centre, spots);

    // The statues: as many as fit in the ring (the place nearest the
    // entrance is left free, for the plinth and the view of the pile), the
    // authors of most commits nearest the entrance, on either side by
    // turns.
    let places = ((std::f32::consts::TAU * ring / STATUE_PITCH) as usize).saturating_sub(1);
    let count = stats.authors.len().min(places).min(MAX_STATUES);
    let most = stats.authors.first().map_or(1, |a| a.commits).max(1) as f32;
    for (rank, author) in stats.authors.iter().take(count).enumerate() {
        let (name, commits) = (&author.name, &author.commits);
        // A few statues stay on the side of the entrance.
        let step = (rank / 2 + 1) as f32 * std::f32::consts::TAU / (count + 1).max(8) as f32;
        let bearing = if rank % 2 == 0 { PI - step } else { PI + step };
        let pos = centre + bearing_dir(bearing) * ring;
        let plinth = 0.45 + 0.5 * ((*commits as f32).ln_1p() / most.ln_1p());
        // Facing away from the pile.
        let place = Place::turned(pos, PI - bearing);
        let commits_text = if *commits == 1 { "1 commit".into() } else { format!("{commits} commits") };
        l.captions.push(Caption {
            pos: pos + Vec3::Y * (plinth + STATUE_H + 0.3),
            text: format!("{name}\n{commits_text}"),
            style: LabelStyle::Plain,
        });
        l.statues.push(Statue { place, bot: author.bot, plinth });
    }
    l
}

/// Width of a statue's plinth, and height of the figure on it, to the top
/// of the hammer it holds up.
pub const STATUE_PLINTH: f32 = 0.7;
pub const STATUE_H: f32 = 2.0;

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
pub mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// A folder is a bookcase if it holds few files and no pictures, in
    /// itself and one level down, and a room otherwise; a bookcase's books
    /// are its own files and then its folders', each lot by name, and are
    /// read (their sizes known) though the rooms' never were.
    #[test]
    fn folders_are_told_into_rooms_and_bookcases() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("fv3d-classify-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let file = |p: &str, bytes: usize| {
            let path = root.join(p);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, vec![0u8; bytes]).unwrap();
        };
        file("shelf/b.txt", 2);
        file("shelf/A.txt", 1);
        file("shelf/.hidden", 9);
        file("shelf/sub/z.txt", 3);
        file("shelf/sub/y.txt", 4);
        file("shelf/Other/x.txt", 5);
        fs::create_dir_all(root.join("empty")).unwrap();
        file("deep/sub/deeper/a.txt", 1);
        file("picture/a.png", 1);
        file("picture-below/sub/a.jpg", 1);
        for i in 0..=SHELF_DIR_MAX_FILES {
            file(&format!("many/{i}"), 0);
            file(&format!("many-below/{}/{i}", i % 3), 0);
        }
        for i in 0..SHELF_DIR_MAX_FILES {
            file(&format!("just-enough/{}/{i}", i % 2), 0);
        }

        let always = HashSet::new();
        let told = |name: &str, always: &HashSet<PathBuf>| {
            let entries = fsread::list_dir(&root, false, always).unwrap();
            classify(entries.iter().find(|e| e.name == name).unwrap(), false, always)
        };
        for room in ["deep", "picture", "picture-below", "many", "many-below"] {
            assert!(matches!(told(room, &always), Child::Room(_)), "{room}");
        }
        let Child::Room(many) = told("many", &always) else { unreachable!() };
        assert_eq!(many.child_count, Some(SHELF_DIR_MAX_FILES + 1));
        let Child::Shelf(dir, books) = told("shelf", &always) else { panic!("shelf is a room") };
        assert_eq!(dir.child_count, Some(4));
        let names: Vec<&str> = books.iter().map(|b| b.name.as_str()).collect();
        assert_eq!(names, ["A.txt", "b.txt", "Other/x.txt", "sub/y.txt", "sub/z.txt"]);
        let sizes: Vec<u64> = books.iter().map(|b| b.size).collect();
        assert_eq!(sizes, [1, 2, 5, 4, 3]);
        assert!(books.iter().all(|b| b.kind == EntryKind::File && b.modified.is_some()));
        assert!(matches!(told("empty", &always), Child::Shelf(_, books) if books.is_empty()));
        assert!(matches!(told("just-enough", &always), Child::Shelf(_, books) if books.len() == SHELF_DIR_MAX_FILES));
        // A folder on the way to where we started is a room whatever is in
        // it, and so is the folder it is in.
        for forced in ["shelf", "shelf/sub"] {
            let always = HashSet::from([root.join(forced)]);
            assert!(matches!(told("shelf", &always), Child::Room(_)), "{forced}");
        }
        let _ = fs::remove_dir_all(&root);
    }

    fn overlaps(a: &Aabb, b: &Aabb) -> bool {
        let eps = 1e-3;
        (0..3).all(|i| a.min[i] < b.max[i] - eps && b.min[i] < a.max[i] - eps)
    }

    /// Room interior plus its walls, floor and ceiling (without the entrance
    /// corridor), built with `floors` floors.
    fn body(l: &RoomLayout, place: Place, floors: usize) -> Aabb {
        let h = l.width / 2.0 + WALL_T;
        place.aabb(
            Vec3::new(-h, -0.1, -l.depth - WALL_T),
            Vec3::new(h, room_height(floors) + 0.1, WALL_T),
        )
    }

    /// The entrance corridor including its side walls.
    fn corridor(place: Place) -> Aabb {
        let h = DOOR_W / 2.0 + WALL_T;
        place.aabb(Vec3::new(-h, 0.0, 0.0), Vec3::new(h, DOOR_H, CORRIDOR_LEN))
    }


    #[test]
    fn engine_bays_keep_clear() {
        for side_doors in 0..5 {
            for stairs in [false, true] {
                let side: Vec<f32> = (0..side_doors).map(side_z).collect();
                let depth = (side_doors as f32 * SIDE_SLOT + 2.0 * SIDE_MARGIN).max(8.0) + 3.0;
                let plan = DoorPlan {
                    entrance: true,
                    north: !stairs,
                    east_z: side.clone(),
                    west_z: side.clone(),
                    upper: vec![],
                    stairs,
                    hearth: false,
                    plinth: false,
                    pile: None,
                    engine: true,
                };
                let case = format!("{side_doors} doors, stairs {stairs}");
                let bays = engine_bays(MAX_ROOM_W, depth);
                assert!(!bays.is_empty(), "{case}: no bays");
                // No freestanding bookcases in their way.
                let slots = bookcase_slots(MAX_ROOM_W, depth, &plan);
                assert!(slots.iter().all(|(kind, _)| *kind == UnitKind::Wall), "{case}");
                let inner = MAX_ROOM_W / 2.0 - UnitKind::Wall.depth();
                for (i, bay) in bays.iter().enumerate() {
                    let (x, z) = (bay.pos.x, bay.pos.z);
                    // An aisle a person fits through along the walls' bookcases.
                    assert!(x.abs() + BAY_DEPTH / 2.0 < inner - 1.0, "{case}: bay at {x} by the wall");
                    assert!(z + BAY_PITCH / 2.0 <= -ENTRY_ZONE + 1e-3, "{case}: bay in the entrance");
                    assert!(z - BAY_PITCH / 2.0 >= -depth + ROW_END_ZONE - 1e-3, "{case}: bay at the far wall");
                    for d in &side {
                        let (d0, d1) = door_cut(*d);
                        assert!(z + BAY_PITCH / 2.0 <= d0 + 1e-3 || z - BAY_PITCH / 2.0 >= d1 - 1e-3, "{case}: bay in a crossing");
                    }
                    // Room to pass between the stairs and the racks.
                    assert!(x.abs() + BAY_DEPTH / 2.0 < MAX_ROOM_W / 2.0 - STAIR_W - 1.0, "{case}: bay by the stairs");
                    // An aisle down the middle, from the entrance on.
                    assert!(x.abs() - BAY_DEPTH / 2.0 > 1.0, "{case}: bay in the middle aisle");
                    // Nearest the entrance first, and no two in one place.
                    assert!(i == 0 || bays[i - 1].pos.z >= z, "{case}: out of order");
                    for other in &bays[..i] {
                        let apart = (other.pos - bay.pos).abs();
                        assert!(apart.x >= BAY_DEPTH - 1e-3 || apart.z >= BAY_PITCH - 1e-3, "{case}: bays overlap");
                    }
                }
            }
        }
    }

    #[test]
    fn place_inverse_and_compose() {
        let p = Place::new(Vec3::new(3.0, 0.0, -7.0), 3);
        let q = Place::new(Vec3::new(-1.0, 0.0, 2.5), 1);
        let v = Vec3::new(0.3, 1.0, -2.0);
        assert!(p.compose(p.inverse()).apply(v).abs_diff_eq(v, 1e-5));
        assert!(p.compose(q).apply(v).abs_diff_eq(p.apply(q.apply(v)), 1e-5));
        // Quarter turns must agree with Bevy's rotation convention.
        for k in 0..4 {
            let quat = Quat::from_rotation_y(k as f32 * FRAC_PI_2);
            assert!(Place::new(Vec3::ZERO, k).rotate(v).abs_diff_eq(quat * v, 1e-5));
        }
        // So must any other turn, and composing those must hold too.
        let r = Place::turned(Vec3::new(1.0, 2.0, -4.0), 0.7);
        let s = Place::turned(Vec3::new(-3.0, 0.0, 0.5), -2.1);
        assert!(r.rotate(v).abs_diff_eq(Quat::from_rotation_y(0.7) * v, 1e-5));
        assert!(r.transform().transform_point(v).abs_diff_eq(r.apply(v), 1e-5));
        assert!(r.to_local(r.apply(v)).abs_diff_eq(v, 1e-5));
        assert!(r.compose(r.inverse()).apply(v).abs_diff_eq(v, 1e-5));
        assert!(r.compose(s).apply(v).abs_diff_eq(r.apply(s.apply(v)), 1e-5));
        assert!(p.compose(r).inverse().apply(p.apply(r.apply(v))).abs_diff_eq(v, 1e-4));
        assert!(p.is_square() && !r.is_square());
    }

    /// The streaming world relies on a room, its parent and its children
    /// never overlapping (the room and its parent with all their floors, the
    /// children with their ground floor only). Check that on real
    /// (read-only) directories.
    #[test]
    fn room_parent_and_children_do_not_overlap() {
        let mut dirs: Vec<PathBuf> = vec!["/usr".into(), "/usr/share".into(), "/etc".into()];
        dirs.extend(std::env::current_dir().unwrap().ancestors().map(Path::to_path_buf));
        let always = HashSet::new();
        for dir in dirs.iter().filter(|d| d.is_dir()) {
            let room = compute(dir, false, &always);
            // Round rooms, and the rooms about them, are another matter
            // (see `round_rooms_keep_their_doorways_apart`).
            // and so are sculpture halls, which are as wide as round rooms.
            let odd = |l: &RoomLayout| l.round.is_some() || l.pending || l.sculpture;
            if odd(&room) {
                continue;
            }
            // (name, body, corridor, index of the room the corridor connects to)
            let mut rooms = vec![(dir.clone(), body(&room, Place::IDENTITY, room.floors), None)];
            for d in &room.doors {
                let child = compute(&d.entry.path, false, &always);
                if odd(&child) {
                    continue;
                }
                rooms.push((
                    d.entry.path.clone(),
                    body(&child, d.child_place, 1),
                    Some((corridor(d.child_place), 0)),
                ));
            }
            if let Some(parent) = dir.parent() {
                let pl = compute(parent, false, &always);
                if let Some(d) = pl.door_to(dir).filter(|_| !odd(&pl)) {
                    let place = d.child_place.inverse();
                    let idx = rooms.len();
                    rooms.push((parent.to_path_buf(), body(&pl, place, pl.floors), None));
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

    /// The machines of the halls of machinery (those of this machine that
    /// can be read) stand inside their room, clear of its bookcases, of
    /// the doorways and of the way in, and the files they stand for are
    /// not books as well.
    #[test]
    fn fixtures_keep_clear_of_bookcases_and_doorways() {
        for dir in ["/dev", "/boot", "/sys"].map(Path::new) {
            if plant::Hall::of(dir).is_none() || fsread::read_dir(dir).is_err() {
                continue;
            }
            let l = compute(dir, false, &HashSet::new());
            assert!(!l.fixtures.is_empty() || dir != Path::new("/sys"), "{dir:?} has no boiler");
            let units: Vec<Aabb> = l.units.iter().map(unit_box).collect();
            for f in &l.fixtures {
                let half = f.kind.half();
                let b = f.place.aabb(Vec3::new(-half.x, 0.0, -half.z), half);
                assert!(b.min.x > -l.width / 2.0 && b.max.x < l.width / 2.0, "{dir:?}: {b:?}");
                assert!(b.min.z > -l.depth && b.max.z < -DOOR_W, "{dir:?}: {b:?}");
                assert!(units.iter().all(|u| !overlaps(u, &b)), "{dir:?}: {b:?} in a bookcase");
                // A metre of floor in front of every doorway on its floor.
                for door in l.doors.iter().filter(|d| d.floor == 0) {
                    let reach = Vec3::new(DOOR_W / 2.0, 0.0, DOOR_W / 2.0);
                    let way = door.point - door.outward * 0.5;
                    let way = Aabb { min: way - reach, max: way + reach + Vec3::Y * DOOR_H };
                    assert!(!overlaps(&way, &b), "{dir:?}: {b:?} at the doorway of {}", door.entry.name);
                }
                if let Some(entry) = &f.entry {
                    assert!(l.books.iter().all(|book| book.entry.path != entry.path), "{dir:?}: {}", entry.name);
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
            if l.round.is_some() || l.pending {
                continue;
            }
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
            // The stairwell and a 1 m aisle around it on the ground floor.
            if l.has_stairs() {
                let (z0, z1) = stairwell_z();
                approaches.push(Aabb {
                    min: Vec3::new(-hw, 0.0, z0 - 1.0),
                    max: Vec3::new(l.stair_x().1 + STAIR_RAIL_T + 1.0, DOOR_H, z1 + 1.0),
                });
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
                    .any(|book| book.place.pos.cmpge(b.min).all() && book.place.pos.cmple(b.max).all());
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
                let c = book.place.pos;
                assert!(
                    boxes.iter().any(|b| c.cmpge(b.min).all() && c.cmple(b.max).all()),
                    "{dir:?}: book {:?} is not in a bookcase",
                    book.entry.name
                );
            }
        }
    }

    /// What the walls of the ground floor can't hold stands in two rows down
    /// the length of the room, broken where doorways face each other, and
    /// then against the walls of the galleries, on their floors.
    #[test]
    fn rows_run_down_the_room_and_galleries_have_bookcases() {
        for (files, rooms) in [(120, 0), (120, 5), (300, 20)] {
            let root = std::env::temp_dir().join(format!("fv3d-rows-{files}-{rooms}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            for i in 0..files {
                // Each in a folder that becomes a bookcase.
                std::fs::create_dir_all(root.join(format!("s{i:04}"))).unwrap();
                std::fs::write(root.join(format!("s{i:04}/f.txt")), "x").unwrap();
            }
            for i in 0..rooms {
                std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
            }
            let l = compute(&root, false, &HashSet::new());
            std::fs::remove_dir_all(&root).unwrap();
            let case = format!("{files} bookcases, {rooms} rooms");
            assert_eq!(l.units.len(), files, "{case}");
            assert_eq!(l.books.len(), files, "{case}");
            let hw = l.width / 2.0;

            let rows: Vec<Aabb> =
                l.units.iter().filter(|u| u.kind == UnitKind::Freestanding).map(unit_box).collect();
            assert!(!rows.is_empty(), "{case}: no rows");
            let mut xs: Vec<f32> = rows.iter().map(|b| b.center().x).collect();
            xs.sort_by(f32::total_cmp);
            xs.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
            assert!(xs.len() <= 2 && (xs.len() < 2 || (xs[0] + xs[1]).abs() < 1e-3), "{case}: rows at {xs:?}");
            for b in &rows {
                // Lengthwise, on the ground, with aisles to walk along.
                assert!(b.max.z - b.min.z > b.max.x - b.min.x && b.min.y == 0.0, "{case}");
                assert!(b.min.x.abs().min(b.max.x.abs()) > 0.9, "{case}: no middle aisle");
                assert!(hw - UnitKind::Wall.depth() - b.min.x.abs().max(b.max.x.abs()) > 1.5, "{case}: no side aisle");
                // Doorways that face each other have a clear way between them.
                for d in l.doors.iter().filter(|d| d.wall != Wall::North) {
                    assert!(
                        b.min.z >= d.point.z + DOOR_W / 2.0 || b.max.z <= d.point.z - DOOR_W / 2.0,
                        "{case}: row across the way to {:?}",
                        d.entry.name
                    );
                }
            }

            let upper: Vec<&Unit> = l.units.iter().filter(|u| u.floor() > 0).collect();
            assert_eq!(upper.is_empty(), l.floors == 1, "{case}");
            let rects = l.gallery_rects();
            for u in upper {
                assert_eq!(u.kind, UnitKind::Wall);
                assert!(u.floor() < l.floors && u.place.pos.y == u.floor() as f32 * FLOOR_H, "{case}");
                let b = unit_box(u);
                let (lo, hi) = (b.min.xz(), b.max.xz());
                // On the gallery's floor, against a wall, off the stairs.
                let eps = 1e-3;
                for p in [lo, hi, Vec2::new(lo.x, hi.y), Vec2::new(hi.x, lo.y)] {
                    assert!(
                        rects.iter().any(|(a, z)| p.cmpge(*a - eps).all() && p.cmple(*z + eps).all()),
                        "{case}: bookcase off the gallery at {p}"
                    );
                }
                let at_wall = hw - lo.x.abs().max(hi.x.abs()) < eps || -lo.y < eps || hi.y + l.depth < eps
                    || lo.y + l.depth < eps || hi.y.abs() < eps;
                assert!(at_wall, "{case}: gallery bookcase not at a wall");
                for d in l.doors.iter().filter(|d| d.floor == u.floor()) {
                    let side = Vec3::Z * (DOOR_W / 2.0);
                    let (p, q) = (d.point + side, d.point - side - d.outward + Vec3::Y * DOOR_H);
                    assert!(!overlaps(&b, &Aabb { min: p.min(q), max: p.max(q) }), "{case}: doorway blocked");
                }
            }
            // Every book is on its bookcase's floor.
            let boxes: Vec<(usize, Aabb)> = l.units.iter().map(|u| (u.floor(), unit_box(u))).collect();
            for book in &l.books {
                let c = book.place.pos;
                assert!(
                    boxes.iter().any(|(f, b)| *f == book.floor() && c.cmpge(b.min).all() && c.cmple(b.max).all()),
                    "{case}: book {:?} is not in a bookcase",
                    book.entry.name
                );
            }
        }
    }

    /// A home directory's fireplace always finds room on the east wall,
    /// clear of the doorways, with no bookcase on it or right in front of it.
    #[test]
    fn fireplace_keeps_clear_of_doorways_and_bookcases() {
        let users = if cfg!(windows) {
            r"C:\Users"
        } else if cfg!(target_os = "macos") {
            "/Users"
        } else {
            "/home"
        };
        let users = Path::new(users);
        assert!(has_hearth(&users.join("someone")));
        assert!(!has_hearth(users) && !has_hearth(&users.join("a").join("b")));
        for east_doors in 0..4 {
            for stairs in [false, true] {
                for longer in 0..4 {
                    let east_z: Vec<f32> = (0..east_doors).map(side_z).collect();
                    let min_depth = (east_doors as f32 * SIDE_SLOT + 2.0 * SIDE_MARGIN).max(8.0);
                    let depth = min_depth + longer as f32 * 2.7;
                    let width = if stairs { MAX_ROOM_W } else { MIN_ROOM_W };
                    let plan = DoorPlan {
                        entrance: true,
                        north: !stairs,
                        west_z: east_z.clone(),
                        upper: if stairs { vec![(east_z.clone(), east_z.clone())] } else { vec![] },
                        east_z,
                        stairs,
                        hearth: true,
                        plinth: false,
                        pile: None,
                        engine: false,
                    };
                    let case = format!("{east_doors} doors, stairs {stairs}, depth {depth}");
                    let hz = hearth_z(depth, &plan).unwrap_or_else(|| panic!("{case}: no fireplace"));
                    let hw = width / 2.0;
                    let (h0, h1) = (hz - HEARTH_CUT, hz + HEARTH_CUT);
                    assert!(h0 > -depth && h1 < 0.0, "{case}: fireplace off the wall");
                    for z in &plan.east_z {
                        let (d0, d1) = door_cut(*z);
                        assert!(h1 <= d0 || h0 >= d1, "{case}: fireplace in a doorway");
                    }
                    // The fireplace and 1 m of floor in front of it.
                    let reach = HEARTH_D + HEARTH_STONE + 1.0;
                    let zone = Aabb {
                        min: Vec3::new(hw - reach, 0.0, h0),
                        max: Vec3::new(hw, ROOM_H, h1),
                    };
                    for (kind, place) in bookcase_slots(width, depth, &plan) {
                        let u = Unit { kind, place, label: None };
                        assert!(!overlaps(&unit_box(&u), &zone), "{case}: bookcase at fireplace");
                    }
                }
            }
        }
    }

    /// Builds a throwaway folder with `n` subfolders that each become a room
    /// (they contain nested folders).
    fn folder_with_rooms(n: usize) -> PathBuf {
        let root = std::env::temp_dir().join(format!("fv3d-floors-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for i in 0..n {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        root
    }

    #[test]
    fn many_subfolders_are_stacked_into_floors() {
        let root = folder_with_rooms(20);
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();

        assert_eq!(l.floors, 3);
        assert_eq!(l.doors.len(), 20);
        for floor in 0..l.floors {
            let n = l.doors.iter().filter(|d| d.floor == floor).count();
            assert!(n <= DOORS_PER_FLOOR, "floor {floor} has {n} doorways");
        }

        let surfaces = l.surfaces_local(l.floors);
        let heights = |p: Vec2| -> Vec<f32> {
            surfaces.iter().filter_map(|s| s.height_at(p)).collect()
        };
        let has_height = |p: Vec2, y: f32| heights(p).iter().any(|h| (h - y).abs() < 1e-3);

        // Every doorway can be walked up to on its own floor, and child
        // rooms sit at the height of their floor.
        for d in &l.doors {
            let y = d.floor as f32 * FLOOR_H;
            assert!((d.point.y - y).abs() < 1e-4 && (d.child_place.pos.y - y).abs() < 1e-4);
            let approach = d.point - d.outward * (GALLERY_W / 2.0);
            assert!(has_height(approach.xz(), y), "no floor in front of {:?}", d.entry.name);
        }

        // Each flight joins its floor's gallery at the bottom and the next
        // floor's gallery at the top.
        let stairs = l.stairs(l.floors);
        assert_eq!(stairs.len(), l.floors - 1);
        for s in &stairs {
            let x = (s.x0 + s.x1) / 2.0;
            let (y0, y1) = (s.from_floor as f32 * FLOOR_H, (s.from_floor + 1) as f32 * FLOOR_H);
            let (low, high) = (s.low_z, 2.0 * STAIR_CENTER_Z - s.low_z);
            let out = s.low_end() * 0.5;
            assert!(has_height(Vec2::new(x, low), y0));
            assert!(has_height(Vec2::new(x, high), y1));
            assert!(has_height(Vec2::new(x, low + out), y0));
            assert!(has_height(Vec2::new(x, high - out), y1));
        }

        // The stairwell lies in the west gallery, between the second and
        // third west doorways (counted from the entrance) of every floor,
        // clear of the space in front of them.
        let (z0, z1) = stairwell_z();
        for floor in 0..l.floors {
            let mut west: Vec<f32> = l
                .doors
                .iter()
                .filter(|d| d.floor == floor && d.wall == Wall::West)
                .map(|d| d.point.z)
                .collect();
            west.sort_by(|a, b| b.total_cmp(a));
            if west.len() >= 3 {
                assert!(west[1] - DOOR_W / 2.0 > z1 + 0.5, "floor {floor}: stairs too near door 2");
                assert!(west[2] + DOOR_W / 2.0 < z0 - 0.5, "floor {floor}: stairs too near door 3");
            }
        }
        // No gallery floor reaches over the stairs: halfway along a flight
        // there is only ground and stairs, never a floor level.
        let (x0, x1) = l.stair_x();
        let p = Vec2::new((x0 + x1) / 2.0, STAIR_CENTER_Z + STAIR_HALF / 2.0);
        for h in heights(p) {
            let k = h / FLOOR_H;
            assert!(h == 0.0 || (k - k.round()).abs() > 0.1, "floor at {h} over the stairs");
        }

        // The gallery passes beside the stairs on every upper floor, so it
        // can be walked all the way round.
        let beside = Vec2::new((x1 + STAIR_RAIL_T - l.atrium_half()) / 2.0, STAIR_CENTER_Z);
        assert!(-l.atrium_half() - (x1 + STAIR_RAIL_T) > 1.2, "gallery too narrow beside the stairs");
        for k in 1..l.floors {
            assert!(has_height(beside, k as f32 * FLOOR_H), "floor {k}: no gallery beside the stairs");
        }

        // The centre is open above the ground floor.
        let centre = Vec2::new(0.0, -l.depth / 2.0);
        assert_eq!(heights(centre), vec![0.0]);
        assert!(l.atrium_half() > 1.0);
    }

    #[test]
    fn few_subfolders_keep_one_floor() {
        let root = folder_with_rooms(DOORS_PER_FLOOR);
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(l.floors, 1);
        assert!(!l.has_stairs());
        assert!(l.doors.iter().any(|d| d.wall == Wall::North));
    }

    /// A room's README.md is taken off the shelves and put on a plinth on
    /// the room's centre line, level with the first side doorways or (with
    /// none) halfway down the room, clear of the bookcases.
    #[test]
    fn readme_lies_on_a_plinth_clear_of_bookcases() {
        for (files, rooms) in [(0, 0), (40, 0), (400, 1), (1500, 0), (0, 3), (400, 5), (1500, 12)] {
            let root =
                std::env::temp_dir().join(format!("fv3d-readme-{files}-{rooms}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join("README.md"), "# hello\n").unwrap();
            for i in 0..files {
                std::fs::write(root.join(format!("f{i:04}.txt")), "x").unwrap();
            }
            for i in 0..rooms {
                std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
            }
            let l = compute(&root, false, &HashSet::new());
            std::fs::remove_dir_all(&root).unwrap();

            let readme = l.readme.as_ref().expect("no plinth");
            assert_eq!(readme.entry.name, "README.md");
            // A single subfolder's doorway is in the far wall, not a side one.
            let z = if rooms > 1 { side_z(0) } else { -l.depth / 2.0 };
            assert_eq!(readme.pos, Vec3::new(0.0, 0.0, z));
            assert!(rooms < 2 || l.doors.iter().any(|d| d.wall != Wall::North && d.point.z == z));
            assert_eq!(l.books.len(), files);
            assert!(l.books.iter().all(|b| b.entry.name != "README.md"));
            // Room to walk all the way round it.
            let half = Vec3::new(PLINTH_HALF.x + 0.65, 0.0, PLINTH_HALF.y + 0.65);
            let around = Aabb {
                min: readme.pos - half,
                max: readme.pos + half + Vec3::Y * PLINTH_H,
            };
            // Nothing stands between it and the entrance either: the rows
            // of bookcases run along either side of the way to it.
            let view = Vec3::new(PLINTH_HALF.x + 0.3, 0.0, 0.0);
            let in_front = Aabb {
                min: readme.pos - view,
                max: Vec3::new(view.x, ROOM_H, -UnitKind::Wall.depth()),
            };
            for (i, u) in l.units.iter().enumerate() {
                assert!(!overlaps(&unit_box(u), &around), "{files} files, {rooms} rooms: bookcase {i} crowds the plinth");
                assert!(!overlaps(&unit_box(u), &in_front), "{files} files, {rooms} rooms: bookcase {i} hides the plinth");
            }
        }
        let root = std::env::temp_dir().join(format!("fv3d-noreadme-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("notes.md"), "x").unwrap();
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(l.readme.is_none());
    }

    /// The room of a throwaway repository with `commits` commits (as far as
    /// the layout can tell: git is not asked) by `authors` authors, a
    /// README, `files` files and `rooms` subfolders that each become a
    /// room. `None` where there is no git, and so no such rooms.
    pub fn repo_room(commits: usize, authors: usize, files: usize, rooms: usize) -> Option<RoomLayout> {
        let name = format!("fv3d-repo-{commits}-{authors}-{files}-{rooms}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("README.md"), "# hello\n").unwrap();
        for i in 0..files {
            std::fs::write(root.join(format!("f{i:04}.txt")), "x").unwrap();
        }
        for i in 0..rooms {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let l = gitlog::door(&root).map(|_| {
            gitlog::set_stats(&root, gitlog::fake_stats(commits, authors));
            compute(&root, false, &HashSet::new())
        });
        std::fs::remove_dir_all(&root).unwrap();
        l
    }

    /// A throwaway folder with `images` images of various shapes, `files`
    /// other files and `rooms` subfolders that each become a room, laid
    /// out.
    fn gallery(images: usize, files: usize, rooms: usize) -> RoomLayout {
        let name = format!("fv3d-gallery-{images}-{files}-{rooms}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..images {
            let (w, h) = [(64, 48), (300, 500), (1200, 300), (16, 16), (900, 800)][i % 5];
            image::RgbaImage::new(w, h).save(root.join(format!("p{i:03}.png"))).unwrap();
        }
        for i in 0..files {
            std::fs::write(root.join(format!("f{i:04}.txt")), "x").unwrap();
        }
        for i in 0..rooms {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        l
    }

    /// Images are pictures, not books: each in a place of its own, the
    /// shape of its image, on a wall where a wall bookcase could stand and
    /// none does, or on a face of a stand that is clear of everything
    /// else. More than `ROTUNDA_PICTURES` of them make the room round,
    /// with a ring of stands that can be walked through.
    #[test]
    fn images_hang_where_bookcases_leave_room() {
        for (images, files, rooms) in [
            (1, 0, 0),
            (3, 40, 2),
            (20, 0, 0),
            (20, 1500, 3),
            (12, 1700, 0),
            (21, 0, 0),
            (21, 600, 5),
            (40, 1500, 12),
            (100, 0, 0),
            (100, 300, 20),
            (7, 900, 20),
        ] {
            let case = format!("{images} images, {files} files, {rooms} rooms");
            let l = gallery(images, files, rooms);
            assert_eq!(l.pictures.len(), images, "{case}");
            assert_eq!(l.books.len(), files, "{case}");
            assert!(l.books.iter().all(|b| !fsread::is_image(&b.entry.name)), "{case}");
            assert_eq!(l.round.is_some(), images > ROTUNDA_PICTURES, "{case}");
            assert!(l.pile.is_none() && l.statues.is_empty(), "{case}");
            assert_eq!(l.doors.len(), rooms, "{case}");
            let back = UnitKind::Wall.depth() / 2.0;
            let mut on_stands = 0;
            for (i, p) in l.pictures.iter().enumerate() {
                assert!(p.floor() < l.floors, "{case}");
                let widest = MAX_SPAN as f32 * UNIT_W - PICTURE_MARGIN;
                assert!(p.size.x <= widest + 1e-4 && p.size.y <= PICTURE_MAX_H + 1e-4, "{case}: {}", p.size);
                assert!(p.size.min_element() > 0.05, "{case}: {}", p.size);
                // With its frame, as wide as so many bookcases.
                let wide = p.size.x + 2.0 * PICTURE_FRAME;
                assert!(wide < MAX_SPAN as f32 * UNIT_W, "{case}");
                for q in &l.pictures[..i] {
                    // Side by side they don't touch; else they are well
                    // apart, or on the two faces of a stand.
                    let there = p.place.to_local(q.place.pos);
                    let (facing, apart) = (q.place.rotate(Vec3::Z).dot(p.place.rotate(Vec3::Z)), there.length());
                    if facing > 0.999 && there.z.abs() < 1e-3 && there.y.abs() < 1e-3 {
                        assert!(there.x.abs() > (p.size.x + q.size.x) / 2.0 + 2.0 * PICTURE_FRAME, "{case}: pictures overlap");
                    } else {
                        assert!(apart > 0.6 || (facing < -0.99 && apart > STAND_T - 1e-3), "{case}: pictures overlap");
                    }
                }
                // On stands: on their faces, looking away from them, and
                // not reaching past them.
                let behind = Place { pos: p.place.apply(Vec3::new(0.0, -PICTURE_Y, -STAND_T / 2.0)), ..p.place };
                let under: Vec<f32> = l
                    .stands
                    .iter()
                    .map(|s| behind.to_local(s.pos))
                    .filter(|at| at.z.abs() < 1e-3 && at.y.abs() < 1e-3 && at.x.abs() < MAX_SPAN as f32 * UNIT_W / 2.0)
                    .map(|at| at.x)
                    .collect();
                if !under.is_empty() {
                    let reach = |side: f32| under.iter().map(|x| x * side).fold(f32::MIN, f32::max) + STAND_W / 2.0;
                    assert!(reach(1.0) >= wide / 2.0 && reach(-1.0) >= wide / 2.0, "{case}: picture wider than its stands");
                    on_stands += 1;
                    continue;
                }
                // Else on the wall. Where a bookcase's middle would be, in
                // front of it:
                let slot = p.place.apply(Vec3::new(0.0, -PICTURE_Y, back));
                assert!((slot.y - p.floor() as f32 * FLOOR_H).abs() < 1e-3, "{case}");
                for u in l.units.iter().filter(|u| u.kind == UnitKind::Wall) {
                    assert!(u.place.pos.distance(slot) > wide / 2.0 + UNIT_W / 2.0 - 0.1, "{case}: picture behind a bookcase");
                }
                // facing into the room,
                let inside = p.place.apply(Vec3::Z * 0.5);
                let outside = p.place.apply(Vec3::Z * -0.05);
                let feet = |v: Vec3| Vec3::new(v.x, p.floor() as f32 * FLOOR_H, v.z);
                assert!(l.contains(feet(inside), l.floors), "{case}");
                match &l.round {
                    Some(r) => assert!((outside - r.centre).xz().length() > r.radius - 1.0, "{case}"),
                    None => assert!(!l.contains(feet(outside), l.floors), "{case}"),
                }
                // and clear of the doorways.
                for d in l.doors.iter().filter(|d| d.floor == p.floor()) {
                    assert!((d.point - feet(p.place.pos)).length() > DOOR_W / 2.0 + wide / 2.0, "{case}");
                }
            }
            // No more stands than their pictures need, at most one picture
            // on either face, and each clear of the bookcases and of the
            // other stands.
            assert!(l.stands.len() <= MAX_SPAN * on_stands && on_stands <= 2 * l.stands.len(), "{case}");
            for (i, s) in l.stands.iter().enumerate() {
                assert!(s.pos.y == 0.0 && l.contains(s.pos, l.floors), "{case}");
                for u in &l.units {
                    assert!(u.place.pos.distance(s.pos) > UNIT_W - 0.01, "{case}: stand in a bookcase");
                }
                for o in &l.stands[..i] {
                    assert!(o.pos.distance(s.pos) > STAND_W - 1e-3, "{case}: stands overlap");
                }
            }
            match &l.round {
                // A rotunda's stands are a ring with an aisle outside it
                // and room in the middle, open straight ahead of the
                // entrance, and has pictures on both of its faces.
                Some(r) => {
                    assert!(!l.stands.is_empty(), "{case}");
                    let mut faces = [0, 0];
                    for s in &l.stands {
                        let off = (s.pos - r.centre).xz();
                        let ring = r.radius - RING_AISLE;
                        assert!(off.length() < r.radius - 3.0, "{case}: too little room round the stands");
                        assert!(off.length() > ring - 1e-3 && off.length() < ring.hypot(RING_RUN as f32 * STAND_W / 2.0), "{case}");
                        assert!(ring > 2.0, "{case}");
                        assert!(off.x.abs() > DOOR_W / 2.0 - 0.3 || off.y < 0.0, "{case}: stand in the way in");
                    }
                    for p in &l.pictures {
                        let off = p.place.pos - r.centre;
                        if off.xz().length() < r.radius - 2.0 {
                            faces[(p.place.rotate(Vec3::Z).dot(off) > 0.0) as usize] += 1;
                        }
                    }
                    assert!(faces[0] > 0 && faces[1] > 0, "{case}: {faces:?}");
                }
                // Elsewhere stands are only for what the walls can't hold
                // with room to spare.
                None => assert!(l.stands.is_empty() || files > 1000 || images > 10, "{case}"),
            }
        }
        // A wide image, a tall one, an icon and a large one, with room
        // to spare: the large ones take up more than a bookcase would.
        let l = gallery(5, 0, 0);
        let size = |name: &str| l.pictures.iter().find(|p| p.entry.name == name).unwrap().size;
        let shape = |name: &str| size(name).x / size(name).y;
        assert!((shape("p000.png") - 64.0 / 48.0).abs() < 1e-3 && size("p000.png").x < 0.6);
        assert!((shape("p001.png") - 0.6).abs() < 1e-3 && size("p001.png").y < PICTURE_MAX_H);
        assert!((shape("p002.png") - 4.0).abs() < 1e-3 && size("p002.png").x > UNIT_W);
        assert!(size("p003.png").x < 0.5 && size("p003.png").x == size("p003.png").y);
        assert!((size("p004.png").y - PICTURE_MAX_H).abs() < 1e-3 && size("p004.png").x > UNIT_W);
        // A rotunda with many pictures has floors, not just a long wall:
        // the stairs keep clear of the entrance and of the pictures.
        let l = gallery(100, 0, 0);
        let round = l.round.as_ref().unwrap();
        assert!(l.floors > 1 && l.floors <= MAX_GROWN_FLOORS && round.radius >= TALL_MIN_R, "{} floors", l.floors);
        let (low, high) = round.stairs.unwrap();
        assert!(low > -std::f32::consts::PI + 0.1 && high < -std::f32::consts::FRAC_PI_2);
        assert!(l.pictures.iter().any(|p| p.floor() > 0));
        for p in &l.pictures {
            let off = p.place.pos - round.centre;
            let bearing = off.x.atan2(-off.z);
            let on_wall = off.xz().length() > round.radius - 1.0;
            assert!(!on_wall || bearing < low || bearing > high, "picture in the stairwell");
        }
        assert_eq!(gallery(25, 0, 0).floors, 1);
        // In a rotunda too, where the wall is flat behind them.
        let l = gallery(25, 0, 0);
        let round = l.round.as_ref().unwrap();
        let wide: Vec<_> = l.pictures.iter().filter(|p| p.size.x > UNIT_W).collect();
        assert!(wide.len() >= 5, "{} wide pictures", wide.len());
        for p in wide {
            let on_wall = round.facets.iter().any(|f| {
                let at = round.facet_frame(f).to_local(p.place.pos);
                at.z.abs() < 1e-3 && at.x.abs() + p.size.x / 2.0 + PICTURE_FRAME < round.chord(f).0
            });
            let off = (p.place.pos - round.centre).xz().length();
            assert!(on_wall || off < round.radius - 1.0, "wide picture across a bend of the wall");
        }

        // Where the bookcases leave the walls too little room, the rest
        // are on stands where freestanding bookcases could be, then on
        // the walls of the galleries.
        let entry = gallery(1, 0, 0).pictures[0].entry.clone();
        let small = (entry.clone(), (64, 48));
        let at = |x: f32, y: f32| Place::new(Vec3::new(x, y, 0.0), 0);
        let free = [
            (UnitKind::Wall, at(0.0, 0.0)),
            (UnitKind::Freestanding, at(2.0, 0.0)),
            (UnitKind::Wall, at(4.0, FLOOR_H)),
            (UnitKind::Wall, at(6.0, 0.0)),
            (UnitKind::Freestanding, at(8.0, 0.0)),
        ];
        let tiers = picture_tiers(&free, &[], false);
        for (n, on_stands, stands, upstairs) in [(1, 0, 0, 0), (2, 0, 0, 0), (3, 1, 1, 0), (5, 3, 2, 0), (6, 4, 2, 0), (7, 4, 2, 1)] {
            let pictures = vec![small.clone(); n];
            let hung = hang_pictures(&pictures, &tiers).unwrap();
            assert_eq!(hung.len(), n);
            assert!(hung.iter().all(|spots| spots.len() == 1));
            assert_eq!(hung.iter().filter(|spots| spots[0].stand.is_some()).count(), on_stands, "{n}");
            assert_eq!(stands_of(&hung).len(), stands, "{n}");
            assert_eq!(hung.iter().filter(|spots| flat_picture(&small, spots).floor() == 1).count(), upstairs, "{n}");
        }
        assert!(hang_pictures(&vec![small; 8], &tiers).is_none());

        // Large pictures take up what is free beside them, in the middle
        // of it, but leave each other room; there is room for each to
        // have two bookcases' worth.
        let large = (entry, (3000, 1000));
        assert_eq!(wanted_span(large.1), 3);
        let row = |n: usize| -> Vec<_> { (0..n).map(|i| (UnitKind::Wall, at(i as f32 * UNIT_W, 0.0))).collect() };
        let hang = |slots: usize, n: usize| {
            let pictures = vec![large.clone(); n];
            hang_pictures(&pictures, &picture_tiers(&row(slots), &[], false))
                .map(|hung| hung.iter().map(|spots| flat_picture(&large, spots)).collect::<Vec<_>>())
        };
        let one = &hang(3, 1).unwrap()[0];
        assert!((one.place.pos.x - UNIT_W).abs() < 1e-4 && (one.size.x - (3.0 * UNIT_W - PICTURE_MARGIN)).abs() < 1e-4);
        let two = hang(4, 2).unwrap();
        assert!(two.iter().all(|p| (p.size.x - (2.0 * UNIT_W - PICTURE_MARGIN)).abs() < 1e-4));
        assert!((two[0].place.pos.x - 0.5 * UNIT_W).abs() < 1e-4 && (two[1].place.pos.x - 2.5 * UNIT_W).abs() < 1e-4);
        assert!(hang(3, 2).is_none());
        // Not across a gap in the wall.
        let mut apart = row(2);
        apart[1].1.pos.x += 0.5;
        let hung = hang_pictures(std::slice::from_ref(&large), &picture_tiers(&apart, &[], false)).unwrap();
        assert_eq!(hung[0].len(), 1);
    }

    /// A file that is an image by its name alone stays a book, and a
    /// small folder with an image in it is a room, not a bookcase.
    #[test]
    fn only_real_images_hang_and_their_folders_are_rooms() {
        let root = std::env::temp_dir().join(format!("fv3d-fakes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("icons")).unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        std::fs::write(root.join("fake.png"), "not an image").unwrap();
        std::fs::write(root.join("notes/a.txt"), "x").unwrap();
        image::RgbaImage::new(8, 8).save(root.join("icons/a.png")).unwrap();
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert!(l.pictures.is_empty());
        assert!(l.books.iter().any(|b| b.entry.name == "fake.png"));
        assert_eq!(l.doors.iter().map(|d| d.entry.name.as_str()).collect::<Vec<_>>(), ["icons"]);
        assert_eq!(l.shelf_dirs, 1);
    }

    /// Videos are tapes lying flat among the books, stacked where several
    /// follow one another, each stack on a shelf and within its bookcase.
    #[test]
    fn videos_are_stacks_of_tapes() {
        let root = std::env::temp_dir().join(format!("fv3d-tapes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..5 {
            std::fs::write(root.join(format!("a{i}.txt")), "x").unwrap();
        }
        for i in 0..30 {
            std::fs::write(root.join(format!("b{i:02}.mp4")), "x").unwrap();
        }
        std::fs::write(root.join("c.txt"), "x").unwrap();
        std::fs::write(root.join("d.MKV"), "x").unwrap();
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(l.books.len(), 37);
        let tapes: Vec<&Book> = l.books.iter().filter(|b| b.tape.is_some()).collect();
        assert_eq!(tapes.len(), 31);
        assert!(tapes.iter().all(|b| b.size == TAPE && fsread::is_video(&b.entry.name)));
        assert!(l.books.iter().filter(|b| b.tape.is_none()).all(|b| b.size.y > 0.2));
        // Stacks: tapes in the same place on a shelf, one on the other.
        let mut stacks: Vec<Vec<&Book>> = Vec::new();
        for tape in tapes {
            match stacks.last_mut() {
                Some(stack) if (stack[0].place.pos - tape.place.pos).xz().length() < 0.01 => stack.push(tape),
                _ => stacks.push(vec![tape]),
            }
        }
        assert_eq!(stacks.iter().map(Vec::len).collect::<Vec<_>>(), [12, 12, 6, 1]);
        for stack in &stacks {
            let unit = l.units.iter().find(|u| u.place.to_local(stack[0].place.pos).xz().length() < UNIT_W / 2.0).unwrap();
            for (i, tape) in stack.iter().enumerate() {
                let at = unit.place.to_local(tape.place.pos);
                assert!(at.x.abs() + TAPE.x / 2.0 < UNIT_W / 2.0 && at.z.abs() + TAPE.z / 2.0 <= unit.kind.depth() / 2.0);
                assert!((tape.place.pos.y - stack[0].place.pos.y - i as f32 * TAPE.y).abs() < 1e-4);
                // Facing out of the bookcase.
                assert_eq!(tape.tape, Some(1.0));
            }
            // On a shelf, and under the next one up.
            let bottom = stack[0].place.pos.y - TAPE.y / 2.0;
            let top = bottom + stack.len() as f32 * TAPE.y;
            let shelf = unit.kind.shelves().iter().find(|y| (bottom - *y - BOARD_T / 2.0).abs() < 1e-3).expect("not on a shelf");
            assert!(top < shelf + 0.5 - BOARD_T);
        }
        // Different stacks don't overlap.
        for (i, a) in stacks.iter().enumerate() {
            for b in &stacks[..i] {
                let apart = a[0].place.pos - b[0].place.pos;
                assert!(apart.xz().length() > TAPE.x || apart.y.abs() > 0.3);
            }
        }
    }

    /// Files of secrets are sealed books, thick enough for their padlock;
    /// other files, and templates of environment files, are not.
    #[test]
    fn secrets_are_sealed_books() {
        let root = std::env::temp_dir().join(format!("fv3d-sealed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for name in [".env", ".env.example", "id_rsa", "id_rsa.pub", "server.pem", "notes.txt"] {
            std::fs::write(root.join(name), "x").unwrap();
        }
        let l = compute(&root, true, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(l.books.len(), 6);
        let mut sealed: Vec<&str> = l.books.iter().filter(|b| b.sealed.is_some()).map(|b| b.entry.name.as_str()).collect();
        sealed.sort();
        assert_eq!(sealed, [".env", "id_rsa", "server.pem"]);
        for b in l.books.iter().filter(|b| b.sealed.is_some()) {
            assert!(b.size.x >= SEALED_MIN_T && b.tape.is_none());
            assert_eq!(b.sealed, Some(1.0));
        }
    }

    /// PDFs are stacks of paper lying flat among the books, each on a
    /// shelf and within its bookcase, its sheets askew but within the
    /// room it has, and no two stacks alike.
    #[test]
    fn pdfs_are_untidy_stacks_of_paper() {
        let root = std::env::temp_dir().join(format!("fv3d-papers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.txt"), "x").unwrap();
        for i in 0..9 {
            std::fs::write(root.join(format!("b{i}.pdf")), vec![b'x'; 10usize.pow(i)]).unwrap();
        }
        std::fs::write(root.join("c.PDF"), "x").unwrap();
        std::fs::write(root.join("d.txt"), "x").unwrap();
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(l.books.len(), 12);
        let stacks: Vec<&Book> = l.books.iter().filter(|b| b.papers.is_some()).collect();
        assert_eq!(stacks.len(), 10);
        assert!(l.books.iter().filter(|b| b.papers.is_none()).all(|b| b.size.y > 0.2));
        let mut turns = Vec::new();
        for stack in &stacks {
            assert!(fsread::is_pdf(&stack.entry.name) && stack.tape.is_none() && stack.sealed.is_none());
            assert_eq!(stack.papers, Some(1.0));
            let unit = l.units.iter().find(|u| u.place.to_local(stack.place.pos).xz().length() < UNIT_W / 2.0).unwrap();
            let at = unit.place.to_local(stack.place.pos);
            assert!(at.x.abs() + stack.size.x / 2.0 < UNIT_W / 2.0 && at.z.abs() + stack.size.z / 2.0 <= unit.kind.depth() / 2.0);
            let bottom = stack.place.pos.y - stack.size.y / 2.0;
            assert!(unit.kind.shelves().iter().any(|y| (bottom - y - BOARD_T / 2.0).abs() < 1e-3), "not on a shelf");
            // The sheets: one on the other from the bottom of the stack
            // to its top, every corner within its room.
            let sheets = paper_sheets(stack);
            assert!((3..=12).contains(&sheets.len()));
            let mut y = -stack.size.y / 2.0;
            for (center, thick, turn) in &sheets {
                assert!((center.y - thick / 2.0 - y).abs() < 1e-4);
                y += thick;
                let (sin, cos) = turn.abs().sin_cos();
                let reach = Vec2::new(SHEET.x * cos + SHEET.y * sin, SHEET.y * cos + SHEET.x * sin) / 2.0 + center.xz().abs();
                assert!(reach.x <= stack.size.x / 2.0 && reach.y <= stack.size.z / 2.0, "{reach}");
            }
            assert!((y - stack.size.y / 2.0).abs() < 1e-4);
            assert!(sheets.iter().any(|(_, _, turn)| turn.abs() > 0.01), "a tidy stack");
            turns.push(sheets[0].2);
        }
        turns.sort_by(f32::total_cmp);
        turns.dedup();
        assert!(turns.len() > 5);
        // The larger the file, the higher its stack.
        let height = |name: &str| stacks.iter().find(|b| b.entry.name == name).unwrap().size.y;
        assert!(height("b0.pdf") < height("b3.pdf") && height("b3.pdf") < height("b6.pdf"));
        // Side by side, not in one another.
        for (i, a) in stacks.iter().enumerate() {
            for b in &stacks[..i] {
                let apart = a.place.pos - b.place.pos;
                assert!(apart.xz().length() > PAPERS.x || apart.y.abs() > 0.3);
            }
        }
    }

    /// The corners of a bookcase's footprint and its middle.
    fn unit_points(u: &Unit) -> Vec<Vec3> {
        let (hw, hd) = (UNIT_W / 2.0, u.kind.depth() / 2.0);
        [(-hw, -hd), (hw, -hd), (hw, hd), (-hw, hd), (0.0, 0.0)]
            .map(|(x, z)| u.place.apply(Vec3::new(x, 0.0, z)))
            .to_vec()
    }

    /// Every repository's room has the pile of its commits in the middle;
    /// all but small ones are round, larger the more commits there are,
    /// with a dome, spotlights and statues of the authors. All keep the
    /// doorway to the history and the README's plinth.
    #[test]
    fn repositories_get_rooms_by_their_size() {
        let mut radii = Vec::new();
        for (commits, round) in
            [(0, false), (1, false), (49, false), (50, true), (199, true), (200, true), (999, true), (1000, true), (6000, true), (120_000, true)]
        {
            let Some(l) = repo_room(commits, 5, 30, 0) else { return };
            let case = format!("{commits} commits");
            assert!(!l.pending);
            assert_eq!(l.round.is_some(), round, "{case}");
            assert!(l.doors[0].arched && l.doors[0].entry.name == gitlog::ROOM_NAME, "{case}");
            assert_eq!(l.doors.len(), 1);
            let pile = l.pile.as_ref().expect("no pile");
            // A few spotlights, each a whole number of steps round the
            // pile, no two in one place.
            assert_eq!(!pile.spots.is_empty(), round, "{case}");
            assert!(pile.spots.len() <= 4);
            for (i, s) in pile.spots.iter().enumerate() {
                let steps = s / crate::pile::SPOT_STEP;
                assert!((steps - steps.round()).abs() < 1e-3 && (0.0..2.0 * PI).contains(s), "{case}: spotlight at {s}");
                assert!(pile.spots[..i].iter().all(|o| (o - s).abs() > 0.1), "{case}: two spotlights in one place");
            }
            assert_eq!(!l.statues.is_empty(), round, "{case}");
            assert!(commits == 0 || !l.marks.is_empty());
            // Each cube that shows has a face or more, none of them twice.
            assert!(l.marks.len() <= commits && l.marks.len() <= l.faces.len() && l.faces.len() <= 5 * l.marks.len());
            for f in &l.faces {
                let c = f.corners.iter().sum::<Vec3>() / 4.0;
                assert!(f.corners.iter().all(|p| ((*p - c).dot(f.normal)).abs() < 1e-4), "{case}: face askew");
                assert!(f.normal.y >= 0.0 && (f.normal.length() - 1.0).abs() < 1e-5);
            }
            // The cubes: on the grid, within the pile, under the ceiling.
            for m in &l.marks {
                let cell = (m.min - pile.centre) / crate::pile::CUBE + Vec3::new(0.5, 0.0, 0.5);
                assert!((cell - cell.round()).abs().max_element() < 1e-3, "{case}: cube off the grid");
                assert!((m.max - m.min - Vec3::splat(crate::pile::CUBE)).abs().max_element() < 1e-5);
                let c = (m.min + m.max) / 2.0;
                assert!((c - pile.centre).xz().length() <= pile.radius && m.max.y <= pile.height + 1e-4);
                assert!(l.contains(c, 1), "{case}: cube outside the room");
            }
            assert!(pile.height + 1.0 < l.ceiling(1), "{case}: pile through the ceiling");
            assert!(!round || pile.height + PILE_HEADROOM <= l.ceiling(1) + 1e-3, "{case}: pile near the dome");
            // Nothing stands in the pile or between it and the entrance.
            let readme = l.readme.as_ref().expect("no plinth");
            let from_pile = |p: Vec3| (p - pile.centre).xz().length() - pile.radius;
            assert!(from_pile(readme.pos) > PLINTH_HALF.y + 0.5, "{case}: plinth in the pile");
            assert!(readme.pos.x == 0.0 && readme.pos.z > pile.centre.z && readme.pos.z < -2.0);
            for u in &l.units {
                for p in unit_points(u) {
                    assert!(from_pile(p) > 0.5, "{case}: bookcase in the pile");
                    assert!(p.x.abs() > 1.0 || p.z < pile.centre.z || p.z > -0.5, "{case}: bookcase hides the pile");
                    assert!(l.contains(p, 1), "{case}: bookcase outside the room");
                }
            }
            assert_eq!(l.books.len(), 30);
            // The statues: one for each author, around the pile, apart
            // from one another and from the plinth.
            if let Some(shape) = &l.round {
                radii.push(shape.radius);
                assert_eq!((l.width, l.depth), (2.0 * shape.radius, 2.0 * shape.radius));
                assert_eq!(l.statues.len(), 5.min(commits));
                assert!(l.statues.iter().all(|s| !s.bot));
                assert_eq!(l.captions.len(), l.statues.len());
                assert!((pile.centre - shape.centre).length() < 1e-4);
                for (i, s) in l.statues.iter().enumerate() {
                    assert!(from_pile(s.place.pos) > STATUE_PLINTH, "{case}: statue in the pile");
                    assert!((s.place.pos - readme.pos).length() > STATUE_PLINTH + PLINTH_HALF.x);
                    assert!((s.place.pos - shape.centre).length() < shape.radius - 3.0, "{case}: statue at the wall");
                    for o in &l.statues[..i] {
                        assert!((s.place.pos - o.place.pos).length() > 1.4 * STATUE_PLINTH, "{case}: statues touch");
                    }
                    // It faces away from the pile.
                    assert!(s.place.rotate(Vec3::Z).dot(s.place.pos - pile.centre) > 0.0);
                }
            } else {
                assert!(l.width >= PILE_ROOM_W && l.depth >= pile.radius + PILE_BEYOND - pile.centre.z);
            }
        }
        // Medium, large, massive.
        assert!(radii.windows(2).all(|w| w[0] <= w[1]), "{radii:?}");
        assert!(radii[1] < radii[2] && radii[3] < radii[4], "{radii:?}");
    }

    /// The root of a throwaway folder laid out as the root of the
    /// filesystem is: a grand rotunda, with `files` files and `rooms`
    /// subfolders that each become a room.
    pub fn grand_room(files: usize, rooms: usize) -> RoomLayout {
        let name = format!("fv3d-grand-{files}-{rooms}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("README.md"), "# hello\n").unwrap();
        for i in 0..files {
            std::fs::write(root.join(format!("f{i:04}.txt")), "x").unwrap();
        }
        for i in 0..rooms {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let l = compute_as(&root, false, &HashSet::new(), true);
        std::fs::remove_dir_all(&root).unwrap();
        l
    }

    /// The root of the filesystem is a grand rotunda: nothing leads into
    /// it, its doorways are all the way round the wall, and the rooms
    /// behind them run into neither it nor one another; with several
    /// floors, columns stand round the open middle and two grand flights
    /// of stairs lead from the ground to the first gallery, coming down
    /// towards the fountain and stopping well short of it; with more than
    /// two, stairs along the wall lead on from there, clear of the
    /// doorways.
    #[test]
    fn the_root_is_a_grand_rotunda() {
        for (rooms, floors) in [(0, 1), (3, 1), (8, 1), (9, 2), (16, 2), (17, 2), (24, 2), (25, 3), (40, 4)] {
            let l = grand_room(120, rooms);
            let case = format!("{rooms} rooms");
            let shape = l.round.as_ref().expect("not round");
            let grand = shape.grand.expect("not grand");
            let (centre, radius) = (shape.centre, shape.radius);
            assert!(!l.has_entrance && !l.has_corridor());
            assert_eq!((l.doors.len(), l.floors), (rooms, floors), "{case}");
            assert_eq!(shape.stairs.is_some(), floors > 2, "{case}");
            assert_eq!(l.books.len(), 120, "{case}");
            assert!(l.pile.is_none() && l.statues.is_empty() && l.stands.is_empty());
            // A steep dome: higher than it is wide at its foot by half.
            assert!(shape.dome > shape.dome_radius(floors), "{case}: a flat dome");

            // The README is in front of the fountain, with room to stand
            // at it.
            let readme = l.readme.as_ref().expect("no plinth");
            assert!((readme.pos - centre).length() > FOUNTAIN_R + 1.0, "{case}: plinth in the fountain");

            let (half, deep) = (MAX_ROOM_W / 2.0 + WALL_T, 30.0);
            let within = |d: &Door, p: Vec3| {
                let q = d.child_place.to_local(p);
                q.x.abs() < half - 0.01 && q.z < WALL_T - 0.01 && q.z > -deep
            };
            let surfaces = l.surfaces_local(l.floors);
            let heights = |p: Vec3| -> Vec<f32> { surfaces.iter().filter_map(|s| s.height_at(p.xz())).collect() };
            for floor in 0..l.floors {
                let here: Vec<&Door> = l.doors.iter().filter(|d| d.floor == floor).collect();
                let y = floor as f32 * FLOOR_H;
                for (i, d) in here.iter().enumerate() {
                    assert!(d.wall == Wall::Round && (d.point.y - y).abs() < 1e-4);
                    let on_wall = (d.point - centre).xz();
                    assert!(on_wall.length() <= radius && on_wall.length() > radius - 0.2);
                    assert!(on_wall.normalize().dot(d.outward.xz()) > 0.9999);
                    assert!(d.child_place.pos.abs_diff_eq(d.point + d.outward * CORRIDOR_LEN, 1e-4));
                    let inside = d.point - d.outward * (GALLERY_W / 2.0);
                    assert!(heights(inside).iter().any(|h| (h - y).abs() < 1e-3), "{case}: no floor at a doorway");
                    // Not where the stairs along the wall are.
                    if let Some((low, high)) = shape.stairs {
                        let bearing = on_wall.x.atan2(-on_wall.y);
                        let clear = (DOOR_W / 2.0 + 0.5) / radius;
                        assert!(bearing < low - clear || bearing > high + clear, "{case}: a doorway on the stairs");
                    }
                    for k in 0..=26 {
                        for j in 0..=60 {
                            let (x, z) = (-half + 2.0 * half * k as f32 / 26.0, WALL_T - deep * j as f32 / 60.0);
                            let p = d.child_place.apply(Vec3::new(x, 0.0, z));
                            assert!((p - centre).xz().length() > radius + WALL_T - 0.05, "{case}: a room behind reaches in");
                            for o in &here[..i] {
                                assert!(!within(o, p), "{case}: rooms behind doorways overlap");
                            }
                        }
                    }
                }
            }

            let flights = shape.grand_flights(floors);
            assert_eq!(flights.len(), if floors > 1 { 2 } else { 0 }, "{case}");
            if floors == 1 {
                assert_eq!(grand.columns, 0);
                continue;
            }
            // The columns: a whole number to a quarter of the room, the
            // flights between two of them.
            assert!(grand.columns >= 8 && grand.columns.is_multiple_of(4), "{case}: {} columns", grand.columns);
            let ring = shape.atrium() + COLUMN_INSET;
            let gap = 2.0 * ring * (PI / grand.columns as f32).sin() - 2.0 * COLUMN_HALF;
            assert!(grand.flight_w >= 2.5 && grand.flight_w < gap, "{case}: flights {} wide in gaps of {gap}", grand.flight_w);
            for (flight, column) in flights.iter().flat_map(|f| shape.column_bearings().map(move |c| (f, c))) {
                let at = flight.to_local(centre + bearing_dir(column) * ring);
                assert!(at.x.abs() > grand.flight_w / 2.0 + COLUMN_HALF || at.z < -1.0, "{case}: a column on the stairs");
            }
            for flight in &flights {
                // Towards the middle of the room, and well short of the
                // fountain.
                let foot = flight.apply(Vec3::Z * GRAND_RUN);
                let top = flight.apply(Vec3::ZERO);
                assert!(((top - centre).xz().length() - shape.atrium()).abs() < 1e-3, "{case}");
                let left = (foot - centre).xz().length();
                assert!(left < (top - centre).xz().length() - GRAND_RUN + 1e-3, "{case}: stairs not towards the middle");
                assert!(left >= FOUNTAIN_R + FOUNTAIN_AROUND - 1e-3, "{case}: {left} from the fountain to the stairs");
                // A ramp from the ground to the gallery, all across it.
                for x in [-0.49, 0.0, 0.49] {
                    let mut last = 0.0;
                    for i in 0..=40 {
                        let f = i as f32 / 40.0;
                        let p = flight.apply(Vec3::new(x * grand.flight_w, 0.0, GRAND_RUN * (1.0 - f)));
                        let h = heights(p).into_iter().filter(|h| *h <= last + 0.6).reduce(f32::max).expect("no ground");
                        assert!((h - FLOOR_H * f).abs() < 0.2, "{case}: {h} high {f} of the way up");
                        last = h;
                    }
                    // On from the top of it, the gallery.
                    let on = flight.apply(Vec3::new(x * grand.flight_w, 0.0, -1.0));
                    assert!(heights(on).iter().any(|h| (h - FLOOR_H).abs() < 1e-3), "{case}: no gallery at the top");
                }
            }
        }
    }

    /// In a round room the doorways are in the far half of the wall, as
    /// many to a floor as in other rooms, and the rooms behind them run
    /// into neither this room, nor its parent, nor one another; bookcases
    /// stand along the wall, clear of the doorways; with several floors,
    /// galleries and stairs lead to every doorway.
    #[test]
    fn round_rooms_keep_their_doorways_apart() {
        for rooms in [0, 1, 2, 3, 4, 5, 6, 7, 8, 19] {
            let Some(l) = repo_room(300, 3, 400, rooms) else { return };
            let case = format!("{rooms} rooms");
            let shape = l.round.as_ref().expect("not round");
            let (centre, radius) = (shape.centre, shape.radius);
            assert_eq!(l.doors.len(), rooms + 1);
            assert_eq!(l.floors, if rooms + 1 > DOORS_PER_FLOOR { (rooms + 1).div_ceil(DOORS_PER_FLOOR) } else { 1 });
            assert_eq!(l.floors > 1, shape.stairs.is_some());

            // The wall goes all the way round, the entrance in the middle
            // of its last facet.
            let facets = &shape.facets;
            assert!((facets[0].from + 2.0 * PI - facets.last().unwrap().to).abs() < 1e-4);
            assert!(facets.windows(2).all(|w| (w[0].to - w[1].from).abs() < 1e-5 && w[0].to > w[0].from));
            assert!(shape.facet_frame(facets.last().unwrap()).pos.length() < 1e-4, "{case}: entrance off the wall");

            // What each room behind a doorway may take up: its corridor,
            // and all it could be from there on.
            let (half, deep) = (MAX_ROOM_W / 2.0 + WALL_T, 30.0);
            let footprint = |d: &Door| -> Vec<Vec3> {
                let mut points = Vec::new();
                for i in 0..=26 {
                    for k in 0..=60 {
                        let (x, z) = (-half + 2.0 * half * i as f32 / 26.0, WALL_T - deep * k as f32 / 60.0);
                        points.push(d.child_place.apply(Vec3::new(x, 0.0, z)));
                    }
                }
                points
            };
            let within = |d: &Door, p: Vec3| {
                let q = d.child_place.to_local(p);
                q.x.abs() < half - 0.01 && q.z < WALL_T - 0.01 && q.z > -deep
            };
            let surfaces = l.surfaces_local(l.floors);
            let has_height =
                |p: Vec3, y: f32| surfaces.iter().filter_map(|s| s.height_at(p.xz())).any(|h| (h - y).abs() < 1e-3);
            for floor in 0..l.floors {
                let here: Vec<&Door> = l.doors.iter().filter(|d| d.floor == floor).collect();
                assert!(here.len() <= DOORS_PER_FLOOR, "{case}: floor {floor} has {} doorways", here.len());
                for (i, d) in here.iter().enumerate() {
                    let y = floor as f32 * FLOOR_H;
                    assert!(d.wall == Wall::Round && (d.point.y - y).abs() < 1e-4);
                    assert!((d.outward.length() - 1.0).abs() < 1e-5 && d.outward.z <= 1e-6, "{case}: doorway on the near side");
                    // On the wall, facing straight out, the room behind it
                    // straight on from there.
                    let on_wall = (d.point - centre).xz();
                    assert!(on_wall.length() <= radius && on_wall.length() > radius - 0.2);
                    assert!(on_wall.normalize().dot(d.outward.xz()) > 0.9999);
                    assert!(d.child_place.rotate(Vec3::Z).abs_diff_eq(-d.outward, 1e-5));
                    assert!(d.child_place.pos.abs_diff_eq(d.point + d.outward * CORRIDOR_LEN, 1e-4));
                    assert!(d.frame().rotate(Vec3::Z).abs_diff_eq(-d.outward, 1e-5));
                    assert!(has_height(d.point - d.outward * (GALLERY_W / 2.0), y), "{case}: no floor at a doorway");
                    for p in footprint(d) {
                        assert!((p - centre).xz().length() > radius + WALL_T - 0.05, "{case}: a room behind reaches in");
                        assert!(p.z < CORRIDOR_LEN - WALL_T, "{case}: a room behind reaches the parent");
                        for o in &here[..i] {
                            assert!(!within(o, p), "{case}: rooms behind doorways overlap");
                        }
                    }
                }
            }

            // Bookcases: against the wall, apart, clear of doorways and
            // the stairs.
            assert_eq!(l.books.len(), 400);
            let ground: Vec<Place> = l
                .doors
                .iter()
                .filter(|d| d.floor == 0)
                .map(Door::frame)
                .chain([Place::new(Vec3::ZERO, 2)])
                .collect();
            for (i, u) in l.units.iter().enumerate() {
                assert_eq!(u.kind, UnitKind::Wall);
                let points = unit_points(u);
                for p in &points {
                    let off = (*p - centre).xz().length();
                    assert!(off < radius + 1e-3 && off > radius - 0.6, "{case}: bookcase {i} off the wall");
                    for door in &ground {
                        let q = door.to_local(*p);
                        assert!(q.x.abs() > DOOR_W / 2.0 + 0.2 || q.z > 1.0, "{case}: bookcase {i} blocks a doorway");
                    }
                    if let Some((low, high)) = shape.stairs {
                        let bearing = (p.x - centre.x).atan2(centre.z - p.z);
                        assert!(bearing < low - 0.02 || bearing > high + 0.02, "{case}: bookcase {i} in the stairs");
                    }
                }
                // It faces the middle of the room.
                assert!(u.place.rotate(Vec3::Z).dot(centre - u.place.pos) > 0.99 * (centre - u.place.pos).length());
                for o in &l.units[..i] {
                    assert!((o.place.pos - u.place.pos).length() > UNIT_W + 0.04, "{case}: bookcases overlap");
                }
            }
            for book in &l.books {
                assert!((book.place.pos - centre).xz().length() < radius);
            }

            // Stairs and galleries.
            let Some((low, high)) = shape.stairs else { continue };
            let at = |bearing: f32, r: f32| centre + bearing_dir(bearing) * r;
            let on_stairs = radius - STAIR_W / 2.0;
            for flight in 0..l.floors - 1 {
                let (y0, y1) = (flight as f32 * FLOOR_H, (flight + 1) as f32 * FLOOR_H);
                assert!(has_height(at(low, on_stairs), y0) && has_height(at(high, on_stairs), y1));
                // Off either end there is floor at that height.
                assert!(has_height(at(low - 0.02, on_stairs), y0) && has_height(at(high + 0.02, on_stairs), y1));
            }
            // No gallery floor over the stairs, but one beside them.
            let mid = (low + high) / 2.0;
            for s in surfaces.iter().filter_map(|s| s.height_at(at(mid, on_stairs).xz())) {
                let k = s / FLOOR_H;
                assert!(s == 0.0 || (k - k.round()).abs() > 0.1, "{case}: floor at {s} over the stairs");
            }
            assert!(shape.atrium() < radius - STAIR_W - STAIR_RAIL_T - 1.2, "{case}: gallery too narrow beside the stairs");
            for k in 1..l.floors {
                assert!(has_height(at(mid, shape.atrium() + 0.6), k as f32 * FLOOR_H));
            }
            // The stairs are on the entrance's left, clear of the doorways.
            assert!(low > -PI + 0.2 && high < -FRAC_PI_2 - 0.15);
            // The middle is open above the ground floor.
            let heights: Vec<f32> = surfaces.iter().filter_map(|s| s.height_at(centre.xz())).collect();
            assert_eq!(heights, vec![0.0]);
        }
    }

    /// The room of a repository isn't laid out until git has read its
    /// history, and is like any other folder's if git can't.
    #[test]
    fn repositories_wait_for_git() {
        let root = std::env::temp_dir().join(format!("fv3d-norepo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        // An empty `.git` is nothing git can read.
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("d/a/b")).unwrap();
        if gitlog::door(&root).is_some() {
            let mut l = compute(&root, false, &HashSet::new());
            for _ in 0..500 {
                if !l.pending {
                    break;
                }
                assert!(l.doors.is_empty() && l.books.is_empty());
                std::thread::sleep(std::time::Duration::from_millis(20));
                l = compute(&root, false, &HashSet::new());
            }
            assert!(!l.pending && l.pile.is_none() && l.round.is_none());
            assert_eq!(l.doors.len(), 2);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A throwaway folder with `models` glTF models (some of them binary),
    /// `images` images, `files` other files, a README if `readme`, and
    /// `rooms` subfolders that each become a room, laid out.
    fn model_room(models: usize, images: usize, files: usize, rooms: usize, readme: bool) -> RoomLayout {
        let name = format!("fv3d-models-{models}-{images}-{files}-{rooms}-{readme}-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        for i in 0..models {
            std::fs::write(root.join(format!("m{i:03}.{}", if i % 4 == 3 { "GLB" } else { "gltf" })), "{}").unwrap();
        }
        for i in 0..images {
            image::RgbaImage::new(300, 200).save(root.join(format!("p{i:03}.png"))).unwrap();
        }
        for i in 0..files {
            std::fs::write(root.join(format!("f{i:04}.txt")), "x").unwrap();
        }
        if readme {
            std::fs::write(root.join("README.md"), "# hello\n").unwrap();
        }
        for i in 0..rooms {
            std::fs::create_dir_all(root.join(format!("d{i:02}/a/b"))).unwrap();
        }
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        l
    }

    /// The box of a model's plinth, and of the model on it.
    fn model_box(m: &Model) -> Aabb {
        let half = (MODEL_BOX.x / 2.0).max(MODEL_PLINTH_HALF);
        m.place.aabb(Vec3::new(-half, 0.0, -half), Vec3::new(half, MODEL_PLINTH_H + MODEL_BOX.y, half))
    }

    /// The floor in front of each ground-floor doorway, and inside the
    /// entrance.
    fn ways_in(l: &RoomLayout) -> Vec<Aabb> {
        let reach = Vec3::new(DOOR_W / 2.0, 0.0, DOOR_W / 2.0);
        let entrance = l.has_entrance.then_some(Vec3::NEG_Z * 0.5);
        l.doors
            .iter()
            .filter(|d| d.floor == 0)
            .map(|d| d.point - d.outward * 0.5)
            .chain(entrance)
            .map(|way| Aabb { min: way - reach, max: way + reach + Vec3::Y * DOOR_H })
            .collect()
    }

    /// A folder with three glTF models or more is a sculpture hall: a
    /// square room, the models on plinths evenly spaced in a square grid in
    /// the middle of it (up to a hundred of them: any more are books),
    /// bookcases along the walls only, and all of it clear of the doorways
    /// and of each other.
    #[test]
    fn folders_of_models_are_sculpture_halls() {
        for (models, images, files, rooms, readme) in [
            (3, 0, 0, 0, false),
            (4, 0, 40, 0, true),
            (5, 3, 0, 1, true),
            (10, 30, 0, 2, false),
            (37, 0, 700, 3, true),
            (100, 0, 0, 0, false),
            (130, 2, 20, 9, true),
        ] {
            let case = format!("{models} models, {images} images, {files} files, {rooms} rooms");
            let l = model_room(models, images, files, rooms, readme);
            assert!(l.sculpture && l.round.is_none(), "{case}");
            assert_eq!(l.width, l.depth, "{case}");
            assert_eq!(l.models.len(), models.min(MAX_MODELS), "{case}");
            assert_eq!(l.doors.len(), rooms, "{case}");
            assert_eq!(l.pictures.len(), images, "{case}");
            // The models past the hundredth are books, and no others.
            let shelved = l.books.iter().filter(|b| fsread::is_model(&b.entry.name)).count();
            assert_eq!(shelved, models - l.models.len(), "{case}");
            assert!(l.models.iter().all(|m| l.books.iter().all(|b| b.entry.path != m.entry.path)), "{case}");
            assert_eq!(l.readme.is_some(), readme, "{case}");

            // A grid: rows as far apart as the plinths in them, the same
            // everywhere, and far enough to walk between; about the middle
            // of the room, well inside its walls.
            let columns = hall_columns(l.models.len());
            let at = |i: usize| l.models[i].place.pos;
            let pitch = at(1).x - at(0).x;
            assert!((HALL_PITCH - 1e-3..=HALL_MAX_PITCH + 1e-3).contains(&pitch), "{case}: {pitch} apart");
            for i in 0..l.models.len() {
                if i % columns > 0 {
                    assert!((at(i) - at(i - 1) - Vec3::X * pitch).length() < 1e-3, "{case}: plinth {i} along its row");
                }
                if i >= columns && i / columns + 1 < l.models.len().div_ceil(columns) {
                    assert!((at(i) - at(i - columns) + Vec3::Z * pitch).length() < 1e-3, "{case}: plinth {i} from the row before");
                }
                let p = at(i);
                assert!(p.x.abs() <= l.width / 2.0 - HALL_MARGIN + 1e-3, "{case}: plinth {i} at {p}");
                assert!(p.z <= -HALL_MARGIN + 1e-3 && p.z >= -l.depth + HALL_MARGIN - 1e-3, "{case}: plinth {i} at {p}");
            }
            let (lo, hi) = l.models.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), m| (lo.min(m.place.pos), hi.max(m.place.pos)));
            assert!(((lo + hi) / 2.0 - Vec3::new(0.0, 0.0, -l.depth / 2.0)).length() < 1e-3, "{case}: grid off centre");
            if models >= columns * columns {
                assert!((hi.x - lo.x - (lo.z - hi.z).abs()).abs() < 1e-3, "{case}: grid not square");
            }

            // Bookcases along the walls only, and nothing in the way of
            // anything else.
            assert!(l.units.iter().all(|u| u.kind == UnitKind::Wall), "{case}");
            assert!(l.stands.is_empty(), "{case}");
            let units: Vec<Aabb> = l.units.iter().map(unit_box).collect();
            let ways = ways_in(&l);
            for (i, m) in l.models.iter().enumerate() {
                let b = model_box(m);
                assert!(units.iter().all(|u| !overlaps(u, &b)), "{case}: plinth {i} in a bookcase");
                assert!(ways.iter().all(|w| !overlaps(w, &b)), "{case}: plinth {i} in a doorway");
                if let Some(readme) = &l.readme {
                    let half = Vec3::new(PLINTH_HALF.x + 0.4, 0.0, PLINTH_HALF.y + 0.4);
                    let around = Aabb { min: readme.pos - half, max: readme.pos + half + Vec3::Y * PLINTH_H };
                    assert!(!overlaps(&around, &b), "{case}: plinth {i} crowds the README");
                }
            }
            // The README is beside the way in, not in it, with room to
            // stand in front of it.
            if let Some(readme) = &l.readme {
                let half = Vec3::new(PLINTH_HALF.x, 0.0, PLINTH_HALF.y);
                let b = Aabb { min: readme.pos - half, max: readme.pos + half + Vec3::Y * PLINTH_H };
                let reader = Aabb { min: b.min + Vec3::Z * 2.0 * PLINTH_HALF.y, max: b.max + Vec3::Z * 0.7 };
                assert!(ways.iter().all(|w| !overlaps(w, &b)), "{case}: README in a doorway");
                assert!(units.iter().all(|u| !overlaps(u, &b) && !overlaps(u, &reader)), "{case}: README in a bookcase");
                assert!(readme.pos.z > -HALL_MARGIN + MODEL_PLINTH_HALF + PLINTH_HALF.y + 0.7, "{case}: README in the grid");
            }
        }
    }

    /// One or two models stand on plinths against the wall, in place of
    /// bookcases, in whatever kind of room the folder is: an ordinary
    /// one, one with floors, a rotunda of pictures, a repository's. So do
    /// the first few of more, in a room that can't be a sculpture hall.
    #[test]
    fn a_few_models_stand_against_the_wall() {
        let mut rooms = vec![
            ("one".to_string(), model_room(1, 0, 0, 0, false), 1),
            ("two with books".into(), model_room(2, 2, 300, 3, true), 2),
            ("two with floors".into(), model_room(2, 0, 50, 12, true), 2),
            ("two in a rotunda".into(), model_room(2, ROTUNDA_PICTURES + 5, 30, 2, true), 2),
        ];
        // A repository's rooms, small and large (where there is git): the
        // heap of commits wants the floor.
        for commits in [10, 3000] {
            let name = format!("fv3d-modelrepo-{commits}-{}", std::process::id());
            let root = std::env::temp_dir().join(name);
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join(".git")).unwrap();
            for i in 0..WALL_MODELS + 4 {
                std::fs::write(root.join(format!("m{i:02}.gltf")), "{}").unwrap();
            }
            if gitlog::door(&root).is_some() {
                gitlog::set_stats(&root, gitlog::fake_stats(commits, 3));
                rooms.push((format!("repository of {commits}"), compute(&root, false, &HashSet::new()), WALL_MODELS));
            }
            std::fs::remove_dir_all(&root).unwrap();
        }
        for (case, l, models) in &rooms {
            assert!(!l.sculpture, "{case}");
            assert_eq!(l.models.len(), *models, "{case}");
            let units: Vec<Aabb> = l.units.iter().map(unit_box).collect();
            let ways = ways_in(l);
            let boxes: Vec<Aabb> = l.models.iter().map(model_box).collect();
            for (i, (m, b)) in l.models.iter().zip(&boxes).enumerate() {
                assert!(l.books.iter().all(|book| book.entry.path != m.entry.path), "{case}: model {i} is a book too");
                // On the ground, up against the wall and inside it.
                let p = m.place.pos;
                let to_wall = match &l.round {
                    Some(r) => r.radius - (p - r.centre).length(),
                    None => (l.width / 2.0 - p.x.abs()).min(-p.z).min(l.depth + p.z),
                };
                assert!(p.y == 0.0 && to_wall > MODEL_PLINTH_HALF && to_wall < 1.0, "{case}: model {i} is {to_wall} from the wall");
                assert!(units.iter().all(|u| !overlaps(u, b)), "{case}: model {i} in a bookcase");
                assert!(ways.iter().all(|w| !overlaps(w, b)), "{case}: model {i} in a doorway");
                // Apart by more than the models are wide (the walls of
                // round rooms aren't square to one another, so by that
                // rather than by their boxes).
                let apart = |o: &Model| (o.place.pos - p).length() > MODEL_BOX.x + 0.1;
                assert!(l.models[..i].iter().all(apart), "{case}: model {i} in another");
                // No picture hangs behind it.
                for picture in &l.pictures {
                    assert!((picture.place.pos - p).xz().length() > 0.55, "{case}: a picture behind model {i}");
                }
            }
        }
        // The rest of a repository's models are books.
        if let Some((case, l, _)) = rooms.last().filter(|r| r.2 == WALL_MODELS) {
            assert_eq!(l.books.iter().filter(|b| fsread::is_model(&b.entry.name)).count(), 4, "{case}");
        }
    }

    /// A folder with a model in it is a room of its own, however small,
    /// not a bookcase in its parent's room; a model too large to load is a
    /// book like any other file.
    #[test]
    fn folders_with_models_are_rooms() {
        let root = std::env::temp_dir().join(format!("fv3d-modeldirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for file in ["plain/a.txt", "model/a.glb", "below/sub/b.gltf"] {
            std::fs::create_dir_all(root.join(file).parent().unwrap()).unwrap();
            std::fs::write(root.join(file), "{}").unwrap();
        }
        std::fs::File::create(root.join("huge.glb")).unwrap().set_len(fsread::MAX_MODEL_BYTES + 1).unwrap();
        let l = compute(&root, false, &HashSet::new());
        std::fs::remove_dir_all(&root).unwrap();
        let doors: Vec<&str> = l.doors.iter().map(|d| d.entry.name.as_str()).collect();
        assert_eq!(doors, ["below", "model"]);
        assert_eq!(l.shelf_dirs, 1);
        assert!(l.models.is_empty() && l.books.iter().any(|b| b.entry.name == "huge.glb"));
    }
}

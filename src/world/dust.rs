//! The crumbling of the room of a folder for temporary files, and of
//! every room inside it (see [`fsread::in_temp_dir`]): what is in them
//! doesn't last, so flecks keep
//! coming off its books in the books' own colours and drifting away into
//! nothing, and, fewer and less often, off the room itself (its walls,
//! floors, stairs, balustrades and bookcases), in the colour of what they
//! come off.
//!
//! Each fleck is an entity of its own, as the smoke of a fire is (see
//! `animate_fires`), which flies again and again, each time from somewhere
//! else on the things it belongs to. Flecks of one colour share a mesh and a
//! material, so they are drawn together.

use std::collections::HashMap;
use std::sync::Arc;

use bevy::mesh::MeshTag;
use bevy::prelude::*;

use super::{Assets3d, Mat, boxes_mesh};
use crate::flagstone::hash;
use crate::fsread;
use crate::layout::{self, Book, RoomLayout, room_height};

/// How the flecks of one kind fly.
struct Pace {
    /// Seconds from one flight's start to the next's: the least, and how
    /// much more it may be.
    every: (f32, f32),
    /// The share of that time a fleck is in the air, likewise. The rest of
    /// it, it is not there.
    aloft: (f32, f32),
    /// The size of a fleck, likewise.
    size: (f32, f32),
    /// How far it climbs (or, off a ceiling, sinks) before it is gone.
    rise: f32,
}

const BOOK_PACE: Pace = Pace {
    every: (5.0, 4.0),
    aloft: (0.65, 0.35),
    size: (0.008, 0.012),
    rise: 0.38,
};

/// The room's own flecks are larger, and each is seldom in the air.
const ROOM_PACE: Pace = Pace {
    every: (11.0, 9.0),
    aloft: (0.35, 0.2),
    size: (0.018, 0.022),
    rise: 0.45,
};

/// Flecks to a book, while there are no more than `MAX_BOOK_FLECKS` in all.
const FLECKS_PER_BOOK: f32 = 12.5;
const MAX_BOOK_FLECKS: usize = 6000;
/// Square metres of the room's surfaces to a fleck of its own, likewise.
const AREA_PER_FLECK: f32 = 0.4;
const MAX_ROOM_FLECKS: usize = 7500;
/// How thick a fleck is for its width: they are flakes.
const FLAKE: f32 = 0.35;

/// A box that flecks come off, in room space.
struct Source {
    /// Takes the unit cube to the box.
    tf: Transform,
    /// For a book: which way along its own z axis is out of the bookcase.
    /// Flecks come off that side and off its top; off any side of other
    /// boxes.
    front: Option<f32>,
}

impl Source {
    /// A point on the box and the way out of it there, from numbers in
    /// 0..1 (`r` of different salts).
    fn point(&self, r: impl Fn(u32) -> f32) -> (Vec3, Vec3) {
        let s = self.tf.scale;
        let (axis, sign) = match self.front {
            Some(front) if r(0) < 0.7 => (2, front),
            Some(_) => (1, 1.0),
            None => {
                // Each side as likely as it is large.
                let areas = [s.y * s.z, s.x * s.z, s.x * s.y];
                let at = r(0) * (areas[0] + areas[1] + areas[2]);
                let axis = if at < areas[0] {
                    0
                } else if at < areas[0] + areas[1] {
                    1
                } else {
                    2
                };
                (axis, if r(1) < 0.5 { -1.0 } else { 1.0 })
            }
        };
        let mut p = Vec3::new(r(2), r(3), r(4)) - 0.5;
        p[axis] = sign * 0.5;
        let mut out = Vec3::ZERO;
        out[axis] = sign;
        (self.tf.transform_point(p), self.tf.rotation * out)
    }
}

/// Where flecks may come from, in room space: nothing comes off the sides
/// of things that nobody sees, the outsides of the walls above all.
enum Within {
    Anywhere,
    Box(Vec3, Vec3),
    /// A round room: its centre on the floor and its radius.
    Round(Vec3, f32),
}

impl Within {
    fn holds(&self, p: Vec3) -> bool {
        match *self {
            Within::Anywhere => true,
            Within::Box(min, max) => p.cmpge(min).all() && p.cmple(max).all(),
            Within::Round(centre, radius) => p.y >= centre.y && (p - centre).xz().length() <= radius,
        }
    }
}

/// The things the flecks of one colour come off.
struct Shed {
    sources: Vec<Source>,
    /// For each source, the weights of those up to and including it, if
    /// some shed more than others.
    upto: Vec<f32>,
    within: Within,
}

impl Shed {
    /// Where a fleck comes off and the way out there, if a few tries find
    /// such a place that can be seen.
    fn fleck(&self, r: impl Fn(u32) -> f32) -> Option<(Vec3, Vec3)> {
        (0..4).find_map(|attempt| {
            let r = |salt: u32| r(attempt * 8 + salt);
            let source = match self.upto.last() {
                Some(total) => self.upto.partition_point(|upto| *upto < r(5) * total),
                None => (r(5) * self.sources.len() as f32) as usize,
            };
            let (p, out) = self.sources.get(source.min(self.sources.len().saturating_sub(1)))?.point(r);
            self.within.holds(p + out * 0.01).then_some((p, out))
        })
    }
}

/// One fleck (see the module docs), a child of its room's meshes.
#[derive(Component)]
pub struct Fleck {
    shed: Arc<Shed>,
    pace: &'static Pace,
    index: i32,
    /// Which of its flights `from`, `drift`, `size` and `aloft` are of.
    flight: i32,
    from: Vec3,
    /// How far it gets, and which way.
    drift: Vec3,
    /// Nothing if no place was found for it to come off this time.
    size: f32,
    aloft: f32,
}

/// The colour of what comes off a book.
fn fleck_color(book: &Book) -> Color {
    if book.tape.is_some() {
        Color::srgb(0.03, 0.03, 0.035)
    } else if book.papers.is_some() {
        Color::srgb(0.9, 0.88, 0.82)
    } else if book.sealed.is_some() {
        Color::srgb(0.2, 0.03, 0.035)
    } else if book.entry.broken_link {
        Color::srgb(0.16, 0.16, 0.17)
    } else {
        layout::book_color(layout::book_color_key(&book.entry))
    }
}

/// Whether the room of `l` crumbles.
pub fn crumbles(l: &RoomLayout) -> bool {
    fsread::in_temp_dir(&l.path)
}

/// Spawns the flecks of a room that crumbles, as children of `parent`:
/// those of its books, and those of `boxes`, which it is built of.
pub fn spawn(
    commands: &mut Commands,
    assets: &Assets3d,
    meshes: &mut Assets<Mesh>,
    l: &RoomLayout,
    floors: usize,
    boxes: &[(Transform, Mat)],
    parent: Entity,
    slot: u32,
) {
    // The books of each colour.
    let mut by_color: HashMap<[u32; 4], Vec<Source>> = HashMap::new();
    for book in l.books.iter().filter(|b| b.floor() < floors) {
        let color = fleck_color(book).to_linear().to_f32_array().map(f32::to_bits);
        by_color.entry(color).or_default().push(Source {
            tf: book.place.transform().with_scale(book.size),
            front: Some(book.front),
        });
    }
    let wanted: f32 = by_color.values().map(|books| books.len() as f32 * FLECKS_PER_BOOK).sum();
    let share = (MAX_BOOK_FLECKS as f32 / wanted.max(1.0)).min(1.0);

    // What the room is built of, by material. There are as many flecks as
    // its surfaces are large (about half of a box's can be seen), but a
    // box's share of them is less than in proportion to its size, or next
    // to nothing would come off anything but the walls, the floor and the
    // ceiling.
    let mut by_material: HashMap<Mat, (Vec<Source>, Vec<f32>)> = HashMap::new();
    let (mut weights, mut area) = (0.0, 0.0);
    for (tf, mat) in boxes {
        let s = tf.scale;
        let half = s.x * s.y + s.y * s.z + s.z * s.x;
        let weight = half.sqrt();
        area += half;
        let (sources, upto) = by_material.entry(mat.clone()).or_default();
        sources.push(Source { tf: *tf, front: None });
        upto.push(upto.last().copied().unwrap_or(0.0) + weight);
        weights += weight;
    }
    let per_weight = (area / AREA_PER_FLECK).min(MAX_ROOM_FLECKS as f32) / weights.max(1.0);
    let within = |l: &RoomLayout| match &l.round {
        Some(round) => Within::Round(round.centre, round.radius),
        None => Within::Box(
            Vec3::new(-l.width / 2.0, 0.0, -l.depth),
            Vec3::new(l.width / 2.0, room_height(floors), 0.0),
        ),
    };

    let mut index = 0;
    commands.entity(parent).with_children(|p| {
        let mut flecks = |count: usize, shed: Shed, pace: &'static Pace, mesh: Handle<Mesh>, mat: Mat| {
            let shed = Arc::new(shed);
            for _ in 0..count {
                p.spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(mat.clone()),
                    MeshTag::new(slot),
                    Transform::from_scale(Vec3::ZERO),
                    Fleck {
                        shed: shed.clone(),
                        pace,
                        index,
                        flight: i32::MIN,
                        from: Vec3::ZERO,
                        drift: Vec3::ZERO,
                        size: 0.0,
                        aloft: 1.0,
                    },
                ));
                index += 1;
            }
        };
        for (color, sources) in by_color {
            let count = (sources.len() as f32 * FLECKS_PER_BOOK * share).ceil() as usize;
            // The books' material is white: the colour is the mesh's.
            let mesh = meshes.add(boxes_mesh(&[(Transform::IDENTITY, color.map(f32::from_bits))]));
            let shed = Shed {
                sources,
                upto: Vec::new(),
                within: Within::Anywhere,
            };
            flecks(count, shed, &BOOK_PACE, mesh, assets.book.clone());
        }
        for (mat, (sources, upto)) in by_material {
            let count = (upto.last().copied().unwrap_or(0.0) * per_weight).ceil() as usize;
            let shed = Shed {
                sources,
                upto,
                within: within(l),
            };
            flecks(count, shed, &ROOM_PACE, assets.puff.clone(), mat);
        }
    });
}

/// Makes the flecks come off and drift away.
pub fn animate(time: Res<Time>, mut flecks: Query<(&mut Fleck, &mut Transform, &InheritedVisibility)>) {
    let t = time.elapsed_secs();
    for (mut fleck, mut tf, seen) in &mut flecks {
        // Not those of rooms out of sight.
        if !seen.get() {
            continue;
        }
        let i = fleck.index;
        let pace = fleck.pace;
        // Each flies again and again at its own pace, out of step with
        // the others.
        let turn = t / (pace.every.0 + pace.every.1 * hash(i, -1, 1)) + hash(i, -1, 2) * 64.0;
        let flight = turn.floor() as i32;
        if flight != fleck.flight {
            // A number in 0..1 of this flight's.
            let r = |salt: u32| hash(i, flight, salt);
            let found = fleck.shed.fleck(|salt| r(16 + salt));
            let fleck = &mut *fleck;
            fleck.flight = flight;
            fleck.aloft = pace.aloft.0 + pace.aloft.1 * r(3);
            fleck.size = 0.0;
            if let Some((from, out)) = found {
                // Out from what it came off, then up with the air; down
                // off a ceiling.
                let rise = if out.y < -0.5 { -1.0 } else { 1.0 } * pace.rise * (0.6 + 0.8 * r(4));
                fleck.from = from;
                fleck.drift = out * 0.12 + Vec3::new((r(5) - 0.5) * 0.18, rise, (r(6) - 0.5) * 0.18);
                fleck.size = pace.size.0 + pace.size.1 * r(7);
            }
        }
        let age = (turn - turn.floor()) / fleck.aloft;
        if age >= 1.0 || fleck.size == 0.0 {
            if tf.scale != Vec3::ZERO {
                tf.scale = Vec3::ZERO;
            }
            continue;
        }
        let ph = i as f32 * 2.4;
        // It comes away slowly, then the air takes it, wavering.
        let waver = Vec3::new((t * 1.1 + ph).sin(), 0.0, (t * 0.8 + ph * 1.7).sin()) * 0.02 * age;
        tf.translation = fleck.from + fleck.drift * age.powf(1.4) + waver;
        // It is there all at once, as part of what it comes off, and
        // dwindles away as it goes.
        let size = fleck.size * (age * 12.0).min(1.0) * (1.0 - age).powf(0.6);
        tf.scale = Vec3::new(size, size * FLAKE, size);
        // Flat against what it comes off at first, then tumbling.
        tf.rotation = Quat::from_rotation_y(ph + t * 0.5 * age) * Quat::from_rotation_x(ph * 1.3 + t * 0.7 * age);
    }
}

//! The heap of cubes in the middle of a git repository's room: one cube
//! for each commit, which can be read like the commits on the floor of the
//! history hall.
//!
//! The cubes sit on a fixed grid, flush with one another, but are piled up
//! at random: each one is dropped somewhere over the heap (more often near
//! its middle) and rolls downhill while the drop beside it is steep. The
//! oldest commit is dropped first, so the newest lie on top. Which cube
//! lands where depends on the repository's path alone.
//!
//! Cubes buried under others are neither drawn nor to be looked at, and of
//! the others only the sides that aren't up against another cube are
//! drawn: most of a large heap is never seen.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use bevy::prelude::*;

use crate::fsread::EntryKind;
use crate::gitlog::{self, Stats};
use crate::layout::{Face, Mark, Pile, RoomLayout, hash01};

/// Edge of a cube, and of a cell of the grid.
pub const CUBE: f32 = 0.4;
/// A cube rolls on while the cell it is on is at least this many cubes
/// higher than the lowest one beside it.
const STEEP: i32 = 3;
/// The spotlights on a heap hang at whole numbers of this angle round it.
pub const SPOT_STEP: f32 = std::f32::consts::TAU / 12.0;
/// The player is kept out of the heap even where it is lower than this.
const SOLID_H: f32 = 1.0;

/// The kind of a commit, if its subject says so as conventional commits do:
/// `feat: ...`, `fix(parser): ...`, `refactor!: ...`. In lower case.
fn kind(subject: &str) -> Option<String> {
    let subject = subject.trim_start();
    let word = subject.split(|c: char| !c.is_ascii_alphabetic()).next()?;
    let rest = &subject[word.len()..];
    // A scope in brackets and a `!` may come before the colon.
    let rest = match rest.strip_prefix('(') {
        Some(scope) => &scope[scope.find(')')? + 1..],
        None => rest,
    };
    let rest = rest.strip_prefix('!').unwrap_or(rest);
    (!word.is_empty() && rest.starts_with(':')).then(|| word.to_lowercase())
}

/// The colour (sRGB) of a commit's cube, by its kind: blue for a feature,
/// orange for a chore, red for a fix, pink for refactoring and white for
/// performance; grey for commits of any other kind or of none.
fn kind_color(subject: &str) -> [f32; 3] {
    match kind(subject).as_deref() {
        Some("feat") => [0.24, 0.50, 0.94],
        Some("chore") => [0.98, 0.62, 0.10],
        Some("fix") => [0.88, 0.20, 0.19],
        Some("refactor") => [0.95, 0.40, 0.70],
        Some("perf") => [0.95, 0.95, 0.93],
        _ => [0.52, 0.52, 0.54],
    }
}

/// Where each commit's cube is.
pub struct Heap {
    /// The cell of each commit's cube, newest commit first: x and z count
    /// cells from the middle of the heap, y cubes up from the floor.
    cells: Vec<IVec3>,
    /// How far the heap reaches from its middle, and how high.
    pub radius: f32,
    pub height: f32,
}

/// A small random number generator (SplitMix64).
struct Rng(u64);

impl Rng {
    /// The next number, in `0..1`.
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    }
}

impl Heap {
    /// A heap of `count` cubes, piled up as `seed` has it.
    pub fn new(count: usize, seed: &str) -> Heap {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        seed.hash(&mut hasher);
        let mut rng = Rng(hasher.finish());
        // The cubes are dropped over a disc, fewer towards its edge, which
        // makes a cone about three quarters as high as it is wide.
        let reach = (2.0 * count as f32 / std::f32::consts::PI).cbrt().max(0.8);
        let mut heights: HashMap<(i32, i32), i32> = HashMap::new();
        let mut cells = Vec::with_capacity(count);
        for _ in 0..count {
            let (mut x, mut z) = loop {
                let (u, v) = ((rng.next() * 2.0 - 1.0) * reach, (rng.next() * 2.0 - 1.0) * reach);
                let off = u.hypot(v);
                if off < reach && rng.next() < 1.0 - off / reach {
                    break (u.round() as i32, v.round() as i32);
                }
            };
            let height = |heights: &HashMap<(i32, i32), i32>, x: i32, z: i32| heights.get(&(x, z)).copied().unwrap_or(0);
            // Downhill, as long as it is steep.
            for _ in 0..64 {
                let first = (rng.next() * 4.0) as usize;
                let lowest = (0..4)
                    .map(|k| [(1, 0), (0, 1), (-1, 0), (0, -1)][(first + k) % 4])
                    .map(|(dx, dz)| (x + dx, z + dz))
                    .min_by_key(|&(x, z)| height(&heights, x, z))
                    .unwrap();
                if height(&heights, x, z) - height(&heights, lowest.0, lowest.1) < STEEP {
                    break;
                }
                (x, z) = lowest;
            }
            let level = heights.entry((x, z)).or_insert(0);
            cells.push(IVec3::new(x, *level, z));
            *level += 1;
        }
        // Newest first, as the commits are listed.
        cells.reverse();
        let radius = cells
            .iter()
            .map(|c| (c.x.abs() as f32 + 0.5).hypot(c.z.abs() as f32 + 0.5) * CUBE)
            .fold(0.0, f32::max);
        let height = heights.values().copied().max().unwrap_or(0) as f32 * CUBE;
        Heap { cells, radius, height }
    }

    /// Puts the heap into the room `l` with its middle at `centre`: the
    /// cubes that can be seen, what the player reads on looking at them,
    /// and what keeps the player out. `spots` spotlights are on it, here
    /// and there round it: where depends on the repository's path alone.
    pub fn place(&self, l: &mut RoomLayout, stats: &Stats, centre: Vec3, spots: usize) {
        let hall = l.path.join(gitlog::ROOM_NAME);
        let taken: HashSet<IVec3> = self.cells.iter().copied().collect();
        let corner = |cell: IVec3| centre + (cell.as_vec3() - Vec3::new(0.5, 0.0, 0.5)) * CUBE;
        // Each side a cube can show (never the one it lies on), with two
        // directions along it.
        const SIDES: [(IVec3, IVec3, IVec3); 5] = [
            (IVec3::X, IVec3::Y, IVec3::Z),
            (IVec3::NEG_X, IVec3::Z, IVec3::Y),
            (IVec3::Y, IVec3::Z, IVec3::X),
            (IVec3::Z, IVec3::X, IVec3::Y),
            (IVec3::NEG_Z, IVec3::Y, IVec3::X),
        ];
        for (cell, commit) in self.cells.iter().zip(&stats.commits) {
            let open: Vec<_> = SIDES.iter().filter(|(d, ..)| !taken.contains(&(*cell + *d))).collect();
            if open.is_empty() {
                continue;
            }
            // Coloured by the kind of commit, no two cubes quite alike in
            // shade, so they can be told apart.
            let shade = 1.0 + 0.14 * (hash01(&commit.short, 5) - 0.5);
            let [r, g, b] = kind_color(&commit.subject).map(|c| (c * shade).min(1.0));
            let color = Color::srgb(r, g, b);
            let min = corner(*cell);
            let middle = min + Vec3::splat(CUBE / 2.0);
            for (normal, u, v) in open {
                let (normal, u, v) = (normal.as_vec3(), u.as_vec3(), v.as_vec3());
                let corner = |a: f32, b: f32| middle + (normal + u * a + v * b) * (CUBE / 2.0);
                l.faces.push(Face {
                    corners: [corner(-1.0, -1.0), corner(1.0, -1.0), corner(1.0, 1.0), corner(-1.0, 1.0)],
                    normal,
                    color,
                });
            }
            l.marks.push(Mark {
                entry: gitlog::entry(commit.info(), hall.join(&commit.short), EntryKind::Other),
                min,
                max: min + Vec3::splat(CUBE),
            });
        }

        // One box for each unbroken run of cubes along x, as high as the
        // highest of them.
        let mut columns: Vec<(i32, i32, i32)> = Vec::new();
        for cell in &self.cells {
            columns.push((cell.z, cell.x, cell.y + 1));
        }
        columns.sort_unstable();
        // The highest cube of each column is the last of its entries.
        columns.dedup_by(|next, kept| {
            let same = (next.0, next.1) == (kept.0, kept.1);
            if same {
                kept.2 = next.2;
            }
            same
        });
        let mut solids: Vec<(Vec3, Vec3)> = Vec::new();
        let mut run: Option<(i32, i32, i32, i32)> = None;
        let mut close = |run: (i32, i32, i32, i32)| {
            let (z, x0, x1, top) = run;
            solids.push((
                corner(IVec3::new(x0, 0, z)),
                corner(IVec3::new(x1 + 1, 0, z + 1)) + Vec3::Y * (top as f32 * CUBE).max(SOLID_H),
            ));
        };
        for (z, x, top) in columns {
            match &mut run {
                Some(r) if r.0 == z && r.2 + 1 == x => {
                    r.2 = x;
                    r.3 = r.3.max(top);
                }
                _ => {
                    if let Some(done) = run.replace((z, x, x, top)) {
                        close(done);
                    }
                }
            }
        }
        if let Some(done) = run {
            close(done);
        }
        let seed = l.path.to_string_lossy();
        let places = (std::f32::consts::TAU / SPOT_STEP).round() as usize;
        let mut steps: Vec<usize> = Vec::new();
        for salt in 60.. {
            if steps.len() >= spots.min(places) {
                break;
            }
            let step = ((hash01(&seed, salt) * places as f32) as usize).min(places - 1);
            if !steps.contains(&step) {
                steps.push(step);
            }
        }
        let spots = steps.into_iter().map(|step| step as f32 * SPOT_STEP).collect();
        l.pile = Some(Pile { centre, radius: self.radius, height: self.height, solids, spots });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commits_are_coloured_by_their_kind() {
        for (subject, expected) in [
            ("feat: a thing", Some("feat")),
            ("fix(parser): a thing", Some("fix")),
            ("refactor!: a thing", Some("refactor")),
            ("Perf(core)!: a thing", Some("perf")),
            ("  chore: a thing", Some("chore")),
            ("docs: a thing", Some("docs")),
            ("fix a thing", None),
            ("fixes: a thing", Some("fixes")),
            ("fix(parser: a thing", None),
            ("Merge branch 'main'", None),
            (": nothing", None),
            ("", None),
        ] {
            assert_eq!(kind(subject).as_deref(), expected, "{subject:?}");
        }
        let kinds = ["feat: x", "chore: x", "fix: x", "refactor: x", "perf: x", "docs: x"].map(kind_color);
        for (i, a) in kinds.iter().enumerate() {
            // Told apart at a glance.
            assert!(kinds[..i].iter().all(|b| Vec3::from(*a).distance(Vec3::from(*b)) > 0.4));
        }
        // Grey where the kind isn't one of those.
        let [r, g, b] = kind_color("docs: x");
        assert!((r - g).abs() < 0.03 && (g - b).abs() < 0.03 && r < 0.7);
        assert_eq!(kind_color("update things"), kind_color("docs: x"));
        assert_ne!(kind_color("fixes: x"), kind_color("fix: x"));
    }

    /// Every cube rests on the floor or on another, none shares its cell,
    /// and the heap is higher in the middle than at its edge without being
    /// a tower.
    #[test]
    fn cubes_are_stacked_into_a_heap() {
        for count in [0, 1, 7, 49, 180, 900, 5000] {
            let heap = Heap::new(count, "/some/repo");
            assert_eq!(heap.cells.len(), count);
            let taken: HashSet<IVec3> = heap.cells.iter().copied().collect();
            assert_eq!(taken.len(), count, "{count}: two cubes in one cell");
            for c in &heap.cells {
                assert!(c.y == 0 || taken.contains(&(*c - IVec3::Y)), "{count}: a cube floats");
            }
            if count >= 49 {
                let top = (heap.height / CUBE).round() as i32;
                assert!(top >= 3, "{count}: flat");
                let highest = heap.cells.iter().find(|c| c.y == top - 1).unwrap();
                assert!((highest.x.abs().max(highest.z.abs()) as f32) * CUBE < heap.radius / 2.0);
                // About as high as it is wide, at most.
                assert!(heap.height < 2.5 * heap.radius, "{count}: {} high, {} wide", heap.height, heap.radius);
            }
            // The same again for the same repository.
            assert_eq!(Heap::new(count, "/some/repo").cells, heap.cells);
        }
    }
}

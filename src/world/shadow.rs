//! Shadow maps for the spotlights on a pile of commits, drawn here, on the
//! CPU, once, when the room is built: nothing a spotlight shines on moves,
//! so there is no need to draw them again every frame. `portal_clip.wesl`
//! looks things up in them (see [`View::lit`], which does the same here).
//!
//! A map is what its spotlight sees: for each pixel, how far away the
//! nearest thing in that direction is, measured along the spotlight's axis.
//! What is further from the spotlight than that is in shadow.
//!
//! The spotlight looks along its axis with the world's up as its up. Rooms
//! are only ever turned about the vertical, so a map drawn in room space is
//! the same as one drawn in world space, where the shader works.

use bevy::math::{Vec2, Vec3};

/// Pixels along a side of a map.
pub const SIZE: usize = 1024;
/// Maps in the pool that all rooms share (see `ShadowMaps` in world.rs):
/// one per spotlight. Must match `portal_clip.wesl`, as must `SIZE`.
pub const LAYERS: usize = 16;
/// `u32`s a packed map takes: two pixels each (see [`pack`]).
pub const LAYER_WORDS: usize = SIZE * SIZE / 2;
/// A pixel nothing is seen in.
const EMPTY: u16 = u16::MAX;
/// What is nearer to the spotlight than this isn't drawn: its own fitting
/// and the rod it hangs from.
const NEAR: f32 = 0.1;
/// How much nearer to the spotlight than it is a surface is taken to be
/// when it is looked up, in pixels of the map along the surface's normal
/// and in metres towards the spotlight, so that it isn't in its own shadow.
/// Must match `portal_clip.wesl`.
#[cfg(test)]
const NORMAL_BIAS: f32 = 1.5;
#[cfg(test)]
const DEPTH_BIAS: f32 = 0.02;

/// How a spotlight's map looks at the room.
#[derive(Clone, Copy, Debug)]
pub struct View {
    at: Vec3,
    axis: Vec3,
    right: Vec3,
    up: Vec3,
    /// Tangent of half the angle the map takes in, from side to side.
    tan: f32,
    /// What is further away than this (along the axis) is not in the map.
    far: f32,
}

impl View {
    /// From `at` towards `target`, which must not be straight above or
    /// below.
    pub fn new(at: Vec3, target: Vec3, tan: f32, far: f32) -> Self {
        let axis = (target - at).normalize();
        let right = axis.cross(Vec3::Y).normalize();
        View { at, axis, right, up: right.cross(axis), tan, far }
    }

    /// `p` as the spotlight sees it: to its right, up, and along its axis.
    pub fn local(&self, p: Vec3) -> Vec3 {
        let v = p - self.at;
        Vec3::new(v.dot(self.right), v.dot(self.up), v.dot(self.axis))
    }

    /// Where in a map `size` pixels wide a point is (given as by `local`,
    /// in front of the spotlight), in pixels, and one over its distance.
    fn project(&self, l: Vec3, size: usize) -> Vec3 {
        let s = Vec2::new(l.x, l.y) / (l.z * self.tan);
        ((s * 0.5 + 0.5) * size as f32).extend(1.0 / l.z)
    }

    /// How much of the spotlight's light reaches `p` on a surface facing
    /// `n`, from 0 to 1, by a map `size` pixels wide whose pixels `texel`
    /// gives: the lookup of the shader (`spot_shadow`), to the letter.
    #[cfg(test)]
    pub fn lit(&self, size: usize, texel: impl Fn(usize) -> u16, p: Vec3, n: Vec3) -> f32 {
        let pixel = 2.0 * (p - self.at).dot(self.axis) * self.tan / size as f32;
        let l = self.local(p + n * (NORMAL_BIAS * pixel));
        if l.z <= 0.0 {
            return 1.0;
        }
        let at = self.project(l, size).truncate() - 0.5;
        let (corner, f) = (at.floor(), at - at.floor());
        let depth = (l.z - DEPTH_BIAS) / self.far;
        // Outside the map, nothing is in shadow.
        let lit = |dx: f32, dy: f32| {
            let (x, y) = (corner.x + dx, corner.y + dy);
            if x < 0.0 || y < 0.0 || x >= size as f32 || y >= size as f32 {
                return 1.0;
            }
            let stored = texel(y as usize * size + x as usize) as f32 / EMPTY as f32;
            if depth <= stored { 1.0 } else { 0.0 }
        };
        let (low, high) = (lit(0.0, 0.0) * (1.0 - f.x) + lit(1.0, 0.0) * f.x, lit(0.0, 1.0) * (1.0 - f.x) + lit(1.0, 1.0) * f.x);
        low * (1.0 - f.y) + high * f.y
    }
}

/// Draws the map of `view`, `size` pixels wide, of the triangles `tris`:
/// for each pixel, row by row from the bottom, the distance along the axis
/// of the nearest thing seen in its middle, as a part of `view.far` in 16
/// bits, or [`EMPTY`].
pub fn rasterise(view: &View, size: usize, tris: &[[Vec3; 3]]) -> Vec<u16> {
    // One over the distance of the nearest thing: 0 for nothing.
    let mut nearest = vec![0.0f32; size * size];
    for tri in tris {
        let l = tri.map(|p| view.local(p));
        if l.iter().all(|c| c.z < NEAR) || l.iter().all(|c| c.z > view.far) {
            continue;
        }
        // The part of it in front of the spotlight: up to four corners.
        let mut front = [Vec3::ZERO; 4];
        let mut count = 0;
        for i in 0..3 {
            let (a, b) = (l[i], l[(i + 1) % 3]);
            if a.z >= NEAR {
                front[count] = a;
                count += 1;
            }
            if (a.z >= NEAR) != (b.z >= NEAR) {
                front[count] = a + (b - a) * ((NEAR - a.z) / (b.z - a.z));
                count += 1;
            }
        }
        let front = front.map(|c| view.project(c, size));
        for i in 2..count {
            fill(&mut nearest, size, [front[0], front[i - 1], front[i]]);
        }
    }
    nearest
        .into_iter()
        .map(|inv| if inv > 0.0 { (1.0 / (inv * view.far) * EMPTY as f32).round().min(EMPTY as f32 - 1.0) as u16 } else { EMPTY })
        .collect()
}

/// Draws a triangle given in pixels, with one over its distance at each
/// corner (which is what goes evenly across it on the screen), into
/// `nearest`: the pixels whose middle is in it, where it is the nearest
/// thing so far.
fn fill(nearest: &mut [f32], size: usize, [a, b, c]: [Vec3; 3]) {
    // Twice the area of the triangle `p`, `q`, `r`: positive if they run
    // counter-clockwise.
    let edge = |p: Vec3, q: Vec3, r: Vec2| (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x);
    let area = edge(a, b, c.truncate());
    if area == 0.0 || !area.is_finite() {
        return;
    }
    // Counter-clockwise from here on.
    let (b, c) = if area < 0.0 { (c, b) } else { (b, c) };
    let area = area.abs();
    let edges = [(b, c, a.z), (c, a, b.z), (a, b, c.z)];
    let rows = |lo: f32, hi: f32| ((lo - 0.5).ceil().max(0.0) as usize, ((hi - 0.5).floor() + 1.0).clamp(0.0, size as f32) as usize);
    let (y0, y1) = rows(a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y));
    for y in y0..y1 {
        // Each edge is a line the triangle is to the left of: on this row
        // it bounds the triangle from one side, or misses the row.
        let py = y as f32 + 0.5;
        let (mut lo, mut hi) = (a.x.min(b.x).min(c.x), a.x.max(b.x).max(c.x));
        for (p, q, _) in edges {
            // The edge's value at (x, py) is `slope` * x + `at0`.
            let slope = -(q.y - p.y);
            let at0 = (q.x - p.x) * (py - p.y) + (q.y - p.y) * p.x;
            if slope > 0.0 {
                lo = lo.max(-at0 / slope);
            } else if slope < 0.0 {
                hi = hi.min(-at0 / slope);
            } else if at0 < 0.0 {
                hi = f32::NEG_INFINITY;
            }
        }
        let (x0, x1) = rows(lo, hi);
        for x in x0..x1 {
            let r = Vec2::new(x as f32 + 0.5, py);
            let inv: f32 = edges.iter().map(|&(p, q, inv)| edge(p, q, r) * inv).sum::<f32>() / area;
            let pixel = &mut nearest[y * size + x];
            *pixel = pixel.max(inv);
        }
    }
}

/// A map as it is in the shader's buffer: two pixels to a `u32`, the first
/// in its low half.
pub fn pack(map: &[u16]) -> Vec<u32> {
    map.as_chunks::<2>().0.iter().map(|pair| pair[0] as u32 | (pair[1] as u32) << 16).collect()
}

/// Pixel `i` of a packed map, as the shader reads it.
#[cfg(test)]
fn unpack(words: &[u32], i: usize) -> u16 {
    (words[i / 2] >> (i % 2 * 16)) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 256;

    /// A spotlight over a floor, looking down at it at a slant, with a
    /// square board hanging level between the two.
    fn scene() -> (View, Vec<[Vec3; 3]>) {
        let view = View::new(Vec3::new(1.0, 10.0, 6.0), Vec3::new(0.0, 0.0, 0.0), 0.6, 40.0);
        let level = |half: f32, y: f32| {
            let c = [(-half, -half), (half, -half), (half, half), (-half, half)].map(|(x, z)| Vec3::new(x, y, z));
            [[c[0], c[1], c[2]], [c[0], c[2], c[3]]]
        };
        // The floor reaches far behind the spotlight too.
        (view, [level(50.0, 0.0), level(BOARD, BOARD_Y)].concat())
    }
    const BOARD: f32 = 1.5;
    const BOARD_Y: f32 = 4.0;

    /// Where a ray from the spotlight towards `dir` meets the height `y`,
    /// and how far that is in units of `dir`.
    fn meet(view: &View, dir: Vec3, y: f32) -> (Vec3, f32) {
        let t = (y - view.at.y) / dir.y;
        (view.at + dir * t, t)
    }

    /// Whether a point at the board's height is on it (`Some(true)`), off
    /// it, or too close to its edge to call.
    fn on_board(p: Vec3, slack: f32) -> Option<bool> {
        let out = p.x.abs().max(p.z.abs()) - BOARD;
        (out.abs() > slack).then_some(out < 0.0)
    }

    #[test]
    fn map_has_the_board_inside_its_outline_and_the_floor_outside() {
        let (view, tris) = scene();
        let map = rasterise(&view, N, &tris);
        let (mut board, mut floor) = (0, 0);
        for y in (0..N).step_by(3) {
            for x in (0..N).step_by(3) {
                // The ray through the middle of the pixel: one metre along
                // the axis, so distances along it are distances along the
                // axis.
                let s = (Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / N as f32 * 2.0 - 1.0) * view.tan;
                let dir = view.axis + view.right * s.x + view.up * s.y;
                let (at_board, t_board) = meet(&view, dir, BOARD_Y);
                let Some(hit) = on_board(at_board, 0.1) else { continue };
                let expected = if hit { t_board } else { meet(&view, dir, 0.0).1 };
                assert!(dir.y < 0.0 && expected < view.far);
                let got = map[y * N + x] as f32 / EMPTY as f32 * view.far;
                assert!((got - expected).abs() < 0.01, "pixel {x}, {y}: {got} for {expected}");
                if hit {
                    board += 1;
                } else {
                    floor += 1;
                }
            }
        }
        assert!(board > 50 && floor > 1000, "{board} {floor}");
    }

    #[test]
    fn nothing_is_drawn_where_nothing_is() {
        let (view, tris) = scene();
        // Only the board, and a triangle wholly behind the spotlight.
        let behind = [Vec3::new(0.0, 12.0, 8.0), Vec3::new(2.0, 12.0, 8.0), Vec3::new(1.0, 14.0, 9.0)];
        let map = rasterise(&view, N, &[&tris[2..], &[behind]].concat());
        let drawn = map.iter().filter(|&&d| d != EMPTY).count();
        assert!(drawn > 100 && drawn < N * N / 4, "{drawn}");
        assert!(rasterise(&view, N, &[behind]).iter().all(|&d| d == EMPTY));
    }

    #[test]
    fn packing_keeps_every_pixel() {
        let map: Vec<u16> = (0..64u32).map(|i| (i * 40503 % 65536) as u16).collect();
        let words = pack(&map);
        assert_eq!(words.len(), map.len() / 2);
        for (i, &d) in map.iter().enumerate() {
            assert_eq!(unpack(&words, i), d);
        }
        assert_eq!(SIZE * SIZE % 2, 0);
    }

    /// The lookup says what a ray to the spotlight says: on the floor,
    /// under the board is dark and the rest is lit; nothing is in its own
    /// shadow.
    #[test]
    fn lookup_agrees_with_rays() {
        let (view, tris) = scene();
        let words = pack(&rasterise(&view, N, &tris));
        let lit = |p: Vec3, n: Vec3| view.lit(N, |i| unpack(&words, i), p, n);
        let (mut dark, mut bright) = (0, 0);
        for i in 0..40 {
            for j in 0..40 {
                let p = Vec3::new(i as f32 * 0.37 - 7.0, 0.0, j as f32 * 0.41 - 9.0);
                let l = view.local(p);
                // Only what is well inside the map.
                if l.z <= 0.0 || l.x.abs().max(l.y.abs()) > 0.9 * l.z * view.tan {
                    continue;
                }
                let (crossing, _) = meet(&view, p - view.at, BOARD_Y);
                let Some(shadowed) = on_board(crossing, 0.15) else { continue };
                assert_eq!(lit(p, Vec3::Y), if shadowed { 0.0 } else { 1.0 }, "floor at {p}");
                if shadowed {
                    dark += 1;
                } else {
                    bright += 1;
                }
            }
        }
        assert!(dark > 10 && bright > 100, "{dark} {bright}");
        // The top of the board is lit, and what is just under it is in
        // its shadow.
        for (x, z) in [(0.0, 0.0), (1.2, -1.3), (-1.0, 0.5)] {
            let p = Vec3::new(x, BOARD_Y, z);
            assert_eq!(lit(p, Vec3::Y), 1.0);
            assert_eq!(lit(p - Vec3::Y * 0.2, Vec3::NEG_Y), 0.0);
        }
        // Outside the map and behind the spotlight nothing is in shadow.
        assert_eq!(lit(Vec3::new(40.0, 0.0, 0.0), Vec3::Y), 1.0);
        assert_eq!(lit(Vec3::new(1.0, 12.0, 9.0), Vec3::Y), 1.0);
    }
}

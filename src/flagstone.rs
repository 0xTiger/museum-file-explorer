//! A procedural flagstone texture for the fireplace's masonry: irregular
//! grey stones, some of them darker, set in dark joints.
//!
//! The stones are the cells of a jittered grid of points (a Voronoi
//! diagram), which wraps around, so the texture tiles seamlessly. It comes
//! with its full mip chain (see `pcb::mipped_texture`).

use bevy::prelude::*;

use crate::pcb;

/// Side of the texture in pixels (a power of two, for the mip chain).
const SIZE: usize = 256;
/// Stones along each side of the texture.
const STONES: i32 = 5;
/// Side of one repeat of the texture, in metres.
pub const TILE_METRES: f32 = 1.7;
/// Half the width of a joint, and the width of the worn edge of a stone
/// next to it, in pixels.
const JOINT: f32 = 1.6;
const BEVEL: f32 = 5.0;
/// Share of the stones that are of the darker grey.
const DARK_SHARE: f32 = 0.3;

/// sRGB colours of the usual stones, the darker ones and the joints.
const STONE: [f32; 3] = [0.50, 0.47, 0.44];
const DARK_STONE: [f32; 3] = [0.30, 0.29, 0.29];
const JOINT_COLOR: [f32; 3] = [0.13, 0.12, 0.12];

/// A deterministic value in 0..1 for a grid cell or pixel.
pub fn hash(x: i32, y: i32, salt: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e37_79b1)
        ^ (y as u32).wrapping_mul(0x85eb_ca77)
        ^ salt.wrapping_mul(0xc2b2_ae3d);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a_2d39);
    h ^= h >> 15;
    (h >> 8) as f32 / (1u32 << 24) as f32
}

/// The point of grid cell `c` (which may lie outside the texture: the grid
/// wraps), in pixels, and the wrapped cell it belongs to.
fn stone_point(c: (i32, i32)) -> (Vec2, (i32, i32)) {
    let w = (c.0.rem_euclid(STONES), c.1.rem_euclid(STONES));
    let cell = SIZE as f32 / STONES as f32;
    let jitter = Vec2::new(hash(w.0, w.1, 1), hash(w.0, w.1, 2)) * 0.8 + 0.1;
    ((Vec2::new(c.0 as f32, c.1 as f32) + jitter) * cell, w)
}

fn linear(srgb: [f32; 3]) -> Vec3 {
    Color::srgb(srgb[0], srgb[1], srgb[2]).to_linear().to_vec3()
}

fn draw() -> Vec<[f32; 3]> {
    let (stone, dark, joint) = (linear(STONE), linear(DARK_STONE), linear(JOINT_COLOR));
    let cell = SIZE as f32 / STONES as f32;
    let mut out = Vec::with_capacity(SIZE * SIZE);
    for y in 0..SIZE as i32 {
        for x in 0..SIZE as i32 {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
            let home = ((p.x / cell).floor() as i32, (p.y / cell).floor() as i32);
            let around = |r: i32| {
                (-r..=r).flat_map(move |dy| (-r..=r).map(move |dx| (home.0 + dx, home.1 + dy)))
            };
            // The stone this pixel is on: the nearest point's.
            let (at, id) = around(1)
                .map(stone_point)
                .min_by(|a, b| a.0.distance_squared(p).total_cmp(&b.0.distance_squared(p)))
                .unwrap();
            // Distance to its edge: the nearest of the lines halfway to the
            // other points.
            let edge = around(2)
                .map(|c| stone_point(c).0)
                .filter(|other| other.distance_squared(at) > 1e-3)
                .map(|other| (p - (at + other) / 2.0).dot((at - other).normalize()))
                .fold(f32::MAX, f32::min);

            let base = if hash(id.0, id.1, 3) < DARK_SHARE { dark } else { stone };
            // Each stone its own shade, a little grain, and worn darker
            // towards its edges.
            let shade = 0.82 + 0.36 * hash(id.0, id.1, 4);
            let grain = 0.93 + 0.14 * hash(x, y, 5);
            let worn = 0.72 + 0.28 * ((edge - JOINT) / BEVEL).clamp(0.0, 1.0);
            let color = base * shade * grain * worn;
            let in_joint = (JOINT + 0.5 - edge).clamp(0.0, 1.0);
            out.push(color.lerp(joint * grain, in_joint).to_array());
        }
    }
    out
}

/// The flagstone texture, repeating, with its mip chain.
pub fn texture() -> Image {
    pcb::mipped_texture(draw(), SIZE, 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mostly stone, with a fair share of darker stones and of joints, and
    /// the same along opposite edges, so it tiles.
    #[test]
    fn has_stones_and_joints_and_tiles() {
        let px = draw();
        assert_eq!(px.len(), SIZE * SIZE);
        let joint = linear(JOINT_COLOR).x * 1.5;
        let joints = px.iter().filter(|p| p[0] < joint).count() as f32 / px.len() as f32;
        assert!((0.03..0.25).contains(&joints), "joint share {joints}");
        let dark = linear(DARK_STONE).x * 1.3;
        let darker = px.iter().filter(|p| p[0] < dark).count() as f32 / px.len() as f32;
        assert!(darker > joints + 0.1 && darker < 0.6, "dark share {darker}");
        // Stones carry on across the edges: few neighbours there differ much.
        let breaks = (0..SIZE)
            .filter(|&i| {
                let (a, b) = (px[i * SIZE], px[i * SIZE + SIZE - 1]);
                (a[0] - b[0]).abs() > 0.1
            })
            .count();
        assert!(breaks < SIZE / 5, "{breaks} breaks across the edge");
    }
}

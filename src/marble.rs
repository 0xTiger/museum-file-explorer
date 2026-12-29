//! Procedural marble for the floor of a sculpture hall (see `layout.rs`):
//! a pale stone with grey veins, and a dark one with pale veins. The floor
//! is squares of the one and the other by turns.
//!
//! The veins are the lines where a few waves, bent by noise, cross zero.
//! Waves and noise both wrap around, so the textures tile seamlessly. They
//! come with their full mip chains (see `pcb::mipped_texture`).

use bevy::prelude::*;

use crate::flagstone::hash;
use crate::pcb;

/// Side of a texture in pixels (a power of two, for the mip chain).
const SIZE: usize = 256;
/// Side of one repeat of a texture, in metres.
pub const TILE_METRES: f32 = 2.6;

/// sRGB colours of the pale marble and its veins, and of the dark.
const PALE: ([f32; 3], [f32; 3]) = ([0.86, 0.84, 0.79], [0.42, 0.41, 0.42]);
const DARK: ([f32; 3], [f32; 3]) = ([0.045, 0.05, 0.055], [0.55, 0.56, 0.54]);

fn linear(srgb: [f32; 3]) -> Vec3 {
    Color::srgb(srgb[0], srgb[1], srgb[2]).to_linear().to_vec3()
}

/// Smooth noise in 0..1 at `p` (in texture sides), of `cells` cells to the
/// side, which wraps around.
fn noise(p: Vec2, cells: i32, salt: u32) -> f32 {
    let q = p * cells as f32;
    let (x, y) = (q.x.floor() as i32, q.y.floor() as i32);
    let f = q - q.floor();
    let f = f * f * (Vec2::splat(3.0) - 2.0 * f);
    let at = |dx: i32, dy: i32| hash((x + dx).rem_euclid(cells), (y + dy).rem_euclid(cells), salt);
    let (a, b) = (at(0, 0) + (at(1, 0) - at(0, 0)) * f.x, at(0, 1) + (at(1, 1) - at(0, 1)) * f.x);
    a + (b - a) * f.y
}

/// Noise of several sizes, the smaller the fainter, in about -1..1.
fn turbulence(p: Vec2, salt: u32) -> f32 {
    (0..4).map(|i| (noise(p, 3 << i, salt + i) - 0.5) / (1 << i) as f32).sum::<f32>() * 2.0
}

fn draw(dark: bool) -> Vec<[f32; 3]> {
    use std::f32::consts::TAU;
    let (stone, vein) = if dark { DARK } else { PALE };
    let (stone, vein) = (linear(stone), linear(vein));
    let salt = if dark { 40 } else { 20 };
    // Each kind of vein: how many waves cross the texture either way (whole
    // numbers, so they wrap), how far noise bends them, how thin they are
    // and how strong.
    let kinds = [(Vec2::new(1.0, 1.0), 0.9, 60.0, 0.8), (Vec2::new(-1.0, 2.0), 1.2, 110.0, 0.45), (Vec2::new(2.0, 1.0), 1.5, 170.0, 0.25)];
    let mut out = Vec::with_capacity(SIZE * SIZE);
    for y in 0..SIZE {
        for x in 0..SIZE {
            let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5) / SIZE as f32;
            let mut veins: f32 = 0.0;
            for (i, (waves, bend, thin, strength)) in kinds.into_iter().enumerate() {
                let wave = (TAU * (waves.dot(p) + bend * 0.5 * turbulence(p, salt + 7 * i as u32))).sin();
                // A vein comes and goes along its length.
                let there = noise(p, 4, salt + 100 + i as u32).powf(1.5) * 1.6;
                veins = veins.max(strength * there.min(1.0) * (-thin * wave * wave).exp());
            }
            // Clouds in the stone itself, and a little grain.
            let cloud = 0.88 + 0.24 * noise(p, 5, salt + 200) * noise(p, 11, salt + 201).sqrt();
            let grain = 0.97 + 0.06 * hash(x as i32, y as i32, salt + 300);
            out.push((stone * cloud * grain).lerp(vein, veins.clamp(0.0, 1.0)).to_array());
        }
    }
    out
}

/// The marble texture, pale or `dark`, repeating, with its mip chain.
pub fn texture(dark: bool) -> Image {
    pcb::mipped_texture(draw(dark), SIZE, 8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pale marble is pale and the dark dark, both with some veins
    /// that stand out from the stone, and the same along opposite edges,
    /// so they tile.
    #[test]
    fn is_veined_and_tiles() {
        for dark in [false, true] {
            let px = draw(dark);
            assert_eq!(px.len(), SIZE * SIZE);
            let mean = px.iter().map(|p| p[1]).sum::<f32>() / px.len() as f32;
            assert!(if dark { mean < 0.06 } else { mean > 0.4 }, "dark {dark}: mean {mean}");
            let veined = px.iter().filter(|p| (p[1] - mean).abs() > if dark { 0.05 } else { 0.15 }).count() as f32;
            let share = veined / px.len() as f32;
            assert!((0.005..0.3).contains(&share), "dark {dark}: vein share {share}");
            let breaks = (0..SIZE)
                .filter(|&i| {
                    let across = (px[i * SIZE][1] - px[i * SIZE + SIZE - 1][1]).abs();
                    let down = (px[i][1] - px[(SIZE - 1) * SIZE + i][1]).abs();
                    across.max(down) > 0.12
                })
                .count();
            assert!(breaks < SIZE / 6, "dark {dark}: {breaks} breaks across the edges");
        }
    }
}

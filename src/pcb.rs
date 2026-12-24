//! A procedural circuit-board texture for the books of executable files:
//! traces that run at multiples of 45° and end in vias, the way a routed
//! board looks. It is a greyscale multiplier: white board, so the book keeps
//! its usual colour (from the vertex colour), and darker traces, which show
//! as a darker shade of that colour.
//!
//! The texture tiles seamlessly, so it can be repeated along a book of any
//! size, and comes with its full mip chain, so the thin traces fade into an
//! even colour at a distance instead of shimmering.

use bevy::asset::RenderAssetUsages;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

/// Side of the texture in pixels (a power of two, for the mip chain).
const SIZE: usize = 256;
/// Side of a routing cell in pixels: traces run between cell centres.
const CELL: usize = 8;
const CELLS: usize = SIZE / CELL;
/// Traces started; most run a few cells before they hit another.
const TRACES: usize = 90;
const TRACE_HALF_W: f32 = 1.3;
const VIA_R: f32 = 3.4;
const VIA_HOLE_R: f32 = 1.5;
/// Side of one repeat of the texture on a book, in metres.
pub const TILE_METRES: f32 = 0.3;

/// Linear multipliers of the book's colour.
const BOARD: [f32; 3] = [1.0; 3];
const TRACE: [f32; 3] = [0.3; 3];
const HOLE: [f32; 3] = [0.08; 3];

/// The eight directions a trace can take, in order around the compass, so
/// turning by 45° is a step of one either way.
const DIRS: [(i32, i32); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

/// A small deterministic generator (xorshift), so the board is the same
/// every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, p: f32) -> bool {
        (self.next() % 10_000) as f32 / 10_000.0 < p
    }
}

/// A linear-colour canvas that wraps around at its edges.
struct Canvas(Vec<[f32; 3]>);

impl Canvas {
    fn blend(&mut self, x: i32, y: i32, color: [f32; 3], alpha: f32) {
        let (x, y) = (x.rem_euclid(SIZE as i32), y.rem_euclid(SIZE as i32));
        let px = &mut self.0[y as usize * SIZE + x as usize];
        for i in 0..3 {
            px[i] += (color[i] - px[i]) * alpha;
        }
    }

    /// Fills the points within `r` of the segment `a`–`b`, antialiased.
    /// Coordinates may lie outside the canvas: they wrap.
    fn capsule(&mut self, a: Vec2, b: Vec2, r: f32, color: [f32; 3]) {
        let lo = (a.min(b) - Vec2::splat(r + 1.0)).floor();
        let hi = (a.max(b) + Vec2::splat(r + 1.0)).ceil();
        let ab = b - a;
        let len2 = ab.length_squared().max(1e-6);
        for y in lo.y as i32..=hi.y as i32 {
            for x in lo.x as i32..=hi.x as i32 {
                let p = Vec2::new(x as f32 + 0.5, y as f32 + 0.5);
                let t = ((p - a).dot(ab) / len2).clamp(0.0, 1.0);
                let d = p.distance(a + ab * t);
                let alpha = (r + 0.5 - d).clamp(0.0, 1.0);
                if alpha > 0.0 {
                    self.blend(x, y, color, alpha);
                }
            }
        }
    }

    fn via(&mut self, at: Vec2) {
        self.capsule(at, at, VIA_R, TRACE);
        self.capsule(at, at, VIA_HOLE_R, HOLE);
    }
}

fn cell_centre(c: (i32, i32)) -> Vec2 {
    Vec2::new(c.0 as f32 + 0.5, c.1 as f32 + 0.5) * CELL as f32
}

fn draw_board() -> Vec<[f32; 3]> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut canvas = Canvas(vec![BOARD; SIZE * SIZE]);

    let wrap = |c: (i32, i32)| (c.0.rem_euclid(CELLS as i32), c.1.rem_euclid(CELLS as i32));
    let mut used = vec![false; CELLS * CELLS];
    // Squares crossed by a diagonal step, keyed by their lower-left cell, so
    // two diagonals never cross in an X.
    let mut crossed = vec![false; CELLS * CELLS];
    let idx = |c: (i32, i32)| {
        let (x, y) = wrap(c);
        y as usize * CELLS + x as usize
    };

    for _ in 0..TRACES {
        let start = (rng.below(CELLS) as i32, rng.below(CELLS) as i32);
        if used[idx(start)] {
            continue;
        }
        used[idx(start)] = true;
        // Mostly straight runs, as on a real board.
        let mut dir = rng.below(4) * 2;
        let mut at = start;
        let mut path = vec![start];
        let max_len = 3 + rng.below(14);
        while path.len() < max_len {
            // Bends are 45° chamfers: a diagonal soon turns straight again.
            let diagonal = dir % 2 == 1;
            if rng.chance(if diagonal { 0.6 } else { 0.2 }) {
                dir = if rng.chance(0.5) { (dir + 1) % 8 } else { (dir + 7) % 8 };
            }
            let (dx, dy) = DIRS[dir];
            let next = (at.0 + dx, at.1 + dy);
            if used[idx(next)] {
                break;
            }
            if dx != 0 && dy != 0 {
                let square = idx((at.0.min(next.0), at.1.min(next.1)));
                if crossed[square] {
                    break;
                }
                crossed[square] = true;
            }
            used[idx(next)] = true;
            path.push(next);
            at = next;
        }
        if path.len() < 3 {
            continue;
        }
        // Points are kept unwrapped along the path, so segments that cross
        // an edge are drawn whole and wrap onto the opposite side.
        for pair in path.windows(2) {
            canvas.capsule(cell_centre(pair[0]), cell_centre(pair[1]), TRACE_HALF_W, TRACE);
        }
        canvas.via(cell_centre(path[0]));
        canvas.via(cell_centre(at));
    }
    canvas.0
}

fn to_srgb8(c: f32) -> u8 {
    let s = if c <= 0.003_130_8 {
        c * 12.92
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The circuit-board texture, repeating, with its mip chain.
pub fn texture() -> Image {
    // Books are mostly seen at a slant along the shelf.
    mipped_texture(draw_board(), SIZE, 8)
}

/// A repeating texture of `side` x `side` linear-colour pixels (`side` a
/// power of two), with its full mip chain and anisotropic filtering.
pub fn mipped_texture(mut level: Vec<[f32; 3]>, size: usize, anisotropy: u16) -> Image {
    let mut side = size;
    let mut data = Vec::new();
    let mut mips = 0;
    loop {
        for px in &level {
            data.extend(px.map(to_srgb8));
            data.push(255);
        }
        mips += 1;
        if side == 1 {
            break;
        }
        // Average 2×2 blocks, in linear colour.
        let half = side / 2;
        level = (0..half * half)
            .map(|i| {
                let (x, y) = (i % half * 2, i / half * 2);
                let mut sum = [0.0; 3];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let px = level[(y + dy) * side + x + dx];
                    for c in 0..3 {
                        sum[c] += px[c] / 4.0;
                    }
                }
                sum
            })
            .collect();
        side = half;
    }

    let mut image = Image::new_uninit(
        Extent3d {
            width: size as u32,
            height: size as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    image.data = Some(data);
    image.texture_descriptor.mip_level_count = mips;
    let mut sampler = ImageSamplerDescriptor {
        address_mode_u: ImageAddressMode::Repeat,
        address_mode_v: ImageAddressMode::Repeat,
        mag_filter: ImageFilterMode::Linear,
        min_filter: ImageFilterMode::Linear,
        mipmap_filter: ImageFilterMode::Linear,
        ..default()
    };
    sampler.set_anisotropic_filter(anisotropy);
    image.sampler = ImageSampler::Descriptor(sampler);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_traces_and_a_full_mip_chain() {
        let image = texture();
        assert_eq!(image.texture_descriptor.mip_level_count, 9);
        let data = image.data.as_ref().unwrap();
        // Every level: 256² + 128² + … + 1² pixels of four bytes.
        let pixels: usize = (0..9).map(|i| (SIZE >> i) * (SIZE >> i)).sum();
        assert_eq!(data.len(), pixels * 4);
        // A fair share of the top level is trace, darker than the board,
        // and the board is white, so books keep their colour there.
        let top = &data[..SIZE * SIZE * 4];
        let traces = top.chunks(4).filter(|p| p[0] < 200).count();
        let share = traces as f32 / (SIZE * SIZE) as f32;
        assert!((0.08..0.6).contains(&share), "trace share {share}");
        assert!(top.chunks(4).filter(|p| p[0] == 255).count() > SIZE * SIZE / 3);
    }
}

//! Image previews: decodes image files in the background (read-only) and
//! hands the result to the HUD's preview panel. Animated GIFs are decoded
//! to all their frames, in one image (see [`Reel`]), which the HUD plays. The pictures on the walls
//! (see `world/pictures.rs`) are decoded by the same means.

use std::path::PathBuf;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};

use crate::fsread;
use crate::player::Preview;

/// Images are downscaled to fit in this many pixels before upload.
const MAX_TEXTURE: u32 = 1024;
/// Largest on-screen size of the image in the preview panel (logical px).
pub const MAX_DISPLAY: Vec2 = Vec2::new(600.0, 480.0);
/// Small images (icons, pixel art) are enlarged at most this much.
const MAX_UPSCALE: f32 = 4.0;

pub struct ImageViewPlugin;

impl Plugin for ImageViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<ImagePreview>().add_systems(
            Update,
            poll_decode
                .after(crate::player::PlayerSystems)
                .before(crate::hud::HudSystems),
        );
    }
}

#[derive(Resource, Default)]
pub struct ImagePreview {
    /// File being shown (or decoded).
    path: Option<PathBuf>,
    task: Option<Task<Result<Decoded, String>>>,
    /// The decoded image and its on-screen size, once ready.
    pub shown: Option<(Handle<Image>, Vec2)>,
    /// If it is animated: how its frames are laid out in the image, which
    /// the HUD shows one at a time.
    pub reel: Option<Reel>,
}

impl ImagePreview {
    /// Starts decoding `path` in the background, replacing any previous image.
    pub fn start(&mut self, path: PathBuf) {
        let p = path.clone();
        self.path = Some(path);
        self.shown = None;
        self.reel = None;
        // Dropping a previous task cancels it.
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move { decode(p) }));
    }

    fn clear(&mut self) {
        self.path = None;
        self.task = None;
        self.shown = None;
        self.reel = None;
    }
}

struct Decoded {
    image: Image,
    original: UVec2,
    display: Vec2,
    reel: Option<Reel>,
}

/// The frames of an animation in one image: a grid of `columns` by `rows`
/// cells of `cell` pixels, the frames in reading order, and when each
/// ends, in seconds from the start.
#[derive(Clone)]
pub struct Reel {
    pub columns: u32,
    pub rows: u32,
    pub cell: UVec2,
    pub ends: Vec<f32>,
}

impl Reel {
    /// The frame showing `secs` after the animation was started: it goes
    /// round and round.
    pub fn frame_at(&self, secs: f32) -> usize {
        let total = self.ends.last().copied().unwrap_or(0.0);
        if total <= 0.0 {
            return 0;
        }
        let at = secs.rem_euclid(total);
        self.ends.partition_point(|end| *end <= at).min(self.ends.len() - 1)
    }

    /// What takes a canvas's texture coordinates to those of a frame: its
    /// cell, less half a pixel all round, so nothing of its neighbours
    /// shows at the edges.
    pub fn uv(&self, frame: usize) -> bevy::math::Affine2 {
        let sheet = (self.cell * UVec2::new(self.columns, self.rows)).as_vec2();
        let corner = UVec2::new(frame as u32 % self.columns, frame as u32 / self.columns) * self.cell;
        bevy::math::Affine2::from_scale_angle_translation(
            (self.cell.as_vec2() - 1.0) / sheet,
            0.0,
            (corner.as_vec2() + 0.5) / sheet,
        )
    }

    /// The part of the image that is a frame, in pixels: its cell, less
    /// half a pixel all round likewise.
    pub fn rect(&self, frame: usize) -> Rect {
        let corner = UVec2::new(frame as u32 % self.columns, frame as u32 / self.columns) * self.cell;
        Rect::from_corners(corner.as_vec2() + 0.5, (corner + self.cell).as_vec2() - 0.5)
    }
}

/// An animation's frames are downscaled to fit in this many pixels, and
/// there are at most this many of them: of a longer animation, every
/// second frame is kept, or every fourth, and so on.
pub const MAX_FRAME: u32 = 320;
pub const MAX_FRAMES: usize = 144;
/// How long a frame that doesn't say (or says none at all) is shown, in
/// seconds: as browsers have it.
pub const DEFAULT_DELAY: f32 = 0.1;

/// The frames of the GIF in `bytes`, each at most `pixels` pixels either
/// way, side by side in one image (see [`Reel`]), and the size they had.
/// `None` if it isn't a GIF, has only one frame or can't be read: then it
/// is an image like any other.
pub fn decode_frames(bytes: &[u8], pixels: u32) -> Option<(image::RgbaImage, Reel, UVec2)> {
    if image::guess_format(bytes).ok() != Some(image::ImageFormat::Gif) {
        return None;
    }
    use image::AnimationDecoder;
    let decoder = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    // The frames kept, each with how long it shows; a frame that isn't
    // kept adds its time to the one before it.
    let mut frames: Vec<(image::RgbaImage, f32)> = Vec::new();
    let mut every = 1;
    let mut original = UVec2::ZERO;
    // A file that breaks off is shown as far as it goes.
    for (i, frame) in decoder.into_frames().map_while(Result::ok).enumerate() {
        let (ms, per) = frame.delay().numer_denom_ms();
        let secs = ms as f32 / per.max(1) as f32 / 1000.0;
        let secs = if secs < 0.011 { DEFAULT_DELAY } else { secs };
        if i % every != 0 {
            if let Some(last) = frames.last_mut() {
                last.1 += secs;
            }
            continue;
        }
        let whole = frame.into_buffer();
        original = UVec2::new(whole.width(), whole.height());
        let cell = if original.max_element() > pixels {
            let scale = pixels as f32 / original.max_element() as f32;
            let size = (original.as_vec2() * scale).round().max(Vec2::ONE).as_uvec2();
            image::imageops::thumbnail(&whole, size.x, size.y)
        } else {
            whole
        };
        frames.push((cell, secs));
        if frames.len() > MAX_FRAMES {
            // Too many: on with every second one of those so far.
            let mut kept: Vec<(image::RgbaImage, f32)> = Vec::new();
            for (j, (cell, secs)) in frames.drain(..).enumerate() {
                match kept.last_mut() {
                    Some(last) if j % 2 == 1 => last.1 += secs,
                    _ => kept.push((cell, secs)),
                }
            }
            frames = kept;
            every *= 2;
        }
    }
    if frames.len() < 2 {
        return None;
    }
    let cell = UVec2::new(frames[0].0.width(), frames[0].0.height());
    let columns = (frames.len() as f32).sqrt().ceil() as u32;
    let rows = (frames.len() as u32).div_ceil(columns);
    let mut sheet = image::RgbaImage::new(columns * cell.x, rows * cell.y);
    let mut ends = Vec::new();
    let mut end = 0.0;
    for (i, (frame, secs)) in frames.iter().enumerate() {
        let (column, row) = (i as u32 % columns, i as u32 / columns);
        image::imageops::replace(&mut sheet, frame, (column * cell.x) as i64, (row * cell.y) as i64);
        end += secs;
        ends.push(end);
    }
    Some((sheet, Reel { columns, rows, cell, ends }, original))
}

/// Decodes an image file's contents, downscaled to fit in `max` pixels
/// each way. Also returns the size it had.
pub fn decode_rgba(bytes: &[u8], max: u32) -> Result<(image::RgbaImage, UVec2), String> {
    // The format is detected from the file contents, not the extension.
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let original = UVec2::new(img.width(), img.height());
    let img = if original.max_element() > max { img.thumbnail(max, max) } else { img };
    Ok((img.to_rgba8(), original))
}

fn decode(path: PathBuf) -> Result<Decoded, String> {
    let bytes = fsread::read_limited(&path, fsread::MAX_IMAGE_BYTES).map_err(|e| e.to_string())?;
    // An animation is shown a frame at a time: the size of one counts.
    let (rgba, original, reel) = match decode_frames(&bytes, MAX_FRAME) {
        Some((sheet, reel, original)) => (sheet, original, Some(reel)),
        None => {
            let (rgba, original) = decode_rgba(&bytes, MAX_TEXTURE)?;
            (rgba, original, None)
        }
    };
    let (w, h) = rgba.dimensions();
    let size = reel.as_ref().map_or(Vec2::new(w as f32, h as f32), |reel| reel.cell.as_vec2());
    let scale = (MAX_DISPLAY / size).min_element().min(MAX_UPSCALE);

    let mut image = Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        rgba.into_raw(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    // Keep enlarged pixel art crisp; an animation only if it is small, as
    // its frames may have been made smaller.
    if scale > 1.0 && (reel.is_none() || original.max_element() < 128) {
        image.sampler = ImageSampler::nearest();
    }
    Ok(Decoded {
        image,
        original,
        display: size * scale,
        reel,
    })
}

pub fn poll_decode(
    mut view: ResMut<ImagePreview>,
    mut preview: ResMut<Preview>,
    mut images: ResMut<Assets<Image>>,
) {
    // Preview closed or switched to another file: drop the image.
    let showing = preview.0.as_ref().map(|(p, _)| p);
    if view.path.is_some() && view.path.as_ref() != showing {
        view.clear();
        return;
    }
    let Some(task) = view.task.as_mut() else {
        return;
    };
    let Some(result) = block_on(poll_once(task)) else {
        return;
    };
    view.task = None;

    let Some((path, text)) = preview.0.as_mut() else {
        return;
    };
    match result {
        Ok(d) => {
            let size = std::fs::metadata(&*path).map(|m| m.len()).unwrap_or(0);
            let frames = d.reel.as_ref().map_or(String::new(), |reel| format!("{} frames - ", reel.ends.len()));
            *text = format!(
                "{} x {} px - {frames}{}",
                d.original.x,
                d.original.y,
                fsread::human_size(size)
            );
            view.shown = Some((images.add(d.image), d.display));
            view.reel = d.reel;
        }
        Err(e) => *text = format!("<cannot show image: {e}>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Decodes a few real images found on the system (read-only) and checks
    /// they fit the preview panel.
    #[test]
    fn decodes_system_images() {
        let mut found = 0;
        let mut stack = vec![PathBuf::from("/usr/share/icons"), PathBuf::from("/usr/share/pixmaps")];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if found < 5 && fsread::is_image(&p.to_string_lossy()) {
                    let d = decode(p.clone()).unwrap_or_else(|e| panic!("{p:?}: {e}"));
                    assert!(d.display.x <= MAX_DISPLAY.x + 0.5 && d.display.y <= MAX_DISPLAY.y + 0.5);
                    assert!(d.image.width().max(d.image.height()) <= MAX_TEXTURE);
                    found += 1;
                }
            }
        }
        assert!(found > 0, "no test images found");
    }

    #[test]
    fn non_images_are_rejected() {
        assert!(decode(PathBuf::from("Cargo.toml")).is_err());
    }
}

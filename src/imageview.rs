//! Image previews: decodes image files in the background (read-only) and
//! hands the result to the HUD's preview panel. The pictures on the walls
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
}

impl ImagePreview {
    /// Starts decoding `path` in the background, replacing any previous image.
    pub fn start(&mut self, path: PathBuf) {
        let p = path.clone();
        self.path = Some(path);
        self.shown = None;
        // Dropping a previous task cancels it.
        self.task = Some(AsyncComputeTaskPool::get().spawn(async move { decode(p) }));
    }

    fn clear(&mut self) {
        self.path = None;
        self.task = None;
        self.shown = None;
    }
}

struct Decoded {
    image: Image,
    original: UVec2,
    display: Vec2,
}

/// Reads the image file at `path` (read-only) and decodes it, downscaled to
/// fit in `max` pixels each way. Also returns the size it had.
pub fn load_rgba(path: &std::path::Path, max: u32) -> Result<(image::RgbaImage, UVec2), String> {
    let bytes = fsread::read_limited(path, fsread::MAX_IMAGE_BYTES).map_err(|e| e.to_string())?;
    // The format is detected from the file contents, not the extension.
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let original = UVec2::new(img.width(), img.height());
    let img = if original.max_element() > max { img.thumbnail(max, max) } else { img };
    Ok((img.to_rgba8(), original))
}

fn decode(path: PathBuf) -> Result<Decoded, String> {
    let (rgba, original) = load_rgba(&path, MAX_TEXTURE)?;
    let (w, h) = rgba.dimensions();
    let size = Vec2::new(w as f32, h as f32);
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
    // Keep enlarged pixel art crisp.
    if scale > 1.0 {
        image.sampler = ImageSampler::nearest();
    }
    Ok(Decoded {
        image,
        original,
        display: size * scale,
    })
}

fn poll_decode(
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
            *text = format!(
                "{} x {} px - {}",
                d.original.x,
                d.original.y,
                fsread::human_size(size)
            );
            view.shown = Some((images.add(d.image), d.display));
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

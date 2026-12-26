//! The framed pictures that image files are (see `layout::Picture`): the
//! frame is part of the room's own geometry, as are the stands that some
//! hang on, the canvas an entity of its
//! own, blank until its image has been read and decoded (in the
//! background, read-only), which is done only for the pictures of the room
//! the player is in and those nearby, the nearest first. The images go
//! with the room when it is despawned.
//!
//! An animated GIF plays on its canvas. Its frames are in one image, side
//! by side in a grid (see [`Film`]), and the canvas's material is moved
//! from one to the next: nothing is uploaded while it plays.

use bevy::image::ImageSampler;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};

use super::*;
use crate::imageview::{self, MAX_FRAME, Reel};

/// Images are downscaled to fit in this many pixels before upload: those
/// of pictures larger than `LARGE` metres either way, and of the others.
const MAX_TEXTURE: (u32, u32) = (1024, 512);
const LARGE: f32 = 1.3;
/// Images smaller than this are pixel art, more likely than not, and kept
/// crisp.
const CRISP_BELOW: u32 = 128;
/// How many images are decoded at a time.
const LOADS_AT_ONCE: usize = 3;
/// Pictures further from the player than this aren't loaded, unless they
/// are in the room the player is in.
const LOAD_RANGE: f32 = 30.0;
/// How far the frame stands out from the wall, and the canvas in it.
const FRAME_D: f32 = 0.05;
const CANVAS_Z: f32 = 0.02;
/// What shows through where an image is transparent (sRGB).
const GROUND: [f32; 3] = [236.0, 232.0, 220.0];

/// The canvas of a picture, which shows the image at `path` once that is
/// loaded.
#[derive(Component)]
pub(super) struct Canvas {
    path: PathBuf,
    /// The most pixels its image is loaded with, either way.
    pixels: u32,
    room: PathBuf,
    /// Where it is in its room.
    at: Vec3,
}

/// On a canvas whose image is loaded, being loaded, or can't be.
#[derive(Component)]
pub(super) struct Asked;

/// The images being decoded, and the canvases they are for.
#[derive(Resource, Default)]
pub(super) struct Loads(Vec<(Entity, Task<Option<Loaded>>)>);

/// What an image file was decoded to: a texture and, if it is animated,
/// how the frames are laid out in it.
pub(super) struct Loaded {
    image: Image,
    reel: Option<Reel>,
}

/// On a canvas that shows an animation: its frames, which of them is
/// showing, and the material that shows it.
#[derive(Component)]
pub(super) struct Film {
    reel: Reel,
    frame: usize,
    material: Mat,
}

/// A square metre facing +z, its middle on the origin, with all of a
/// texture on it: every canvas is this, stretched.
pub(super) fn canvas_mesh() -> Mesh {
    let mut buf = MeshBuf::default();
    let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)];
    buf.quad(
        corners.map(|(x, y)| Vec3::new(x, y, 0.0)),
        [Vec3::Z; 4],
        corners.map(|(x, y)| Vec2::new(x + 0.5, 0.5 - y)),
        [1.0; 4],
    );
    buf.finish()
}

/// The box round a picture and its frame, in the picture's own frame.
pub(super) fn bounds(picture: &Picture) -> (Vec3, Vec3) {
    let half = picture.size / 2.0 + PICTURE_FRAME;
    (Vec3::new(-half.x, -half.y, 0.0), Vec3::new(half.x, half.y, FRAME_D))
}

/// A picture's frame.
pub(super) fn frame(b: &mut Builder, assets: &Assets3d, picture: &Picture) {
    let (hw, hh) = (picture.size.x / 2.0, picture.size.y / 2.0);
    let f = PICTURE_FRAME;
    for (x0, y0, x1, y1) in
        [(-hw - f, hh, hw + f, hh + f), (-hw - f, -hh - f, hw + f, -hh), (-hw - f, -hh, -hw, hh), (hw, -hh, hw + f, hh)]
    {
        b.block_in(picture.place, Vec3::new(x0, y0, 0.0), Vec3::new(x1, y1, FRAME_D), &assets.gilt, false);
    }
}

/// A stand: a panel of wall on two feet, with pictures on its faces.
pub(super) fn stand(b: &mut Builder, assets: &Assets3d, place: Place) {
    let (hw, ht) = (STAND_W / 2.0, STAND_T / 2.0);
    b.block_in(place, Vec3::new(-hw, 0.1, -ht), Vec3::new(hw, STAND_H, ht), &assets.wall, false);
    for x in [-hw + 0.2, hw - 0.2] {
        b.block_in(place, Vec3::new(x - 0.05, 0.0, -0.22), Vec3::new(x + 0.05, 0.1, 0.22), &assets.trim, false);
    }
    b.solid_in(place, Vec3::new(-hw, 0.0, -ht), Vec3::new(hw, STAND_H, ht));
}

/// The canvases of a room's pictures, under `parent` (the room's meshes).
pub(super) fn spawn(commands: &mut Commands, assets: &Assets3d, l: &RoomLayout, floors: usize, parent: Entity, slot: u32) {
    commands.entity(parent).with_children(|p| {
        for picture in l.pictures.iter().filter(|p| p.floor() < floors) {
            let place = picture.place.compose(Place::new(Vec3::Z * CANVAS_Z, 0));
            p.spawn((
                Mesh3d(assets.canvas.clone()),
                MeshMaterial3d(assets.blank.clone()),
                MeshTag::new(slot),
                place.transform().with_scale(picture.size.extend(1.0)),
                Canvas {
                    path: picture.entry.path.clone(),
                    pixels: if picture.size.max_element() > LARGE { MAX_TEXTURE.0 } else { MAX_TEXTURE.1 },
                    room: l.path.clone(),
                    at: place.pos,
                },
            ));
        }
    });
}

/// Makes an image opaque, as the canvas is.
fn flatten(rgba: &mut image::RgbaImage) {
    for pixel in rgba.pixels_mut() {
        let alpha = pixel[3] as f32 / 255.0;
        for (c, ground) in GROUND.iter().enumerate() {
            pixel[c] = (pixel[c] as f32 * alpha + ground * (1.0 - alpha)).round() as u8;
        }
        pixel[3] = 255;
    }
}

fn texture(rgba: image::RgbaImage, crisp: bool) -> Image {
    let (width, height) = rgba.dimensions();
    let mut image = Image::new(
        Extent3d { width, height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        rgba.into_raw(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    if crisp {
        image.sampler = ImageSampler::nearest();
    }
    image
}

/// Reads and decodes the image at `path`, as a texture of at most `pixels`
/// pixels either way (or as many frames, if it is animated).
fn decode(path: PathBuf, pixels: u32) -> Option<Loaded> {
    let started = std::time::Instant::now();
    let loaded = decode_untimed(&path, pixels);
    crate::perf::log(|| {
        format!("decoded picture {} in {:.1} ms (in the background)", path.display(), started.elapsed().as_secs_f64() * 1000.0)
    });
    loaded
}

fn decode_untimed(path: &Path, pixels: u32) -> Option<Loaded> {
    let bytes = fsread::read_limited(path, fsread::MAX_IMAGE_BYTES).ok()?;
    if image::guess_format(&bytes).ok() == Some(image::ImageFormat::Gif)
        && let Some(film) = decode_frames(&bytes, pixels.min(MAX_FRAME))
    {
        return Some(film);
    }
    let (mut rgba, original) = imageview::decode_rgba(&bytes, pixels).ok()?;
    flatten(&mut rgba);
    Some(Loaded { image: texture(rgba, original.max_element() < CRISP_BELOW), reel: None })
}

/// The frames of the GIF in `bytes`, each at most `pixels` pixels either
/// way, in one image. `None` if it isn't animated.
fn decode_frames(bytes: &[u8], pixels: u32) -> Option<Loaded> {
    let (mut sheet, reel, original) = imageview::decode_frames(bytes, pixels)?;
    flatten(&mut sheet);
    Some(Loaded { image: texture(sheet, original.max_element() < CRISP_BELOW), reel: Some(reel) })
}

/// Moves the canvases that show animations on to the frame it is time
/// for. All that show the same animation are in step.
pub(super) fn animate(time: Res<Time>, mut films: Query<&mut Film>, mut materials: ResMut<Assets<RoomMaterial>>) {
    for mut film in &mut films {
        let frame = film.reel.frame_at(time.elapsed_secs());
        if frame == film.frame {
            continue;
        }
        film.frame = frame;
        if let Some(mut material) = materials.get_mut(&film.material) {
            material.base.uv_transform = film.reel.uv(frame);
        }
    }
}

/// Puts the images that have been decoded on their canvases, and starts
/// decoding the next ones.
#[allow(clippy::too_many_arguments)]
pub(super) fn load(
    mut commands: Commands,
    mut loads: ResMut<Loads>,
    explorer: Res<Explorer>,
    player: Single<&Transform, With<Player>>,
    waiting: Query<(Entity, &Canvas), Without<Asked>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<RoomMaterial>>,
    windows: Res<ClipWindows>,
    shadows: Res<ShadowMaps>,
) {
    let _timing = crate::perf::span("pictures::load");
    loads.0.retain_mut(|(canvas, task)| {
        let Some(loaded) = block_on(poll_once(task)) else {
            return true;
        };
        // What can't be shown stays blank. The canvas may be gone by now.
        if let Some(Loaded { image, reel }) = loaded {
            let material = materials.add(RoomMaterial {
                base: StandardMaterial {
                    base_color_texture: Some(images.add(image)),
                    perceptual_roughness: 0.9,
                    uv_transform: reel.as_ref().map_or(default(), |reel| reel.uv(0)),
                    ..default()
                },
                extension: PortalClip { windows: windows.buffer.clone(), shadows: shadows.buffer.clone() },
            });
            let mut canvas = commands.entity(*canvas);
            canvas.try_insert(MeshMaterial3d(material.clone()));
            if let Some(reel) = reel {
                canvas.try_insert(Film { reel, frame: 0, material });
            }
        }
        false
    });

    let room_left = LOADS_AT_ONCE.saturating_sub(loads.0.len());
    if room_left == 0 || waiting.is_empty() {
        return;
    }
    let mut next: Vec<(f32, Entity, &Canvas)> = waiting
        .iter()
        .filter_map(|(entity, canvas)| {
            let place = explorer.places.get(&canvas.room)?;
            let distance = place.apply(canvas.at).distance(player.translation);
            (distance <= LOAD_RANGE || canvas.room == explorer.current).then_some((distance, entity, canvas))
        })
        .collect();
    next.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, entity, canvas) in next.into_iter().take(room_left) {
        let (path, pixels) = (canvas.path.clone(), canvas.pixels);
        loads.0.push((entity, AsyncComputeTaskPool::get().spawn(async move { decode(path, pixels) })));
        commands.entity(entity).try_insert(Asked);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imageview::{DEFAULT_DELAY, MAX_FRAMES};

    /// A GIF of `frames` frames, each `delay_ms` long, the first red and
    /// the others blue.
    fn gif(frames: usize, delay_ms: u32) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for i in 0..frames {
            let colour = if i == 0 { [255, 0, 0, 255] } else { [0, 0, 255, 255] };
            let picture = image::RgbaImage::from_pixel(40, 20, image::Rgba(colour));
            let delay = image::Delay::from_numer_denom_ms(delay_ms, 1);
            encoder.encode_frame(image::Frame::from_parts(picture, 0, 0, delay)).unwrap();
        }
        drop(encoder);
        bytes
    }

    /// An animated GIF's frames are laid out in a grid, in order, each
    /// with its time; a still one is an image like any other.
    #[test]
    fn animated_gifs_become_reels() {
        assert!(decode_frames(&gif(1, 100), 320).is_none());
        let Loaded { image, reel } = decode_frames(&gif(5, 200), 320).unwrap();
        let reel = reel.unwrap();
        assert_eq!((reel.columns, reel.rows, reel.cell), (3, 2, UVec2::new(40, 20)));
        assert_eq!((image.width(), image.height()), (120, 40));
        assert!(reel.ends.iter().zip([0.2, 0.4, 0.6, 0.8, 1.0]).all(|(a, b)| (a - b).abs() < 1e-4));
        // The first cell is the red frame, the others blue.
        let data = image.data.as_ref().unwrap();
        let pixel = |x: usize, y: usize| &data[(y * 120 + x) * 4..][..3];
        assert!(pixel(5, 5)[0] > 200 && pixel(45, 5)[2] > 200 && pixel(45, 25)[2] > 200);
        // Round and round.
        for (secs, frame) in [(0.0, 0), (0.19, 0), (0.21, 1), (0.99, 4), (1.01, 0), (2.45, 2)] {
            assert_eq!(reel.frame_at(secs), frame, "{secs}");
        }
        // Each frame's part of the image is inside its cell.
        for frame in 0..5 {
            let uv = reel.uv(frame);
            let (lo, hi) = (uv.transform_point2(Vec2::ZERO), uv.transform_point2(Vec2::ONE));
            let cell = Vec2::new((frame % 3) as f32 / 3.0, (frame / 3) as f32 / 2.0);
            assert!(lo.cmpgt(cell).all() && hi.cmplt(cell + Vec2::new(1.0 / 3.0, 0.5)).all());
        }
        // Frames are downscaled, and too many are thinned out, keeping
        // the time the whole takes; no delay means a tenth of a second.
        let Loaded { image, reel } = decode_frames(&gif(MAX_FRAMES + 20, 0), 10).unwrap();
        let reel = reel.unwrap();
        assert_eq!(reel.cell, UVec2::new(10, 5));
        assert_eq!(reel.ends.len(), (MAX_FRAMES + 20).div_ceil(2));
        assert!((reel.ends.last().unwrap() - (MAX_FRAMES + 20) as f32 * DEFAULT_DELAY).abs() < 1e-2);
        assert_eq!(image.width(), reel.columns * 10);
    }
}

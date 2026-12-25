//! The framed pictures that image files are (see `layout::Picture`): the
//! frame is part of the room's own geometry, as are the stands that some
//! hang on, the canvas an entity of its
//! own, blank until its image has been read and decoded (in the
//! background, read-only), which is done only for the pictures of the room
//! the player is in and those nearby, the nearest first. The images go
//! with the room when it is despawned.

use bevy::image::ImageSampler;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};

use super::*;
use crate::imageview;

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
pub(super) struct Loads(Vec<(Entity, Task<Option<Image>>)>);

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

/// Reads and decodes the image at `path`, as a texture: opaque, since the
/// canvas is.
fn decode(path: PathBuf, pixels: u32) -> Option<Image> {
    let (mut rgba, original) = imageview::load_rgba(&path, pixels).ok()?;
    for pixel in rgba.pixels_mut() {
        let alpha = pixel[3] as f32 / 255.0;
        for (c, ground) in GROUND.iter().enumerate() {
            pixel[c] = (pixel[c] as f32 * alpha + ground * (1.0 - alpha)).round() as u8;
        }
        pixel[3] = 255;
    }
    let (width, height) = rgba.dimensions();
    let mut image = Image::new(
        Extent3d { width, height, depth_or_array_layers: 1 },
        TextureDimension::D2,
        rgba.into_raw(),
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    );
    if original.max_element() < CRISP_BELOW {
        image.sampler = ImageSampler::nearest();
    }
    Some(image)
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
    loads.0.retain_mut(|(canvas, task)| {
        let Some(image) = block_on(poll_once(task)) else {
            return true;
        };
        // What can't be shown stays blank. The canvas may be gone by now.
        if let Some(image) = image {
            let material = materials.add(RoomMaterial {
                base: StandardMaterial {
                    base_color_texture: Some(images.add(image)),
                    perceptual_roughness: 0.9,
                    ..default()
                },
                extension: PortalClip { windows: windows.buffer.clone(), shadows: shadows.buffer.clone() },
            });
            commands.entity(*canvas).try_insert(MeshMaterial3d(material));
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

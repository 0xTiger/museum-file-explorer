//! The glTF models that stand on plinths (see `layout::Model`): the plinth
//! is part of the room's own geometry, the model on it an entity of its
//! own with nothing to show until its file has been read (in the
//! background, read-only, by Bevy's glTF loader, with whatever buffers
//! and textures the file refers to), which is done only for the models of
//! the room the player is in and those nearby, the nearest first. The
//! models go with the room when it is despawned.
//!
//! A model is shown as its file has it, but for three things. It is made
//! as large as fits on its plinth (see `layout::MODEL_BOX`), standing in
//! the middle of it. Its materials are remade as the room's own kind, so
//! it is lit by the room's lamps and only drawn where the room is seen
//! (see `portal_clip.wesl`). And its cameras, lights and animations are
//! left out: it stands as it is posed in the file.
//!
//! The floor of a sculpture hall, which is all plinths, is made here too.

use bevy::asset::{LoadState, RecursiveDependencyLoadState};
use bevy::camera::primitives::Aabb as Bounds;
use bevy::gltf::{Gltf, GltfLoaderSettings};
use bevy::world_serialization::WorldInstanceReady;

use super::*;

/// Set in the `MeshTag` of a model's meshes, beside their room's window
/// slot: the alpha of their colours means nothing but how opaque they are
/// (see `portal_clip.wesl`, which must have the same).
pub(super) const PLAIN_TAG: u32 = 1 << 31;
/// How many models are read at a time.
const LOADS_AT_ONCE: usize = 2;
/// Models further from the player than this aren't read, unless they are
/// in the room the player is in.
const LOAD_RANGE: f32 = 30.0;
/// Side of a square of a sculpture hall's floor, about.
const SQUARE: f32 = 1.0;
/// A sculpture hall wider than this has a ring of lamps as well as the row
/// down its middle, which are so far apart round it, about.
const RING_FROM: f32 = 14.0;
const RING_PITCH: f32 = 9.0;
const MAX_RING_LIGHTS: usize = 16;

/// What a model is shown on: the top of its plinth.
#[derive(Component)]
pub(super) struct Stand {
    path: PathBuf,
    room: PathBuf,
    /// The middle of the plinth's top, in its room.
    top: Transform,
    /// The room's window slot.
    slot: u32,
}

/// On a stand whose model is shown, being read, or can't be.
#[derive(Component)]
pub(super) struct Asked;

/// On a stand whose model is being read.
#[derive(Component)]
pub(super) struct Loading(Handle<Gltf>);

/// The floor of a sculpture hall from (`x0`, `z0`) to (`x1`, `z1`), which
/// is under its walls: squares of pale and of dark marble by turns, a
/// whole number of them from wall to wall either way.
pub(super) fn floor(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, (x0, z0): (f32, f32), (x1, z1): (f32, f32)) {
    let (hw, d) = (l.width / 2.0, l.depth);
    let (across, along) = ((l.width / SQUARE).round().max(1.0) as usize, (d / SQUARE).round().max(1.0) as usize);
    // Where square `i` of `n` starts, between `from` and `to`; the first
    // and the last reach on under the walls, as far as `low` and `high`.
    let edge = |i: usize, n: usize, from: f32, to: f32, low: f32, high: f32| match i {
        0 => low,
        i if i == n => high,
        i => from + (to - from) * i as f32 / n as f32,
    };
    for i in 0..across {
        for j in 0..along {
            let mat = if (i + j) % 2 == 0 { &assets.marble_pale } else { &assets.marble_dark };
            b.block(
                Vec3::new(edge(i, across, -hw, hw, x0, x1), -0.1, edge(j, along, -d, 0.0, z0, z1)),
                Vec3::new(edge(i + 1, across, -hw, hw, x0, x1), 0.0, edge(j + 1, along, -d, 0.0, z0, z1)),
                mat,
                false,
            );
        }
    }
}

/// The ring of lamps in the ceiling (at `top`) of a sculpture hall too
/// wide for the row down its middle to light, between that row's lamps.
pub(super) fn lamps(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, top: f32) {
    use std::f32::consts::{PI, TAU};
    if !l.sculpture || l.width <= RING_FROM {
        return;
    }
    let radius = l.width / 3.0;
    let count = ((TAU * radius / RING_PITCH).round() as usize).clamp(4, MAX_RING_LIGHTS);
    let ring = RingLight {
        centre: Vec3::new(0.0, 0.0, -l.depth / 2.0),
        count,
        radius,
        height: top - 0.4,
        first: PI / count as f32,
    };
    for i in 0..count {
        let at = ring.at(i);
        b.block(Vec3::new(at.x - 0.35, top - 0.08, at.z - 0.35), Vec3::new(at.x + 0.35, top, at.z + 0.35), &assets.lamp, false);
    }
    b.ring = Some(ring);
}

/// A model's plinth: a block of marble on a foot, under a slab.
pub(super) fn plinth(b: &mut Builder, assets: &Assets3d, model: &Model) {
    let (h, top) = (MODEL_PLINTH_HALF, MODEL_PLINTH_H);
    for (half, y0, y1) in [(h, 0.0, 0.12), (h - 0.07, 0.12, top - 0.1), (h, top - 0.1, top)] {
        b.block_in(model.place, Vec3::new(-half, y0, -half), Vec3::new(half, y1, half), &assets.marble, false);
    }
    // The model is not to be walked through either.
    b.solid_in(model.place, Vec3::new(-h, 0.0, -h), Vec3::new(h, top + MODEL_BOX.y, h));
}

/// The box round a model and its plinth, in the model's own frame.
pub(super) fn bounds() -> (Vec3, Vec3) {
    let half = (MODEL_BOX.x / 2.0).max(MODEL_PLINTH_HALF);
    (Vec3::new(-half, 0.0, -half), Vec3::new(half, MODEL_PLINTH_H + MODEL_BOX.y, half))
}

/// The stands of a room's models, under `parent` (the room's meshes).
pub(super) fn spawn(commands: &mut Commands, l: &RoomLayout, parent: Entity, slot: u32) {
    commands.entity(parent).with_children(|p| {
        for model in &l.models {
            let top = model.place.compose(Place::new(Vec3::Y * MODEL_PLINTH_H, 0)).transform();
            p.spawn((
                top,
                // Nothing to see until the model is there, and dressed.
                Visibility::Hidden,
                Stand { path: model.entry.path.clone(), room: l.path.clone(), top, slot },
            ));
        }
    });
}

/// Puts the models that have been read on their stands, and starts reading
/// the next ones.
pub(super) fn load(
    mut commands: Commands,
    server: Res<AssetServer>,
    gltfs: Res<Assets<Gltf>>,
    explorer: Res<Explorer>,
    player: Single<&Transform, With<Player>>,
    waiting: Query<(Entity, &Stand), Without<Asked>>,
    loading: Query<(Entity, &Stand, &Loading)>,
) {
    let _timing = crate::perf::span("models::load");
    let mut busy = 0;
    for (entity, stand, Loading(handle)) in &loading {
        // What can't be read leaves its plinth bare.
        let failed = matches!(server.load_state(handle), LoadState::Failed(_));
        // Shown once its textures are there too, or are known not to be
        // coming.
        let settled = matches!(
            server.recursive_dependency_load_state(handle),
            RecursiveDependencyLoadState::Loaded | RecursiveDependencyLoadState::Failed(_)
        );
        let gltf = gltfs.get(handle).filter(|_| settled);
        if gltf.is_none() && !failed {
            busy += 1;
            continue;
        }
        crate::perf::log(|| format!("read model {}: {}", stand.path.display(), if failed { "failed" } else { "done" }));
        let mut stand = commands.entity(entity);
        stand.try_remove::<Loading>();
        // The scene the file says is to be shown, or its first. The stand
        // may be gone by now.
        if let Some(scene) = gltf.and_then(|g| g.default_scene.clone().or_else(|| g.scenes.first().cloned())) {
            stand.try_insert(WorldAssetRoot(scene));
        }
    }

    let room_left = LOADS_AT_ONCE.saturating_sub(busy);
    if room_left == 0 || waiting.is_empty() {
        return;
    }
    let mut next: Vec<(f32, Entity, &Stand)> = waiting
        .iter()
        .filter_map(|(entity, stand)| {
            let place = explorer.places.get(&stand.room)?;
            let distance = place.apply(stand.top.translation).distance(player.translation);
            (distance <= LOAD_RANGE || stand.room == explorer.current).then_some((distance, entity, stand))
        })
        .collect();
    next.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, entity, stand) in next.into_iter().take(room_left) {
        // The path as it is, whatever is in the name: not a path with a
        // label after a `#`, or in another source before a `://`.
        let handle = server
            .load_builder()
            .with_settings(|settings: &mut GltfLoaderSettings| {
                settings.load_cameras = false;
                settings.load_lights = false;
                settings.load_animations = false;
            })
            .load(stand.path.clone());
        commands.entity(entity).try_insert((Asked, Loading(handle)));
    }
}

/// How large a model whose parts take up `min` to `max` is to be made, to
/// fit in `MODEL_BOX`, and where the middle of what it stands on is.
/// `None` if there is nothing to it.
fn fit(min: Vec3, max: Vec3) -> Option<(f32, Vec3)> {
    let size = max - min;
    let scale = [MODEL_BOX.x / size.x.max(size.z), MODEL_BOX.y / size.y]
        .into_iter()
        .filter(|s| s.is_finite() && *s > 0.0)
        .reduce(f32::min)?;
    let foot = Vec3::new((min.x + max.x) / 2.0, min.y, (min.z + max.z) / 2.0);
    foot.is_finite().then_some((scale, foot))
}

/// Once a model's scene is on its stand: gives its meshes materials of
/// the room's kind in place of their own, and the room's window slot,
/// makes it the size that fits on the plinth, and shows it.
#[allow(clippy::too_many_arguments)]
pub(super) fn dress(
    ready: On<WorldInstanceReady>,
    mut commands: Commands,
    mut stands: Query<(&Stand, &mut Transform, &mut Visibility)>,
    children: Query<&Children>,
    nodes: Query<(&Transform, &ChildOf), Without<Stand>>,
    parts: Query<(Option<&Bounds>, Option<&MeshMaterial3d<StandardMaterial>>), With<Mesh3d>>,
    standard: Res<Assets<StandardMaterial>>,
    mut materials: ResMut<Assets<RoomMaterial>>,
    windows: Res<ClipWindows>,
    shadows: Res<ShadowMaps>,
) {
    let root = ready.entity;
    let Ok((stand, mut transform, mut visibility)) = stands.get_mut(root) else {
        return;
    };
    // Where a part is on the stand, by way of all it hangs from.
    let on_stand = |mut entity: Entity| {
        let mut matrix = Mat4::IDENTITY;
        while entity != root {
            let (tf, parent) = nodes.get(entity).ok()?;
            matrix = tf.to_matrix() * matrix;
            entity = parent.parent();
        }
        Some(matrix)
    };
    let (mut min, mut max) = (Vec3::MAX, Vec3::MIN);
    // A material of the file's is remade once, for all the meshes of it.
    let mut remade: HashMap<AssetId<StandardMaterial>, Mat> = HashMap::new();
    for part in children.iter_descendants(root) {
        let Ok((bounds, material)) = parts.get(part) else {
            continue;
        };
        if let (Some(bounds), Some(matrix)) = (bounds, on_stand(part)) {
            let (centre, half) = (Vec3::from(bounds.center), Vec3::from(bounds.half_extents));
            for corner in 0..8 {
                let sign = Vec3::new((corner & 1) as f32, (corner >> 1 & 1) as f32, (corner >> 2) as f32) * 2.0 - 1.0;
                let at = matrix.transform_point3(centre + half * sign);
                (min, max) = (min.min(at), max.max(at));
            }
        }
        let Some(base) = material.and_then(|m| Some((m.id(), standard.get(&m.0)?))) else {
            continue;
        };
        let material = remade.entry(base.0).or_insert_with(|| {
            materials.add(RoomMaterial {
                base: base.1.clone(),
                extension: PortalClip { windows: windows.buffer.clone(), shadows: shadows.buffer.clone() },
            })
        });
        commands
            .entity(part)
            .remove::<MeshMaterial3d<StandardMaterial>>()
            .insert((MeshMaterial3d(material.clone()), MeshTag::new(stand.slot | PLAIN_TAG)));
    }
    let Some((scale, foot)) = fit(min, max) else {
        return;
    };
    *transform = stand.top * Transform::from_translation(-foot * scale).with_scale(Vec3::splat(scale));
    *visibility = Visibility::Inherited;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model is made as large as fits in the box over its plinth, wide
    /// or high as it may be, and stands on the middle of what is under it.
    #[test]
    fn models_are_fitted_to_their_plinths() {
        // Wide and low; high and thin; flat; nothing at all.
        let (scale, foot) = fit(Vec3::new(-4.0, 1.0, -1.0), Vec3::new(0.0, 2.0, 1.0)).unwrap();
        assert_eq!((scale, foot), (MODEL_BOX.x / 4.0, Vec3::new(-2.0, 1.0, 0.0)));
        let (scale, _) = fit(Vec3::ZERO, Vec3::new(0.1, 5.0, 0.2)).unwrap();
        assert_eq!(scale, MODEL_BOX.y / 5.0);
        let (scale, _) = fit(Vec3::ZERO, Vec3::new(0.0, 0.002, 0.0)).unwrap();
        assert_eq!(scale, MODEL_BOX.y / 0.002);
        assert!(fit(Vec3::ZERO, Vec3::ZERO).is_none());
        assert!(fit(Vec3::MAX, Vec3::MIN).is_none());
    }
}

//! First-person walking, mouse look, collision and interaction.

use std::f32::consts::PI;
use std::path::PathBuf;

use bevy::input::mouse::AccumulatedMouseMotion;
use bevy::prelude::*;
use bevy::window::{CursorGrabMode, CursorOptions, PresentMode, PrimaryWindow};

use crate::config::Config;
use crate::fsread::{self, EntryKind};
use crate::gitlog;
use crate::audioview::AudioPreview;
use crate::imageview::ImagePreview;
use crate::pdfview::PdfPreview;
use crate::videoview::VideoPreview;
use crate::layout::{CORRIDOR_LEN, Place};
use crate::world::{Explorer, Ground, InteractKind, Interactable, Nearby, RoomGeom, Solids, VisibleRooms, entrance_pose};

pub const EYE_HEIGHT: f32 = 1.7;
const RADIUS: f32 = 0.3;
/// Highest step the player walks up without being blocked.
const STEP: f32 = 0.6;
/// Height of the player's head above their feet, for collisions.
const HEAD: f32 = 1.9;
const WALK_SPEED: f32 = 7.5;
const SPRINT_MULT: f32 = 2.0;
/// Longest single movement step; well under half the thinnest solid's
/// width plus the player's diameter (a 0.1 railing: (0.1 + 0.6) / 2).
const MAX_SUBSTEP: f32 = 0.1;
/// Radians turned per unit the mouse moves, at the config file's
/// `mouse_sensitivity` of 1.
const MOUSE_SENSITIVITY: f32 = 0.0025;
const REACH: f32 = 6.0;

pub struct PlayerPlugin;

impl Plugin for PlayerPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<LookTarget>()
            .init_resource::<Preview>()
            .add_systems(Startup, spawn_player)
            // Also the first time, and after a reload (see `hotkeys`).
            .add_systems(Update, apply_config.run_if(resource_changed::<Config>))
            .add_systems(
                Update,
                (
                    cursor_grab,
                    mouse_look,
                    movement,
                    hotkeys,
                    find_look_target,
                    interact,
                    unseal,
                    highlight_target,
                )
                    .chain()
                    .in_set(PlayerSystems)
                    .before(crate::world::WorldSystems),
            );
    }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PlayerSystems;

#[derive(Component, Default)]
pub struct Player {
    pub yaw: f32,
    pub pitch: f32,
}

impl Player {
    fn set_pose(&mut self, tf: &mut Transform, pos: Vec3, yaw: f32) {
        self.yaw = yaw;
        self.pitch = 0.0;
        tf.translation = pos;
        tf.rotation = Quat::from_euler(EulerRot::YXZ, yaw, 0.0, 0.0);
    }
}

/// The interactable the crosshair is currently on.
#[derive(Resource, Default)]
pub struct LookTarget(pub Option<Entity>);

/// The file currently shown in the preview panel.
#[derive(Resource, Default)]
pub struct Preview(pub Option<(PathBuf, String)>);

fn spawn_player(mut commands: Commands, config: Res<Config>) {
    let (pos, yaw) = entrance_pose(Place::IDENTITY);
    commands.spawn((
        Player { yaw, pitch: 0.0 },
        Camera3d::default(),
        Projection::Perspective(PerspectiveProjection {
            fov: config.fov.to_radians(),
            ..default()
        }),
        Transform::from_translation(pos).with_rotation(Quat::from_rotation_y(yaw)),
    ));
}

fn cursor_grab(
    mut cursor: Single<&mut CursorOptions, With<PrimaryWindow>>,
    mouse: Res<ButtonInput<MouseButton>>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    if mouse.just_pressed(MouseButton::Left) && cursor.grab_mode == CursorGrabMode::None {
        cursor.grab_mode = CursorGrabMode::Locked;
        cursor.visible = false;
    }
    if keys.just_pressed(KeyCode::Escape) {
        cursor.grab_mode = CursorGrabMode::None;
        cursor.visible = true;
    }
}

/// Puts the config file's field of view and vsync into effect.
fn apply_config(
    config: Res<Config>,
    mut projection: Single<&mut Projection, With<Player>>,
    mut window: Single<&mut Window, With<PrimaryWindow>>,
) {
    if let Projection::Perspective(p) = &mut **projection {
        p.fov = config.fov.to_radians();
    }
    // Only if it differs: setting it has the surface made again.
    let mode = present_mode(config.vsync);
    if window.present_mode != mode {
        window.present_mode = mode;
    }
}

/// How frames are presented with vsync on or off.
pub fn present_mode(vsync: bool) -> PresentMode {
    if vsync { PresentMode::AutoVsync } else { PresentMode::AutoNoVsync }
}

fn mouse_look(
    motion: Res<AccumulatedMouseMotion>,
    config: Res<Config>,
    cursor: Single<&CursorOptions, With<PrimaryWindow>>,
    mut player: Single<(&mut Transform, &mut Player)>,
) {
    if cursor.grab_mode == CursorGrabMode::None || motion.delta == Vec2::ZERO {
        return;
    }
    let (tf, p) = &mut *player;
    let turn = MOUSE_SENSITIVITY * config.mouse_sensitivity;
    p.yaw -= motion.delta.x * turn;
    p.pitch = (p.pitch - motion.delta.y * turn).clamp(-1.54, 1.54);
    tf.rotation = Quat::from_euler(EulerRot::YXZ, p.yaw, p.pitch, 0.0);
}

fn movement(
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    // Only rooms next to the current one: others may overlap it.
    solids: Query<&Solids, With<Nearby>>,
    ground: Query<&Ground, With<Nearby>>,
    mut player: Single<(&mut Transform, &Player)>,
) {
    let (tf, p) = &mut *player;

    let forward = Vec3::new(-p.yaw.sin(), 0.0, -p.yaw.cos());
    let right = Vec3::new(-forward.z, 0.0, forward.x);
    let mut dir = Vec3::ZERO;
    if keys.any_pressed([KeyCode::KeyW, KeyCode::ArrowUp]) {
        dir += forward;
    }
    if keys.any_pressed([KeyCode::KeyS, KeyCode::ArrowDown]) {
        dir -= forward;
    }
    if keys.any_pressed([KeyCode::KeyD, KeyCode::ArrowRight]) {
        dir += right;
    }
    if keys.any_pressed([KeyCode::KeyA, KeyCode::ArrowLeft]) {
        dir -= right;
    }

    let mut speed = WALK_SPEED;
    if keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]) {
        speed *= SPRINT_MULT;
    }
    // Clamp the timestep so a slow frame can't move the player too far.
    let dt = time.delta_secs().min(1.0 / 30.0);
    let delta = dir.normalize_or_zero() * speed * dt;
    // Move in sub-steps no longer than MAX_SUBSTEP: the push-out below picks
    // the nearest face of a box, so a single step reaching past the middle of
    // a thin solid (a railing, a stairwell wall) would push the player out
    // the far side.
    let steps = (delta.length() / MAX_SUBSTEP).ceil().max(1.0);
    let step = delta / steps;
    let mut pos = tf.translation;
    for _ in 0..steps as usize {
        pos = move_step(pos + step, &solids, &ground);
    }
    tf.translation = pos;
}

/// Resolves one small movement step: pushes the player at `pos` (the eye)
/// out of solids, then stands them on the ground below.
fn move_step(
    mut pos: Vec3,
    solids: &Query<&Solids, With<Nearby>>,
    ground: &Query<&Ground, With<Nearby>>,
) -> Vec3 {
    let feet = pos.y - EYE_HEIGHT;
    // Push the player out of anything solid at their height (two passes
    // handle corners). Each solid is a box in a frame of its own, which
    // needn't be square to the world.
    for _ in 0..2 {
        for s in solids.iter().flat_map(|s| s.0.iter()) {
            let local = s.frame.to_local(pos);
            let feet = local.y - EYE_HEIGHT;
            if s.max.y <= feet + STEP || s.min.y >= feet + HEAD {
                continue;
            }
            let min = s.min.xz() - RADIUS;
            let max = s.max.xz() + RADIUS;
            let xz = local.xz();
            if xz.x > min.x && xz.x < max.x && xz.y > min.y && xz.y < max.y {
                let pushes = [
                    (xz.x - min.x, Vec2::new(min.x, xz.y)),
                    (max.x - xz.x, Vec2::new(max.x, xz.y)),
                    (xz.y - min.y, Vec2::new(xz.x, min.y)),
                    (max.y - xz.y, Vec2::new(xz.x, max.y)),
                ];
                let (_, out) = pushes
                    .into_iter()
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .unwrap();
                let out = s.frame.apply(Vec3::new(out.x, local.y, out.y));
                pos.x = out.x;
                pos.z = out.z;
            }
        }
    }
    // Stand on the highest surface within a step of the feet (stairs and
    // floors). Off every surface (e.g. before a corridor has loaded), keep
    // the current height.
    let ground = ground
        .iter()
        .flat_map(|g| g.heights_at(pos))
        .filter(|h| *h <= feet + STEP)
        .reduce(f32::max);
    pos.y = ground.unwrap_or(feet) + EYE_HEIGHT;
    pos
}

fn hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    mut explorer: ResMut<Explorer>,
    mut config: ResMut<Config>,
    mut preview: ResMut<Preview>,
    mut player: Single<(&mut Transform, &mut Player)>,
) {
    let (tf, p) = &mut *player;

    if keys.just_pressed(KeyCode::KeyQ) {
        preview.0 = None;
    }

    // Shortcut: step back out into the parent room.
    if keys.just_pressed(KeyCode::Backspace) {
        let cur = explorer.current.clone();
        if let (Some(parent), Some(cur_place)) = (cur.parent(), explorer.places.get(&cur).copied())
            && explorer.places.contains_key(parent)
        {
            // Through the middle of the entrance, which needn't be the
            // room's own middle where it is an open join.
            let x = explorer
                .cached_layout(&cur)
                .and_then(|l| l.entrance)
                .map_or(0.0, |(x0, x1)| (x0 + x1) / 2.0);
            let pos = cur_place.apply(Vec3::new(x, EYE_HEIGHT, CORRIDOR_LEN + 1.2));
            p.set_pose(tf, pos, cur_place.yaw() + PI);
            explorer.set_current(parent.to_path_buf());
        }
    }

    if keys.just_pressed(KeyCode::KeyJ) {
        explorer.show_hidden = !explorer.show_hidden;
        // Kept for the next time (see `config.rs`).
        config.set_show_hidden(explorer.show_hidden);
        explorer.reload();
    }

    if keys.just_pressed(KeyCode::KeyR) {
        // The config file too, in case it has been edited.
        *config = Config::load();
        crate::fsread::set_excluded(config.exclude.clone());
        explorer.show_hidden = config.show_hidden;
        explorer.reload();
    }

    if keys.just_pressed(KeyCode::Home)
        && let Some(home) = std::env::home_dir()
    {
        explorer.restart(home.canonicalize().unwrap_or(home));
        let (pos, yaw) = entrance_pose(Place::IDENTITY);
        p.set_pose(tf, pos, yaw);
        preview.0 = None;
    }
}

/// Ray / axis-aligned box intersection; returns the distance along the ray.
fn ray_aabb(origin: Vec3, dir: Vec3, min: Vec3, max: Vec3) -> Option<f32> {
    let inv = dir.recip();
    let t1 = (min - origin) * inv;
    let t2 = (max - origin) * inv;
    let tmin = t1.min(t2).max_element();
    let tmax = t1.max(t2).min_element();
    (tmax >= tmin.max(0.0)).then_some(tmin.max(0.0))
}

fn find_look_target(
    camera: Single<&Transform, With<Player>>,
    items: Query<(Entity, &Interactable, &ChildOf)>,
    nearby: Query<&RoomGeom, With<Nearby>>,
    visible: Res<VisibleRooms>,
    mut target: ResMut<LookTarget>,
) {
    let origin = camera.translation;
    let dir = camera.forward().as_vec3();
    target.0 = items
        .iter()
        // Only rooms next to the current one, and of those only the ones
        // that show in the middle of the screen: others may overlap them.
        .filter(|(_, i, room)| {
            nearby.get(room.parent()).is_ok_and(|geom| visible.shows(&geom.0, Vec2::ZERO))
                && i.bounds.distance_xz(origin) <= REACH
        })
        .filter_map(|(e, i, _)| {
            // In the box's own frame, where it is square to the axes.
            let frame = i.bounds.frame;
            ray_aabb(frame.to_local(origin), frame.unrotate(dir), i.bounds.min, i.bounds.max).map(|t| (e, t))
        })
        .filter(|(_, t)| *t <= REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(e, _)| e);
}

fn interact(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    cursor: Single<&CursorOptions, With<PrimaryWindow>>,
    target: Res<LookTarget>,
    items: Query<&Interactable>,
    mut preview: ResMut<Preview>,
    mut image: ResMut<ImagePreview>,
    mut audio: ResMut<AudioPreview>,
    mut video: ResMut<VideoPreview>,
    mut pdf: ResMut<PdfPreview>,
) {
    // The click that captures the mouse should not also open a book.
    let clicked = mouse.just_pressed(MouseButton::Left) && cursor.grab_mode != CursorGrabMode::None;
    if !(clicked || keys.any_just_pressed([KeyCode::KeyE, KeyCode::Enter])) {
        return;
    }
    let Some(item) = target.0.and_then(|e| items.get(e).ok()) else {
        return;
    };
    if item.kind == InteractKind::Doorway {
        return;
    }
    let entry = &item.entry;
    // What a unit of the engine room opens is a file in its process's folder.
    let opens = if item.kind == InteractKind::Process { entry.path.join("status") } else { entry.path.clone() };
    let already_open = preview.0.as_ref().is_some_and(|(p, _)| *p == opens);
    // On a sealed book that is open, E is held to unseal it (see `unseal`)
    // and so doesn't close it.
    if already_open && keys.just_pressed(KeyCode::KeyE) && preview.0.as_ref().is_some_and(|(_, text)| text == fsread::SEALED_NOTICE) {
        return;
    }
    preview.0 = if already_open {
        None
    } else if item.kind == InteractKind::Commit {
        Some((entry.path.clone(), gitlog::show(&entry.path)))
    } else if item.kind == InteractKind::Process {
        // The kernel's own account of the process, kept up to date while
        // it is open (see `fsread::is_live`).
        let text = fsread::preview(&opens);
        Some((opens, text))
    } else if entry.kind == EntryKind::File && fsread::is_secret(&entry.name) {
        // Not read until it is unsealed.
        Some((entry.path.clone(), fsread::SEALED_NOTICE.into()))
    } else if entry.kind == EntryKind::File && fsread::is_image(&entry.name) {
        image.start(entry.path.clone());
        Some((entry.path.clone(), "loading image...".into()))
    } else if entry.kind == EntryKind::File && fsread::is_video(&entry.name) {
        // The picture, and what there is of sound that can be played.
        video.start(entry.path.clone());
        audio.start_quiet(entry.path.clone());
        Some((entry.path.clone(), "loading video...".into()))
    } else if entry.kind == EntryKind::File && fsread::is_audio(&entry.name) {
        audio.start(entry.path.clone());
        Some((entry.path.clone(), "loading audio...".into()))
    } else if entry.kind == EntryKind::File && fsread::is_pdf(&entry.name) {
        pdf.start(entry.path.clone());
        Some((entry.path.clone(), "loading PDF...".into()))
    } else if entry.kind == EntryKind::File {
        Some((entry.path.clone(), fsread::preview(&entry.path)))
    } else if entry.broken_link {
        Some((entry.path.clone(), fsread::broken_link_preview(&entry.path)))
    } else if fsread::device(&entry.path).is_some() {
        // Filled in, and kept changing, by `noise::stream_devices`;
        // `/dev/null` has nothing to show and stays empty.
        Some((entry.path.clone(), String::new()))
    } else {
        Some((
            entry.path.clone(),
            "<special file (device, socket, pipe or broken link) - not read>".into(),
        ))
    };
}

/// How long E is held to unseal a file of secrets.
const UNSEAL_HOLD: f32 = 0.6;

/// Reads the sealed file in the preview once E has been held for a while.
fn unseal(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut preview: ResMut<Preview>, mut held: Local<f32>) {
    let sealed = preview.0.as_ref().filter(|(_, text)| text == fsread::SEALED_NOTICE).map(|(path, _)| path.clone());
    let Some(path) = sealed.filter(|_| keys.pressed(KeyCode::KeyE)) else {
        *held = 0.0;
        return;
    };
    *held += time.delta_secs();
    if *held >= UNSEAL_HOLD {
        *held = 0.0;
        let text = fsread::preview(&path);
        preview.0 = Some((path, text));
    }
}

fn highlight_target(mut gizmos: Gizmos, target: Res<LookTarget>, items: Query<&Interactable>) {
    if let Some(item) = target.0.and_then(|e| items.get(e).ok())
        && item.kind != InteractKind::Doorway
    {
        let b = item.bounds;
        let tf = Transform::from_translation(b.center())
            .with_rotation(b.frame.rotation())
            .with_scale(b.size() + 0.01);
        gizmos.cube(tf, Color::srgb(1.0, 0.95, 0.4));
    }
}

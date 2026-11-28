//! Debug view, toggled with P: outlines the doorways the visibility pass
//! looked through this frame and shows the frame rate and how many rooms are
//! loaded and drawn.

use bevy::prelude::*;

use crate::world::PortalDebug;

const DOORWAY_INTO_ROOM: Color = Color::srgb(1.0, 0.95, 0.4);
const DOORWAY_INTO_CORRIDOR: Color = Color::srgb(0.3, 0.85, 1.0);

pub struct DebugPlugin;

impl Plugin for DebugPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_panel).add_systems(
            Update,
            (toggle, (draw_doorways, update_panel))
                .chain()
                .after(crate::world::WorldSystems),
        );
    }
}

#[derive(Component)]
struct DebugPanel;

fn setup_panel(mut commands: Commands) {
    commands.spawn((
        DebugPanel,
        Text::new(""),
        TextFont::from_font_size(13.0),
        TextColor(Color::WHITE),
        BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.65)),
        Node {
            position_type: PositionType::Absolute,
            // Above the help hint at the bottom centre.
            bottom: Val::Px(40.0),
            left: Val::Px(10.0),
            padding: UiRect::all(Val::Px(8.0)),
            ..default()
        },
        Visibility::Hidden,
        GlobalZIndex(10),
    ));
}

fn toggle(
    keys: Res<ButtonInput<KeyCode>>,
    mut debug: ResMut<PortalDebug>,
    mut panel: Single<&mut Visibility, With<DebugPanel>>,
) {
    if keys.just_pressed(KeyCode::KeyP) {
        debug.on = !debug.on;
        **panel = if debug.on { Visibility::Inherited } else { Visibility::Hidden };
    }
}

fn draw_doorways(mut gizmos: Gizmos, debug: Res<PortalDebug>) {
    if !debug.on {
        return;
    }
    for (corners, into_room) in &debug.doorways {
        let color = if *into_room { DOORWAY_INTO_ROOM } else { DOORWAY_INTO_CORRIDOR };
        gizmos.linestrip(corners.iter().chain(&corners[..1]).copied(), color);
    }
}

/// Frames counted over the current sampling window, and the rate measured
/// over the last complete one.
#[derive(Default)]
struct FpsCounter {
    frames: u32,
    elapsed: f32,
    fps: f32,
}

/// How often the displayed frame rate is refreshed, in seconds. Averaging over
/// a window keeps the number readable instead of flickering every frame.
const FPS_WINDOW: f32 = 0.5;

fn update_panel(
    debug: Res<PortalDebug>,
    time: Res<Time<Real>>,
    mut counter: Local<FpsCounter>,
    mut text: Single<&mut Text, With<DebugPanel>>,
) {
    // Counted even while the panel is hidden, so the number is right as soon
    // as it opens.
    counter.frames += 1;
    counter.elapsed += time.delta_secs();
    if counter.elapsed >= FPS_WINDOW {
        counter.fps = counter.frames as f32 / counter.elapsed;
        counter.frames = 0;
        counter.elapsed = 0.0;
    }
    if !debug.on {
        return;
    }
    let frame_ms = if counter.fps > 0.0 { 1000.0 / counter.fps } else { 0.0 };
    let s = format!(
        "Debug (P to close)\n\
         fps: {:.0} ({frame_ms:.1} ms)\n\
         rooms loaded: {}\n\
         rooms drawn: {}\n\
         corridors drawn: {}\n\
         yellow: doorway into a drawn room\n\
         blue: doorway into a drawn corridor",
        counter.fps, debug.loaded, debug.rooms, debug.corridors
    );
    if text.0 != s {
        text.0 = s;
    }
}

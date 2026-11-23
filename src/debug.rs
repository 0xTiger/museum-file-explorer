//! Debug view, toggled with P: outlines the doorways the visibility pass
//! looked through this frame and shows how many rooms are loaded and drawn.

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

fn update_panel(debug: Res<PortalDebug>, mut text: Single<&mut Text, With<DebugPanel>>) {
    if !debug.on {
        return;
    }
    let s = format!(
        "Debug (P to close)\n\
         rooms loaded: {}\n\
         rooms drawn: {}\n\
         corridors drawn: {}\n\
         yellow: doorway into a drawn room\n\
         blue: doorway into a drawn corridor",
        debug.loaded, debug.rooms, debug.corridors
    );
    if text.0 != s {
        text.0 = s;
    }
}

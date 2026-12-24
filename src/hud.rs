//! 2D overlay: current path, crosshair, target info, file preview and
//! the floating labels above objects.

use bevy::prelude::*;

use crate::audioview::{self, AudioPreview};
use crate::fsread::{self, EntryKind};
use crate::imageview::ImagePreview;
use crate::player::{LookTarget, Player, Preview};
use crate::world::{Explorer, InteractKind, Interactable, VisibleRooms, WorldLabel};

/// Labels further away than this are hidden.
const LABEL_RANGE: f32 = 16.0;
/// Labels of other rooms are only shown this close (they'd show through walls).
const OTHER_ROOM_LABEL_RANGE: f32 = 5.0;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_hud).add_systems(
            Update,
            (
                update_labels,
                update_path_text,
                update_target_text,
                update_preview,
                update_preview_image,
                update_preview_wave,
                scroll_preview,
                toggle_help,
            )
                .in_set(HudSystems)
                .after(crate::player::PlayerSystems)
                .after(crate::world::WorldSystems),
        );
    }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct HudSystems;

#[derive(Component)]
struct PathText;
#[derive(Component)]
struct TargetText;
#[derive(Component)]
struct PreviewPanel;
#[derive(Component)]
struct PreviewTitle;
#[derive(Component)]
pub struct PreviewBody;
#[derive(Component)]
struct PreviewImage;
#[derive(Component)]
struct PreviewWave;
#[derive(Component)]
struct PreviewPlayhead;
#[derive(Component)]
struct PreviewScroll;
#[derive(Component)]
struct HelpPanel;

const CONTROLS: &[&str] = &[
    "Click: capture mouse",
    "Esc: release mouse",
    "Mouse: look",
    "WASD: walk",
    "Shift: run",
    "Walk through doorways to enter folders",
    "Backspace: back to parent room",
    "E / Click: read book",
    "Q: close book",
    "PgUp / PgDn: scroll book",
    "Space: pause / resume audio",
    "[ / ]: seek audio 5 s back / forward",
    "J: toggle hidden files",
    "R: reload",
    "Home: go to $HOME",
    "P: toggle debug view",
    "H: toggle this help",
];

/// How far one Page Up / Page Down moves, as a fraction of the visible height.
const PAGE_FRACTION: f32 = 0.9;

fn panel_bg() -> BackgroundColor {
    BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.65))
}

fn setup_hud(mut commands: Commands) {
    // Current directory, top-left.
    commands.spawn((
        PathText,
        Text::new(""),
        TextFont::from_font_size(18.0),
        TextColor(Color::WHITE),
        panel_bg(),
        Node {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            left: Val::Px(10.0),
            padding: UiRect::all(Val::Px(8.0)),
            max_width: Val::Percent(60.0),
            ..default()
        },
        GlobalZIndex(10),
    ));

    // Help hint, bottom-centre.
    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            bottom: Val::Px(10.0),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_child((
            Text::new("Press H for help"),
            TextFont::from_font_size(12.0),
            TextColor(Color::srgb(0.75, 0.78, 0.85)),
            panel_bg(),
            Node {
                padding: UiRect::axes(Val::Px(8.0), Val::Px(4.0)),
                ..default()
            },
            GlobalZIndex(10),
        ));

    // Controls help, centred; toggled with H.
    commands
        .spawn((
            HelpPanel,
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                ..default()
            },
            Visibility::Hidden,
            GlobalZIndex(30),
        ))
        .with_children(|p| {
            p.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: Val::Px(10.0),
                    padding: UiRect::all(Val::Px(20.0)),
                    ..default()
                },
                BackgroundColor(Color::srgba(0.02, 0.03, 0.06, 0.9)),
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new("Controls"),
                    TextFont::from_font_size(22.0),
                    TextColor(Color::srgb(1.0, 0.85, 0.4)),
                ));
                p.spawn((
                    Text::new(CONTROLS.join("\n")),
                    TextFont::from_font_size(17.0),
                    TextColor(Color::srgb(0.85, 0.88, 0.92)),
                ));
            });
        });

    // Crosshair, centred.
    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            height: Val::Percent(100.0),
            justify_content: JustifyContent::Center,
            align_items: AlignItems::Center,
            ..default()
        })
        .with_children(|p| {
            p.spawn((
                Node {
                    width: Val::Px(6.0),
                    height: Val::Px(6.0),
                    border_radius: BorderRadius::MAX,
                    ..default()
                },
                BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.85)),
            ));
        });

    // Info about what the crosshair is on, bottom-centre.
    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            width: Val::Percent(100.0),
            bottom: Val::Px(90.0),
            justify_content: JustifyContent::Center,
            ..default()
        })
        .with_children(|p| {
            p.spawn((
                TargetText,
                Text::new(""),
                TextFont::from_font_size(17.0),
                TextColor(Color::WHITE),
                TextLayout::justify(Justify::Center),
                panel_bg(),
                Node {
                    padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                    ..default()
                },
                Visibility::Hidden,
            ));
        });

    // File preview panel, right side.
    commands
        .spawn((
            PreviewPanel,
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(10.0),
                right: Val::Px(10.0),
                width: Val::Px(620.0),
                max_height: Val::Percent(80.0),
                padding: UiRect::all(Val::Px(10.0)),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(8.0),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgba(0.02, 0.03, 0.06, 0.88)),
            Visibility::Hidden,
            GlobalZIndex(20),
        ))
        .with_children(|p| {
            p.spawn((
                PreviewTitle,
                Text::new(""),
                TextFont::from_font_size(16.0),
                TextColor(Color::srgb(1.0, 0.85, 0.4)),
            ));
            // Hidden with `Display::None` so it takes no space when unused.
            p.spawn((
                PreviewImage,
                ImageNode::default(),
                Node {
                    display: Display::None,
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
            // The waveform of an audio file, with a line where playback is.
            p.spawn((
                PreviewWave,
                ImageNode::default(),
                Node {
                    display: Display::None,
                    width: Val::Px(audioview::WAVE_DISPLAY.x),
                    height: Val::Px(audioview::WAVE_DISPLAY.y),
                    flex_shrink: 0.0,
                    ..default()
                },
                BackgroundColor(Color::srgba(1.0, 1.0, 1.0, 0.05)),
            ))
            .with_child((
                PreviewPlayhead,
                Node {
                    position_type: PositionType::Absolute,
                    top: Val::Px(0.0),
                    left: Val::Px(0.0),
                    width: Val::Px(2.0),
                    height: Val::Percent(100.0),
                    ..default()
                },
                BackgroundColor(Color::srgb(1.0, 0.85, 0.4)),
            ));
            p.spawn((
                PreviewScroll,
                ScrollPosition::default(),
                Node {
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::FlexStart,
                    overflow: Overflow::scroll_y(),
                    min_height: Val::Px(0.0),
                    flex_shrink: 1.0,
                    ..default()
                },
            ))
            .with_child((
                PreviewBody,
                Text::new(""),
                TextFont::from_font_size(13.0),
                TextColor(Color::srgb(0.85, 0.88, 0.92)),
                Node {
                    flex_shrink: 0.0,
                    ..default()
                },
            ));
        });
}

fn update_labels(
    explorer: Res<Explorer>,
    visible_rooms: Res<VisibleRooms>,
    camera: Single<(&Camera, &GlobalTransform), With<Player>>,
    mut labels: Query<(
        &WorldLabel,
        &mut UiTransform,
        &mut Visibility,
        &mut TextColor,
        &ComputedNode,
    )>,
) {
    let (camera, cam_tf) = *camera;
    let cam_pos = cam_tf.translation();
    let forward = cam_tf.forward().as_vec3();

    // Only write values that changed: any write marks the component changed,
    // which makes Bevy redo work for it.
    for (label, mut transform, mut vis, mut color, computed) in &mut labels {
        let to_label = label.anchor - cam_pos;
        let dist = to_label.length();
        let range = if label.room == explorer.current {
            LABEL_RANGE
        } else {
            OTHER_ROOM_LABEL_RANGE
        };
        let in_front = to_label.dot(forward) > 0.1;
        let screen = camera.world_to_viewport(cam_tf, label.anchor).ok();

        match screen {
            Some(screen)
                if in_front
                    && dist < range
                    && camera
                        .world_to_ndc(cam_tf, label.anchor)
                        .is_some_and(|ndc| visible_rooms.shows(&label.room, ndc.truncate())) =>
            {
                // Top-left corner in logical pixels, snapped to whole
                // physical pixels like the layout would, so text stays crisp.
                let scale = computed.inverse_scale_factor.recip();
                let top_left = (screen - computed.size * computed.inverse_scale_factor / 2.0)
                    * scale;
                let top_left = top_left.round() / scale;
                let translation = Val2::px(top_left.x, top_left.y);
                if transform.translation != translation {
                    transform.translation = translation;
                }
                let alpha = (1.0 - (dist - range * 0.6) / (range * 0.4)).clamp(0.0, 1.0);
                let new_color = Color::srgba(1.0, 1.0, 1.0, alpha);
                if color.0 != new_color {
                    color.0 = new_color;
                }
                vis.set_if_neq(Visibility::Inherited);
            }
            _ => {
                vis.set_if_neq(Visibility::Hidden);
            }
        }
    }
}

fn update_path_text(explorer: Res<Explorer>, mut text: Single<&mut Text, With<PathText>>) {
    if !explorer.is_changed() {
        return;
    }
    let mut s = format!("Room: {}\n", explorer.current.display());
    if let Some(l) = explorer.cached_layout(&explorer.current) {
        s += &format!(
            "{} books, {} bookcase folders, {} doorways",
            l.books.len() + l.readme.is_some() as usize,
            l.shelf_dirs,
            l.doors.len()
        );
        if l.floors > 1 {
            s += &format!(", {} floors", l.floors);
        }
    }
    if !explorer.show_hidden {
        s += "  (hidden files not shown)";
    }
    if text.0 != s {
        text.0 = s;
    }
}

fn update_target_text(
    target: Res<LookTarget>,
    items: Query<&Interactable>,
    text: Single<(&mut Text, &mut Visibility), With<TargetText>>,
) {
    let (mut text, mut vis) = text.into_inner();
    // Doorways already carry a floating label; no target info for them.
    let Some(item) = target
        .0
        .and_then(|e| items.get(e).ok())
        .filter(|i| i.kind != InteractKind::Doorway)
    else {
        vis.set_if_neq(Visibility::Hidden);
        return;
    };
    vis.set_if_neq(Visibility::Inherited);

    let e = &item.entry;
    let link = if e.is_symlink { " (symlink)" } else { "" };
    let ro = match (e.readonly, e.executable) {
        (true, true) => "  read-only  executable",
        (true, false) => "  read-only",
        (false, true) => "  executable",
        (false, false) => "",
    };
    let s = match (item.kind, e.kind) {
        (_, EntryKind::File) => format!(
            "{}{link}\n{} - modified {}{ro}\n[E] read",
            e.name,
            fsread::human_size(e.size),
            fsread::human_age(e.modified)
        ),
        _ if e.broken_link => format!(
            "{}\nbroken link -> {}\n[E] read",
            e.name,
            fsread::link_target(&e.path).unwrap_or_else(|| "?".into())
        ),
        _ if fsread::device(&e.path).is_some() => {
            format!("{}{link}\nspecial file\n[E] read", e.name)
        }
        _ => format!("{}{link}\nspecial file", e.name),
    };
    if text.0 != s {
        text.0 = s;
    }
}

fn update_preview(
    preview: Res<Preview>,
    mut panel: Single<&mut Visibility, With<PreviewPanel>>,
    mut title: Single<&mut Text, (With<PreviewTitle>, Without<PreviewBody>)>,
    mut body: Single<&mut Text, (With<PreviewBody>, Without<PreviewTitle>)>,
    mut scroll: Single<&mut ScrollPosition, With<PreviewScroll>>,
) {
    if !preview.is_changed() {
        return;
    }
    match &preview.0 {
        Some((path, content)) => {
            // A new file (not just the image result arriving) starts at the top.
            if !title.0.starts_with(&*path.to_string_lossy()) {
                scroll.0 = Vec2::ZERO;
            }
            title.0 = format!("{}   [Q / E to close, PgUp / PgDn to scroll]", path.display());
            body.0 = content.clone();
            **panel = Visibility::Inherited;
        }
        None => {
            **panel = Visibility::Hidden;
            title.0.clear();
        }
    }
}

fn scroll_preview(
    keys: Res<ButtonInput<KeyCode>>,
    preview: Res<Preview>,
    scroll: Single<(&mut ScrollPosition, &ComputedNode), With<PreviewScroll>>,
) {
    if preview.0.is_none() {
        return;
    }
    let (mut pos, node) = scroll.into_inner();
    let page = node.size.y * node.inverse_scale_factor * PAGE_FRACTION;
    let max = ((node.content_size.y - node.size.y) * node.inverse_scale_factor).max(0.0);
    let mut y = pos.0.y;
    if keys.just_pressed(KeyCode::PageDown) {
        y += page;
    }
    if keys.just_pressed(KeyCode::PageUp) {
        y -= page;
    }
    let y = y.clamp(0.0, max);
    if y != pos.0.y {
        pos.0.y = y;
    }
}

fn update_preview_image(
    view: Res<ImagePreview>,
    image: Single<(&mut ImageNode, &mut Node), With<PreviewImage>>,
) {
    if !view.is_changed() {
        return;
    }
    let (mut node_image, mut node) = image.into_inner();
    match &view.shown {
        Some((handle, size)) => {
            node_image.image = handle.clone();
            node.width = Val::Px(size.x);
            node.height = Val::Px(size.y);
            node.display = Display::Flex;
        }
        None => {
            node_image.image = Handle::default();
            node.display = Display::None;
        }
    }
}

fn update_preview_wave(
    view: Res<AudioPreview>,
    wave: Single<(&mut ImageNode, &mut Node), (With<PreviewWave>, Without<PreviewPlayhead>)>,
    mut playhead: Single<&mut Node, (With<PreviewPlayhead>, Without<PreviewWave>)>,
) {
    // The playhead moves every frame; the rest only when the file changes.
    let left = Val::Px((view.progress * (audioview::WAVE_DISPLAY.x - 2.0)).round());
    if playhead.left != left {
        playhead.left = left;
    }
    let (mut node_image, mut node) = wave.into_inner();
    let (handle, display) = match &view.wave {
        Some(handle) => (handle.clone(), Display::Flex),
        None => (Handle::default(), Display::None),
    };
    if node.display != display || node_image.image != handle {
        node_image.image = handle;
        node.display = display;
    }
}

fn toggle_help(
    keys: Res<ButtonInput<KeyCode>>,
    mut panel: Single<&mut Visibility, With<HelpPanel>>,
) {
    if keys.just_pressed(KeyCode::KeyH) {
        **panel = match **panel {
            Visibility::Hidden => Visibility::Inherited,
            _ => Visibility::Hidden,
        };
    }
}

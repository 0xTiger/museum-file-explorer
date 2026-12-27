//! 2D overlay: current path, crosshair, target info, file preview and
//! the floating labels above objects.

use bevy::prelude::*;
use bevy::text::LineHeight;

use crate::audioview::{self, AudioPreview};
use crate::config::Config;
use crate::fsread::{self, EntryKind};
use crate::gitlog;
use crate::imageview::ImagePreview;
use crate::markdown::{self, Content, Span};
use crate::player::{LookTarget, Player, Preview};
use crate::plant;
use crate::procfs;
use crate::world::{CommitsLabel, Explorer, InteractKind, Interactable, VisibleRooms, WorldLabel};

/// Labels of other rooms are only shown this close (they'd show through walls).
const OTHER_ROOM_LABEL_RANGE: f32 = 5.0;

pub struct HudPlugin;

impl Plugin for HudPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, setup_hud).add_systems(
            Update,
            (
                update_labels,
                update_commits_labels,
                update_path_text,
                update_target_text,
                update_preview,
                update_preview_image,
                update_preview_wave,
                scroll_preview,
                toggle_help,
                update_config_text,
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
/// Holds the blocks of a markdown file, shown in place of [`PreviewBody`].
#[derive(Component)]
struct PreviewMarkdown;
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
/// In the help: where the config file is, and what it says.
#[derive(Component)]
struct ConfigText;

const CONTROLS: &[&str] = &[
    "Click: capture mouse",
    "Esc: release mouse",
    "Mouse: look",
    "WASD: walk",
    "Shift: run",
    "Walk through doorways to enter folders",
    "Backspace: back to parent room",
    "E / Click: read book or commit",
    "Hold E: view a sealed book (secrets)",
    "Q: close book",
    "PgUp / PgDn: scroll book",
    "Space: pause / resume audio or video",
    "[ / ]: seek audio 5 s back / forward",
    "[ / ]: turn the pages of a PDF",
    "J: toggle hidden files",
    "R: reload (folders and config file)",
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

    // Help, centred; toggled with H: the controls, and the config file
    // beside them.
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
            // Side by side, each as tall as the taller.
            let mut row = p.spawn(Node {
                column_gap: Val::Px(20.0),
                max_width: Val::Percent(90.0),
                ..default()
            });
            row.with_children(|p| {
            let section = || {
                (
                    Node {
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(10.0),
                        padding: UiRect::all(Val::Px(20.0)),
                        ..default()
                    },
                    BackgroundColor(Color::srgba(0.02, 0.03, 0.06, 0.9)),
                )
            };
            let heading = |title: &str| {
                (
                    Text::new(title),
                    TextFont::from_font_size(22.0),
                    TextColor(Color::srgb(1.0, 0.85, 0.4)),
                )
            };
            let body = |text: String| {
                (
                    Text::new(text),
                    TextFont::from_font_size(17.0),
                    TextColor(Color::srgb(0.85, 0.88, 0.92)),
                )
            };
            p.spawn(section()).with_children(|p| {
                p.spawn(heading("Controls"));
                p.spawn(body(CONTROLS.join("\n")));
            });
            p.spawn(section()).with_children(|p| {
                p.spawn(heading("Config"));
                // Filled in by `update_config_text`.
                p.spawn((ConfigText, body(String::new())));
            });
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
            .with_children(|p| {
                p.spawn((
                    PreviewBody,
                    Text::new(""),
                    TextFont::from_font_size(BODY_SIZE),
                    TextColor(BODY_COLOR),
                    Node {
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
                p.spawn((
                    PreviewMarkdown,
                    Node {
                        display: Display::None,
                        flex_direction: FlexDirection::Column,
                        row_gap: Val::Px(9.0),
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
            });
        });
}

const BODY_SIZE: f32 = 13.0;
const BODY_COLOR: Color = Color::srgb(0.85, 0.88, 0.92);
const ACCENT_COLOR: Color = Color::srgb(1.0, 0.85, 0.4);
const DIM_COLOR: Color = Color::srgb(0.55, 0.58, 0.64);
const CODE_COLOR: Color = Color::srgb(0.62, 0.86, 0.7);
const LINK_COLOR: Color = Color::srgb(0.5, 0.75, 1.0);
/// Behind code, and the colour of rules and the bar beside a quote.
const SHADE: Color = Color::srgba(1.0, 1.0, 1.0, 0.07);
const LINE: Color = Color::srgba(1.0, 1.0, 1.0, 0.25);
/// Wrapped lines of running text get a little more room than the default.
const TEXT_LINE_HEIGHT: LineHeight = LineHeight::RelativeToFont(1.4);

/// Spawns a run of styled text as one wrapping block. The only font is
/// monospace with one weight, so the styles are told apart by colour.
fn spawn_spans(parent: &mut ChildSpawnerCommands, spans: &[Span], size: f32, base: Color) {
    parent
        .spawn((
            Text::new(""),
            TextFont::from_font_size(size),
            TEXT_LINE_HEIGHT,
            Node {
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                min_width: Val::Px(0.0),
                ..default()
            },
        ))
        .with_children(|text| {
            for span in spans {
                let s = span.style;
                let color = if s.dim {
                    DIM_COLOR
                } else if s.code {
                    CODE_COLOR
                } else if s.link {
                    LINK_COLOR
                } else if s.strong {
                    Color::WHITE
                } else if s.emphasis {
                    ACCENT_COLOR
                } else {
                    base
                };
                let mut e = text.spawn((
                    TextSpan::new(span.text.clone()),
                    TextFont::from_font_size(size),
                    TextColor(color),
                    TEXT_LINE_HEIGHT,
                ));
                if s.code {
                    e.insert(TextBackgroundColor(SHADE));
                }
                if s.link {
                    e.insert(Underline);
                }
                if s.strike {
                    e.insert(Strikethrough);
                }
            }
        });
}

/// Spawns text that keeps its own line breaks and columns, clipped at the
/// panel's edge rather than wrapped.
fn spawn_verbatim(parent: &mut ChildSpawnerCommands, parts: &[(&str, Color)], shaded: bool) {
    parent
        .spawn((
            Node {
                flex_grow: 1.0,
                flex_basis: Val::Px(0.0),
                min_width: Val::Px(0.0),
                padding: UiRect::all(Val::Px(if shaded { 8.0 } else { 0.0 })),
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(if shaded { SHADE } else { Color::NONE }),
        ))
        .with_children(|p| {
            p.spawn((
                Text::new(""),
                TextFont::from_font_size(BODY_SIZE),
                TextLayout::default().with_no_wrap(),
                Node {
                    flex_shrink: 0.0,
                    ..default()
                },
            ))
            .with_children(|text| {
                for (part, color) in parts {
                    text.spawn((
                        TextSpan::new(*part),
                        TextFont::from_font_size(BODY_SIZE),
                        TextColor(*color),
                    ));
                }
            });
        });
}

fn spawn_markdown(parent: &mut ChildSpawnerCommands, blocks: &[markdown::Block]) {
    for block in blocks {
        // A marker hangs to the left of its item, in the item's own indent.
        let indent = block.indent.saturating_sub(block.marker.is_some() as u8) as f32 * 26.0;
        // Headings stand a little apart from what is above them.
        let first = std::ptr::eq(block, &blocks[0]);
        // List items sit closer together than other blocks.
        let gap = match block.content {
            Content::Heading(..) if !first => 8.0,
            _ if block.indent > 0 && !first => -4.0,
            _ => 0.0,
        };
        let mut row = parent.spawn(Node {
            margin: UiRect::left(Val::Px(indent)).with_top(Val::Px(gap)),
            ..default()
        });
        row.with_children(|row| {
            for _ in 0..block.quote {
                row.spawn((
                    Node {
                        width: Val::Px(3.0),
                        margin: UiRect::right(Val::Px(10.0)),
                        flex_shrink: 0.0,
                        ..default()
                    },
                    BackgroundColor(LINE),
                ));
            }
            if let Some(marker) = &block.marker {
                row.spawn((
                    Text::new(marker.clone()),
                    TextFont::from_font_size(BODY_SIZE),
                    TextColor(ACCENT_COLOR),
                    TEXT_LINE_HEIGHT,
                    TextLayout::default().with_no_wrap(),
                    Node {
                        min_width: Val::Px(26.0),
                        padding: UiRect::right(Val::Px(6.0)),
                        flex_shrink: 0.0,
                        ..default()
                    },
                ));
            }
            let base = if block.quote > 0 { DIM_COLOR } else { BODY_COLOR };
            match &block.content {
                Content::Heading(level, spans) => {
                    let (size, color) = match level {
                        1 => (24.0, ACCENT_COLOR),
                        2 => (19.0, ACCENT_COLOR),
                        3 => (16.0, Color::WHITE),
                        _ => (14.0, Color::WHITE),
                    };
                    // The two top levels get a line under them.
                    if *level <= 2 {
                        row.spawn((
                            Node {
                                flex_grow: 1.0,
                                flex_basis: Val::Px(0.0),
                                min_width: Val::Px(0.0),
                                padding: UiRect::bottom(Val::Px(4.0)),
                                border: UiRect::bottom(Val::Px(1.0)),
                                ..default()
                            },
                            BorderColor::all(LINE),
                        ))
                        .with_children(|p| spawn_spans(p, spans, size, color));
                    } else {
                        spawn_spans(row, spans, size, color);
                    }
                }
                Content::Paragraph(spans) => spawn_spans(row, spans, BODY_SIZE, base),
                Content::Code(code) => spawn_verbatim(row, &[(code, CODE_COLOR)], true),
                Content::Table(head, body) => {
                    spawn_verbatim(row, &[(head, Color::WHITE), ("\n", base), (body, base)], false)
                }
                Content::Rule => {
                    row.spawn((
                        Node {
                            flex_grow: 1.0,
                            height: Val::Px(1.0),
                            margin: UiRect::vertical(Val::Px(4.0)),
                            ..default()
                        },
                        BackgroundColor(LINE),
                    ));
                }
            }
        });
    }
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
            label.range
        } else {
            label.range.min(OTHER_ROOM_LABEL_RANGE)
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
                let new_color = label.color.with_alpha(alpha);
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

/// Fills in the number of commits on the doorways to history halls, as git
/// gets them counted.
fn update_commits_labels(mut labels: Query<(&mut CommitsLabel, &mut Text)>) {
    for (mut label, mut text) in &mut labels {
        let count = gitlog::count(&label.repo);
        if count != label.shown {
            label.shown = count;
            text.0 = gitlog::door_label(count);
        }
    }
}

fn update_path_text(explorer: Res<Explorer>, mut text: Single<&mut Text, With<PathText>>) {
    if !explorer.is_changed() {
        return;
    }
    // A gallery of a repository's history is not a folder with a path of
    // its own.
    let gallery = gitlog::describe(&explorer.current);
    let shown = gallery.as_ref().map_or(explorer.current.as_path(), |(hall, _)| hall);
    let mut s = format!("Room: {}\n", shown.display());
    if let Some((_, commits)) = &gallery {
        s += commits;
    } else if let Some(l) = explorer.cached_layout(&explorer.current) {
        s += &format!(
            "{} books, {} bookcase folders, {} doorways",
            l.books.len() + l.readme.is_some() as usize,
            l.shelf_dirs,
            l.doors.len()
        );
        if !l.pictures.is_empty() {
            s += &format!(", {} pictures", l.pictures.len());
        }
        if l.floors > 1 {
            s += &format!(", {} floors", l.floors);
        }
        if !l.bays.is_empty() {
            s += ", a rack unit for each process";
        }
    }
    if !explorer.show_hidden && gallery.is_none() {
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
        (InteractKind::Commit, _) => format!("{}\n[E] git show --stat", e.name),
        (InteractKind::Process, _) => {
            let pid = procfs::pid_at(&e.path).unwrap_or(0);
            match procfs::lookup(pid) {
                Some(p) => format!(
                    "{}  (process {pid}{})\n{} - {:.1}% of a CPU - {}\n[E] read status",
                    p.name,
                    if p.kernel { ", kernel thread" } else { "" },
                    procfs::state_name(p.state),
                    p.cpu * 100.0,
                    fsread::human_size(p.rss)
                ),
                None => format!("{}  (process {pid})\nexited", e.name),
            }
        }
        (_, EntryKind::File) => format!(
            "{}{link}\n{} - modified {}{ro}\n[E] {}",
            e.name,
            fsread::human_size(e.size),
            fsread::human_age(e.modified),
            if fsread::is_secret(&e.name) {
                "unseal"
            } else if fsread::is_image(&e.name) {
                "view"
            } else if fsread::is_video(&e.name) {
                "play"
            } else {
                "read"
            }
        ),
        _ if e.broken_link => format!(
            "{}\nbroken link -> {}\n[E] read",
            e.name,
            fsread::link_target(&e.path).unwrap_or_else(|| "?".into())
        ),
        _ if fsread::device(&e.path).is_some() => {
            format!("{}{link}\nspecial file\n[E] read", e.name)
        }
        // A disk of the machine hall says what it holds.
        _ if plant::Hall::of(e.path.parent().unwrap_or(&e.path)) == Some(plant::Hall::Dev)
            && plant::disk_bytes(&e.name).is_some() =>
        {
            let bytes = plant::disk_bytes(&e.name).unwrap_or(0);
            format!("{}{link}\ndisk - {}", e.name, fsread::human_size(bytes))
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
    body: Single<(&mut Text, &mut Node), (With<PreviewBody>, Without<PreviewTitle>)>,
    rendered: Single<(Entity, &mut Node), (With<PreviewMarkdown>, Without<PreviewBody>)>,
    mut scroll: Single<&mut ScrollPosition, With<PreviewScroll>>,
    mut commands: Commands,
    // The markdown source the blocks on screen were made from, if any.
    mut shown: Local<Option<String>>,
) {
    if !preview.is_changed() {
        return;
    }
    let (mut body, mut body_node) = body.into_inner();
    let (rendered, mut rendered_node) = rendered.into_inner();
    let source = preview
        .0
        .as_ref()
        .filter(|(path, content)| fsread::is_markdown(path) && !fsread::is_notice(content))
        .map(|(_, content)| content);
    if shown.as_ref() != source {
        commands.entity(rendered).despawn_children();
        if let Some(source) = source {
            let blocks = markdown::parse(source);
            commands
                .entity(rendered)
                .with_children(|p| spawn_markdown(p, &blocks));
        }
        *shown = source.cloned();
    }
    let (plain, styled) = match source {
        Some(_) => (Display::None, Display::Flex),
        None => (Display::Flex, Display::None),
    };
    if body_node.display != plain {
        body_node.display = plain;
        rendered_node.display = styled;
    }
    match &preview.0 {
        Some((path, content)) => {
            // A new file (not just the image result arriving) starts at the top.
            if !title.0.starts_with(&*path.to_string_lossy()) {
                scroll.0 = Vec2::ZERO;
            }
            title.0 = if content == fsread::SEALED_NOTICE {
                format!("{}   [Q to close, hold E to view]", path.display())
            } else {
                format!("{}   [Q / E to close, PgUp / PgDn to scroll]", path.display())
            };
            // Not shown for markdown, so no need to lay its text out twice.
            let text = if source.is_some() { "" } else { content.as_str() };
            if body.0 != text {
                body.0 = text.into();
            }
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
    time: Res<Time>,
    image: Single<(&mut ImageNode, &mut Node), With<PreviewImage>>,
) {
    let (mut node_image, mut node) = image.into_inner();
    // An animation moves on to the frame it is time for; of other images
    // all is shown.
    let rect = view.reel.as_ref().map(|reel| reel.rect(reel.frame_at(time.elapsed_secs())));
    if node_image.rect != rect {
        node_image.rect = rect;
    }
    if !view.is_changed() {
        return;
    }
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

/// What is wrong with the config file, and the lines of it that are.
const ERROR_COLOR: Color = Color::srgb(1.0, 0.4, 0.4);

/// Shows the config file in the help: its path and its contents, with
/// what is wrong with it, and the values that can't be used, in red.
fn update_config_text(mut commands: Commands, config: Res<Config>, text: Single<(Entity, &TextFont, &TextColor), With<ConfigText>>) {
    if !config.is_changed() {
        return;
    }
    let (entity, font, color) = *text;
    // Runs of one colour.
    let mut runs: Vec<(String, bool)> = Vec::new();
    let mut push = |line: &str, wrong: bool| match runs.last_mut() {
        Some((run, was)) if *was == wrong => {
            run.push('\n');
            run.push_str(line);
        }
        _ => {
            let lead = if runs.is_empty() { "" } else { "\n" };
            runs.push((format!("{lead}{line}"), wrong));
        }
    };
    match &config.path {
        Some(path) => push(&path.display().to_string(), false),
        None => push("(no config folder found: settings are not saved)", false),
    }
    if config.path.is_some() && !config.saved {
        push("(not written yet; these are the defaults)", false);
    }
    if let Some(err) = &config.error {
        push(&format!("({err})"), true);
    }
    for (_, message) in &config.invalid {
        push(&format!("({message}; ignored)"), true);
    }
    push("", false);
    let lines = config.marked_lines();
    let end = lines.iter().rposition(|(line, _)| !line.trim().is_empty()).map_or(0, |i| i + 1);
    for (line, wrong) in &lines[..end] {
        push(line, *wrong);
    }
    commands.entity(entity).despawn_related::<Children>().with_children(|p| {
        for (run, wrong) in runs {
            let color = if wrong { ERROR_COLOR } else { color.0 };
            p.spawn((TextSpan::new(run), font.clone(), TextColor(color)));
        }
    });
}

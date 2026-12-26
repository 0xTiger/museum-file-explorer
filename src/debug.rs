//! Debug view, toggled with P: outlines the doorways the visibility pass
//! looked through this frame and shows the frame rate and how many rooms are
//! loaded and drawn. While it is on, timings are printed to stdout too (see
//! `perf.rs`).

use bevy::app::MainScheduleOrder;
use bevy::ecs::schedule::{InternedScheduleLabel, ScheduleLabel};
use bevy::prelude::*;
use bevy::render::{Render, RenderApp, RenderSystems};

use crate::perf;
use crate::world::{Explorer, PortalDebug};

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

        // The parts of a frame, for the timings: a schedule after each of
        // the main ones notes how long it has been since the one before.
        let parts = [
            (RunFixedMainLoop.intern(), "First, PreUpdate, fixed updates"),
            (Update.intern(), "Update"),
            (PostUpdate.intern(), "PostUpdate (transforms, UI layout, text)"),
        ];
        for (i, (after, name)) in parts.into_iter().enumerate() {
            insert_after(app, after, PerfMark(i));
            app.add_systems(PerfMark(i), move || perf::mark(name));
        }
        // What is left: from the end of one frame's schedules to the start
        // of the next one's.
        app.add_systems(First, || perf::mark("outside the schedules (window events, extract, waiting for the renderer)"));
        insert_after(app, Last.intern(), PerfMark(parts.len()));
        app.add_systems(PerfMark(parts.len()), end_frame);

        // The stages of the render world's frame likewise: between two of
        // its sets, how long it has been since the stage before.
        let Some(render) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        use RenderSystems as Set;
        render.add_systems(Render, perf::render_begin.before(Set::ExtractCommands));
        let stages = [
            (Set::PrepareAssets, Some(Set::PrepareMeshes), "ExtractCommands, PrepareAssets (new textures, materials and buffers go to the GPU)"),
            (Set::PrepareMeshes, Some(Set::CreateViews), "PrepareMeshes (new meshes go to the GPU)"),
            (Set::Specialize, Some(Set::PrepareViews), "CreateViews, Specialize (pipelines for what is new; shaders compile)"),
            // `prepare_windows` is in this one. If the GPU is still busy with
            // the frame before, this is where it is waited for.
            (Set::PrepareViews, Some(Set::Queue), "PrepareViews (waits for the window's next image, so for the GPU to be done with the last frame)"),
            (Set::Queue, Some(Set::PhaseSort), "Queue"),
            (Set::Prepare, Some(Set::Render), "PhaseSort, Prepare (buffers written, bind groups made)"),
            (Set::Render, Some(Set::Cleanup), "Render (drawing, presenting; waits for vsync)"),
            (Set::PostCleanup, None, "Cleanup"),
        ];
        for (after, before, name) in stages {
            let last = before.is_none();
            let mark = (move || perf::render_mark(name, last)).after(after);
            render.add_systems(Render, match before {
                Some(before) => mark.before(before),
                None => mark,
            });
        }
    }
}

/// Has `schedule` run each frame right after the main schedule `after`.
fn insert_after(app: &mut App, after: InternedScheduleLabel, schedule: PerfMark) {
    let mut order = app.world_mut().resource_mut::<MainScheduleOrder>();
    let at = order.labels.iter().position(|l| *l == after).map_or(order.labels.len(), |i| i + 1);
    order.labels.insert(at, schedule.intern());
}

/// The schedule after the `n`th part of the frame (see `DebugPlugin`).
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct PerfMark(usize);

fn end_frame(explorer: Res<Explorer>) {
    perf::mark("Last");
    perf::end_frame(&explorer.current);
}

#[derive(Component)]
struct DebugPanel;

fn setup_panel(mut commands: Commands, mut debug: ResMut<PortalDebug>) {
    // On from the start if asked for, so that the first frames are timed too.
    if std::env::var_os("MUSEUM_DEBUG").is_some_and(|v| !v.is_empty() && v != "0") {
        debug.on = true;
        perf::set_on(true);
    }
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
        if debug.on { Visibility::Inherited } else { Visibility::Hidden },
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
        perf::set_on(debug.on);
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

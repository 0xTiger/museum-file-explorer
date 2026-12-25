//! The screen that hangs from the ceiling of the engine room (`/proc`):
//! how the machine as a whole is doing, laid out like the top of `htop`.
//!
//! * A meter for each processor, in columns: how its time over the last
//!   reading was spent, as a bar (blue for programs made less urgent, green
//!   for other programs, red for the kernel, cyan for time taken by other
//!   machines sharing it) and as a percentage.
//! * A meter for the RAM (green for what programs use, blue for the
//!   kernel's buffers, magenta for what is shared, yellow for the cache of
//!   files) and one for the swap space (red for what is used, yellow for
//!   what of it is also in RAM), each with used / total.
//! * Beside those: how many programs, threads of theirs and threads of the
//!   kernel there are and how many are running, the load averages, and
//!   how long the machine has been up.
//!
//! The screen is text: a line is so many characters of a monospace font,
//! and a meter's bar is made of `|`s. The text is laid out and drawn by
//! Bevy's UI, by a camera of its own, into an image, which is what glows
//! on both faces of the screen. That camera only draws while there is an
//! engine room, and the text changes with every reading `procfs.rs` takes.

use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::render::render_resource::TextureFormat;
use bevy::text::LineHeight;

use super::engine::Engine;
use super::*;
use crate::procfs::{self, Snapshot};

/// The screen's image, in pixels, and the screen itself, in metres: the
/// same shape.
const PIXELS: (u32, u32) = (1280, 256);
const SCREEN_W: f32 = 5.2;
const SCREEN_H: f32 = SCREEN_W * PIXELS.1 as f32 / PIXELS.0 as f32;
/// How thick the screen's case is, and how far it stands out round the
/// picture.
const CASE_T: f32 = 0.12;
const CASE_RIM: f32 = 0.06;
/// How far into the room from the entrance the screen hangs (if the room
/// is that deep), the height of its middle (if the ceiling is that high),
/// and how far below the ceiling its top is at least.
const SCREEN_Z: f32 = 9.0;
const SCREEN_Y: f32 = 4.3;
const SCREEN_DROP: f32 = 0.4;
/// How far from the middle the two rods it hangs from are, and how thick.
const ROD_X: f32 = 1.9;
const ROD_T: f32 = 0.05;
/// How bright the picture is.
const GLOW: f32 = 1.4;

/// Free space round the text, in pixels.
const PAD: f32 = 10.0;
/// The largest the text gets, in pixels; it is smaller if there are more
/// lines than fit at that size.
const MAX_FONT: f32 = 35.0;
/// A line's height and a character's width, as multiples of the font's
/// size: the latter is the default font's (Fira Mono).
const LINE_H: f32 = 1.2;
const CHAR_W: f32 = 0.6;
/// Most rows of processors: with more of them, there are more columns, up
/// to as many as leave a meter room for a bar; beyond that, more rows
/// after all, in smaller text.
const MAX_ROWS: usize = 8;
const MAX_COLUMNS: usize = 8;

/// The image the screen shows, to be drawn into.
pub(super) fn image() -> Image {
    Image::new_target_texture(PIXELS.0, PIXELS.1, TextureFormat::Rgba8UnormSrgb, None)
}

/// What the faces of the screen are made of: black but for the glow of the
/// picture.
pub(super) fn material(image: Handle<Image>) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(GLOW, GLOW, GLOW),
        emissive_texture: Some(image),
        perceptual_roughness: 0.4,
        ..default()
    }
}

/// The middle of the screen in a room with its ceiling at `top`.
fn centre(l: &RoomLayout, top: f32) -> Vec3 {
    Vec3::new(0.0, SCREEN_Y.min(top - SCREEN_DROP - SCREEN_H / 2.0), -SCREEN_Z.min(l.depth / 2.0))
}

/// The screen's case and the rods it hangs from: part of the room itself.
pub(super) fn case(b: &mut Builder, assets: &Assets3d, l: &RoomLayout, top: f32) {
    if l.bays.is_empty() {
        return;
    }
    let c = centre(l, top);
    let half = Vec3::new(SCREEN_W / 2.0 + CASE_RIM, SCREEN_H / 2.0 + CASE_RIM, CASE_T / 2.0);
    b.block(c - half, c + half, &assets.iron, false);
    for x in [-ROD_X, ROD_X] {
        let (rod, r) = (Vec3::new(x, c.y + half.y, c.z), ROD_T / 2.0);
        b.block(rod - Vec3::new(r, 0.0, r), Vec3::new(x + r, top, c.z + r), &assets.iron, false);
    }
}

/// The two faces of the screen, towards the entrance and away from it,
/// among the room's meshes (`meshes`).
pub(super) fn spawn(
    commands: &mut Commands,
    assets: &Assets3d,
    mesh_assets: &mut Assets<Mesh>,
    l: &RoomLayout,
    meshes: Entity,
    slot: u32,
    top: f32,
) {
    let face = mesh_assets.add(Rectangle::new(SCREEN_W, SCREEN_H));
    let c = centre(l, top);
    commands.entity(meshes).with_children(|p| {
        // A rectangle faces +z: as it is for the entrance's side, turned
        // round for the other. Just clear of the case.
        for (out, turn) in [(1.0, 0.0), (-1.0, std::f32::consts::PI)] {
            p.spawn((
                Mesh3d(face.clone()),
                MeshMaterial3d(assets.screen.clone()),
                MeshTag::new(slot),
                Transform::from_translation(c + Vec3::Z * out * (CASE_T / 2.0 + 0.004))
                    .with_rotation(Quat::from_rotation_y(turn)),
            ));
        }
    });
}

/// The camera that draws the screen's image.
#[derive(Component)]
pub(super) struct ScreenCamera;

/// The text on the screen, whose children are its coloured runs.
#[derive(Component)]
pub(super) struct ScreenText;

/// Sets up what draws the screen's image: a camera that is switched off
/// for now, and the text it looks at.
pub(super) fn setup(mut commands: Commands, assets: Res<Assets3d>) {
    let camera = commands
        .spawn((
            ScreenCamera,
            Camera2d,
            Camera {
                // Before the player's, so the picture is a frame old at most.
                order: -1,
                is_active: false,
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::from(assets.screen_image.clone()),
        ))
        .id();
    commands
        .spawn((
            UiTargetCamera(camera),
            Node {
                width: Val::Px(PIXELS.0 as f32),
                height: Val::Px(PIXELS.1 as f32),
                padding: UiRect::all(Val::Px(PAD)),
                align_items: AlignItems::Center,
                overflow: Overflow::clip(),
                ..default()
            },
            BackgroundColor(Color::srgb(0.012, 0.014, 0.02)),
        ))
        .with_child((
            ScreenText,
            Text::new(""),
            TextFont::from_font_size(MAX_FONT),
            LineHeight::RelativeToFont(LINE_H),
            TextLayout { linebreak: LineBreak::NoWrap, ..default() },
        ));
}

/// Draws the screen while there is an engine room, and brings its text up
/// to date with the latest reading.
pub(super) fn update(
    mut commands: Commands,
    rooms: Query<(), With<Engine>>,
    mut camera: Single<&mut Camera, With<ScreenCamera>>,
    text: Single<Entity, With<ScreenText>>,
    // The reading on the screen.
    mut shown: Local<u64>,
) {
    let wanted = !rooms.is_empty();
    if camera.is_active != wanted {
        camera.is_active = wanted;
    }
    let snapshot = procfs::latest();
    if !wanted || snapshot.seq == *shown {
        return;
    }
    *shown = snapshot.seq;
    let page = Page::of(&snapshot);
    commands.entity(*text).despawn_children().with_children(|p| {
        for (i, line) in page.lines.iter().enumerate() {
            for (j, (run, ink)) in line.iter().enumerate() {
                let last = j + 1 == line.len() && i + 1 < page.lines.len();
                p.spawn((
                    TextSpan::new(if last { format!("{run}\n") } else { run.clone() }),
                    TextFont::from_font_size(page.font),
                    LineHeight::RelativeToFont(LINE_H),
                    TextColor(ink.color()),
                ));
            }
        }
    });
}

/// What a stretch of the text is written in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ink {
    /// What a meter or a number is called.
    Label,
    Plain,
    /// The figures in a meter, where its bar doesn't reach.
    Dim,
    Green,
    Red,
    Blue,
    Yellow,
    Magenta,
    Cyan,
}

impl Ink {
    fn color(self) -> Color {
        match self {
            Ink::Label => Color::srgb(0.25, 0.85, 0.9),
            Ink::Plain => Color::srgb(0.92, 0.92, 0.92),
            Ink::Dim => Color::srgb(0.5, 0.5, 0.5),
            Ink::Green => Color::srgb(0.2, 0.9, 0.25),
            Ink::Red => Color::srgb(0.95, 0.25, 0.2),
            Ink::Blue => Color::srgb(0.35, 0.55, 1.0),
            Ink::Yellow => Color::srgb(0.95, 0.8, 0.2),
            Ink::Magenta => Color::srgb(0.85, 0.35, 0.85),
            Ink::Cyan => Color::srgb(0.2, 0.75, 0.75),
        }
    }
}

/// A line of the screen: stretches of text, each in one ink.
type Line = Vec<(String, Ink)>;

/// The whole text of the screen, and the size it is written at.
struct Page {
    lines: Vec<Line>,
    font: f32,
}

impl Page {
    /// The screen for a reading: as many columns of processors as keep
    /// them to [`MAX_ROWS`] rows (two, four or eight), and the text as
    /// large as lets all the lines fit, and the line about the tasks,
    /// which is the longest, into its half of the screen.
    fn of(snapshot: &Snapshot) -> Page {
        let cpus = snapshot.system.cpus.len();
        let mut columns = 2;
        while cpus.div_ceil(columns) > MAX_ROWS && columns < MAX_COLUMNS {
            columns *= 2;
        }
        let rows = cpus.div_ceil(columns) + 3;
        let (width, height) = (PIXELS.0 as f32 - 2.0 * PAD, PIXELS.1 as f32 - 2.0 * PAD);
        let needed = 2 * (tasks(snapshot).iter().map(|(text, _)| text.chars().count()).sum::<usize>() + 1);
        let font = MAX_FONT
            .min(height / (rows as f32 * LINE_H))
            .min(width / (needed as f32 * CHAR_W))
            .floor()
            .max(1.0);
        let chars = (width / (CHAR_W * font)) as usize;
        Page { lines: lines(snapshot, chars, columns), font }
    }
}

/// Adds `text` to a line, to the stretch before it if that is in the same
/// ink.
fn write(line: &mut Line, text: &str, ink: Ink) {
    match line.last_mut() {
        Some((last, same)) if *same == ink => last.push_str(text),
        _ => line.push((text.to_string(), ink)),
    }
}

/// A meter `width` characters wide, as `htop` draws them: its name, and
/// between brackets a bar of `|`s, whose `parts` are each a share of the
/// whole in an ink, with `figures` written over its right end: in the ink
/// of the bar where that reaches so far, dim where it doesn't.
fn meter(name: &str, parts: &[(f32, Ink)], figures: &str, width: usize) -> Line {
    let mut line = Line::new();
    write(&mut line, &format!("{name:>3}"), Ink::Label);
    write(&mut line, "[", Ink::Plain);
    let cells = width.saturating_sub(5);
    // The ink of each cell of the bar: each part ends where the sum of the
    // shares so far does.
    let mut inks: Vec<Option<Ink>> = Vec::new();
    let mut sum = 0.0;
    for &(share, ink) in parts {
        sum += share.max(0.0);
        let end = ((sum.min(1.0) * cells as f32).round() as usize).min(cells);
        inks.resize(end.max(inks.len()), Some(ink));
    }
    inks.resize(cells, None);
    // No figures if there is no room for them.
    let figures: Vec<char> = figures.chars().filter(|_| figures.chars().count() <= cells).collect();
    let figures_at = cells.saturating_sub(figures.len());
    for (i, ink) in inks.into_iter().enumerate() {
        let figure = i.checked_sub(figures_at).and_then(|i| figures.get(i));
        let (c, ink) = match (figure, ink) {
            (Some(c), ink) => (*c, ink.unwrap_or(Ink::Dim)),
            (None, Some(ink)) => ('|', ink),
            (None, None) => (' ', Ink::Plain),
        };
        write(&mut line, c.encode_utf8(&mut [0; 4]), ink);
    }
    write(&mut line, "]", Ink::Plain);
    line
}

/// A number of bytes the way `htop` writes it: three figures and a unit.
fn human(bytes: u64) -> String {
    let mut v = bytes as f64 / 1024.0;
    let mut unit = 0;
    while v >= 1000.0 && unit < 4 {
        v /= 1024.0;
        unit += 1;
    }
    let unit = ['K', 'M', 'G', 'T', 'P'][unit];
    match v {
        _ if v < 10.0 => format!("{v:.2}{unit}"),
        _ if v < 100.0 => format!("{v:.1}{unit}"),
        _ => format!("{v:.0}{unit}"),
    }
}

/// How long the machine has been up, as `htop` writes it.
fn uptime(secs: u64) -> String {
    let (days, rest) = (secs / 86400, secs % 86400);
    let clock = format!("{:02}:{:02}:{:02}", rest / 3600, rest / 60 % 60, rest % 60);
    match days {
        0 => clock,
        1 => format!("1 day, {clock}"),
        _ => format!("{days} days, {clock}"),
    }
}

/// How many tasks there are, as `htop` counts them: the programs, the
/// threads they have beyond their first, the kernel's threads, and how
/// many of them all are running.
fn tasks(snapshot: &Snapshot) -> Line {
    let programs = || snapshot.procs.iter().filter(|p| !p.kernel);
    let tasks = programs().count();
    let threads = programs().map(|p| p.threads).sum::<u64>().saturating_sub(tasks as u64);
    let kernel = snapshot.procs.len() - tasks;
    let running = snapshot.procs.iter().filter(|p| p.state == 'R').count();
    let mut line = Line::new();
    write(&mut line, "Tasks: ", Ink::Label);
    write(&mut line, &tasks.to_string(), Ink::Plain);
    write(&mut line, ", ", Ink::Label);
    write(&mut line, &threads.to_string(), Ink::Plain);
    write(&mut line, " thr, ", Ink::Label);
    write(&mut line, &kernel.to_string(), Ink::Plain);
    write(&mut line, " kthr; ", Ink::Label);
    write(&mut line, &running.to_string(), Ink::Green);
    write(&mut line, " running", Ink::Label);
    line
}

/// The lines of the screen, `chars` characters wide, with the processors
/// in `columns` columns (the first ones down the first column, as in
/// `htop`), and under them the memory and the swap space on the left and
/// the tasks, the load and the uptime on the right.
fn lines(snapshot: &Snapshot, chars: usize, columns: usize) -> Vec<Line> {
    let system = &snapshot.system;
    let pad = |line: &mut Line, to: usize| {
        let len: usize = line.iter().map(|(text, _)| text.chars().count()).sum();
        write(line, &" ".repeat(to.saturating_sub(len)), Ink::Plain);
    };
    let mut out = Vec::new();

    let rows = system.cpus.len().div_ceil(columns);
    let cell = chars / columns;
    for row in 0..rows {
        let mut line = Line::new();
        for column in 0..columns {
            if let Some(cpu) = system.cpus.get(column * rows + row) {
                let parts =
                    [(cpu.nice, Ink::Blue), (cpu.user, Ink::Green), (cpu.kernel, Ink::Red), (cpu.stolen, Ink::Cyan)];
                let number = (column * rows + row + 1).to_string();
                // To the tenth where the meter is wide enough for that and
                // some bar.
                let percent = cpu.busy() * 100.0;
                let figures = if cell >= 16 { format!("{percent:.1}%") } else { format!("{percent:.0}%") };
                line.extend(meter(&number, &parts, &figures, cell.saturating_sub(1)));
            }
            pad(&mut line, (column + 1) * cell);
        }
        out.push(line);
    }

    let half = chars / 2;
    let (memory, swap) = (system.memory, system.swap);
    let of = |part: u64, whole: u64| part as f32 / whole.max(1) as f32;
    let mut mem = meter(
        "Mem",
        &[
            (of(memory.used, memory.total), Ink::Green),
            (of(memory.buffers, memory.total), Ink::Blue),
            (of(memory.shared, memory.total), Ink::Magenta),
            (of(memory.cache, memory.total), Ink::Yellow),
        ],
        &format!("{}/{}", human(memory.used), human(memory.total)),
        half.saturating_sub(1),
    );
    let mut swp = meter(
        "Swp",
        &[(of(swap.used, swap.total), Ink::Red), (of(swap.cache, swap.total), Ink::Yellow)],
        &format!("{}/{}", human(swap.used), human(swap.total)),
        half.saturating_sub(1),
    );

    pad(&mut mem, half);
    for (text, ink) in tasks(snapshot) {
        write(&mut mem, &text, ink);
    }
    out.push(mem);

    pad(&mut swp, half);
    write(&mut swp, "Load average: ", Ink::Label);
    write(&mut swp, &format!("{:.2} ", system.load[0]), Ink::Plain);
    write(&mut swp, &format!("{:.2} {:.2}", system.load[1], system.load[2]), Ink::Label);
    out.push(swp);

    let mut up = Line::new();
    pad(&mut up, half);
    write(&mut up, "Uptime: ", Ink::Label);
    write(&mut up, &uptime(system.uptime), Ink::Plain);
    out.push(up);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::procfs::{CpuLoad, Memory, Proc, Swap, System};

    fn text(line: &Line) -> String {
        line.iter().map(|(text, _)| text.as_str()).collect()
    }

    #[test]
    fn meters_are_drawn_as_htop_draws_them() {
        let line = meter("1", &[(0.25, Ink::Green), (0.25, Ink::Red)], "50.0%", 25);
        assert_eq!(text(&line), "  1[||||||||||     50.0%]");
        assert_eq!(
            line,
            vec![
                ("  1".to_string(), Ink::Label),
                ("[".to_string(), Ink::Plain),
                ("|||||".to_string(), Ink::Green),
                ("|||||".to_string(), Ink::Red),
                ("     ".to_string(), Ink::Plain),
                ("50.0%".to_string(), Ink::Dim),
                ("]".to_string(), Ink::Plain),
            ]
        );
        // A full bar is under the figures too, which take its ink; more
        // than the whole is no wider than the meter.
        let full = meter("Mem", &[(0.9, Ink::Green), (0.5, Ink::Yellow)], "9G/10G", 15);
        assert_eq!(text(&full), "Mem[||||9G/10G]");
        assert_eq!(full.len(), 5);
        assert_eq!(full[2], ("||||9G/10".to_string(), Ink::Green));
        assert_eq!(full[3], ("G".to_string(), Ink::Yellow));
    }

    #[test]
    fn sizes_and_times_as_htop_writes_them() {
        assert_eq!(human(2_652_142_305), "2.47G");
        assert_eq!(human(16_642_998_272), "15.5G");
        assert_eq!(human(8 << 30), "8.00G");
        assert_eq!(human(512 << 20), "512M");
        assert_eq!(human(0), "0.00K");
        assert_eq!(uptime(3 * 3600 + 20 * 60 + 48), "03:20:48");
        assert_eq!(uptime(86400 + 61), "1 day, 00:01:01");
        assert_eq!(uptime(3 * 86400), "3 days, 00:00:00");
    }

    fn snapshot(cpus: usize) -> Snapshot {
        let proc = |pid, kernel, state, threads| Proc {
            pid,
            start: 0,
            name: "x".into(),
            state,
            kernel,
            cpu: 0.0,
            rss: 0,
            threads,
        };
        Snapshot {
            seq: 1,
            procs: vec![proc(1, false, 'S', 1), proc(2, true, 'I', 1), proc(3, false, 'R', 4)],
            mem_total: 16 << 30,
            system: System {
                cpus: (0..cpus).map(|i| CpuLoad { user: (i % 10) as f32 / 10.0, ..default() }).collect(),
                memory: Memory { total: 16 << 30, used: 4 << 30, buffers: 0, shared: 0, cache: 2 << 30 },
                swap: Swap { total: 0, used: 0, cache: 0 },
                load: [1.87, 3.55, 4.2],
                uptime: 12048,
            },
        }
    }

    #[test]
    fn the_screen_is_laid_out_like_htop() {
        let lines: Vec<String> = lines(&snapshot(8), 60, 2).iter().map(text).collect();
        assert_eq!(
            lines,
            [
                "  1[                    0.0%]   5[||||||||||         40.0%] ",
                "  2[||                 10.0%]   6[||||||||||||       50.0%] ",
                "  3[|||||              20.0%]   7[||||||||||||||     60.0%] ",
                "  4[|||||||            30.0%]   8[|||||||||||||||||  70.0%] ",
                "Mem[|||||||||    4.00G/16.0G] Tasks: 2, 3 thr, 1 kthr; 1 running",
                "Swp[             0.00K/0.00K] Load average: 1.87 3.55 4.20",
                "                              Uptime: 03:20:48",
            ]
        );
    }

    #[test]
    fn many_processors_still_fit() {
        for cpus in [1, 2, 5, 16, 24, 64, 128, 256] {
            let page = Page::of(&snapshot(cpus));
            let height = page.lines.len() as f32 * page.font * LINE_H;
            assert!(height <= PIXELS.1 as f32 - 2.0 * PAD, "{cpus} processors: {height} pixels high");
            // Nothing is cut off at the right.
            for line in &page.lines {
                let width = text(line).chars().count() as f32 * page.font * CHAR_W;
                assert!(width <= PIXELS.0 as f32 - 2.0 * PAD, "{cpus} processors: {width} pixels wide");
            }
            assert!(page.lines.len() <= MAX_ROWS.max(cpus.div_ceil(MAX_COLUMNS)) + 3, "{cpus} processors");
            // Every processor has its meter.
            let meters: usize = page.lines.iter().map(|l| text(l).matches('%').count()).sum();
            assert_eq!(meters, cpus, "{cpus} processors");
        }
    }
}

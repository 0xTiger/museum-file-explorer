//! Previews that keep changing while they are open: the kernel's random
//! devices as a stream of their bytes scrolling by, as `cat /dev/urandom`
//! looks in a terminal; `/dev/zero` and `/dev/full` as an endless hex dump;
//! and a few `/proc` files that are re-read as they change.
//!
//! Like everything else here this only reads: a few hundred bytes of a
//! device at a time, or the start of the file, while its preview is open.

use std::collections::VecDeque;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use bevy::prelude::*;
use bevy::text::FontSource;

use crate::fsread::{self, Device};
use crate::hud::PreviewBody;
use crate::player::Preview;

/// Characters per line of the random devices, and lines shown.
const COLS: usize = 72;
const ROWS: usize = 34;
/// Seconds between updates, and the lines that scroll by in each.
const TICK: f32 = 0.05;
const LINES_PER_TICK: usize = 2;
/// Seconds between re-reads of a live file.
const LIVE_TICK: f32 = 0.5;

/// System fonts tried for the random devices: the built-in font only has
/// ASCII, and most of what they give is not.
const FONTS: &[&str] = &[
    "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
    "/usr/share/fonts/dejavu-sans-mono-fonts/DejaVuSansMono.ttf",
    "/usr/share/fonts/truetype/freefont/FreeMono.ttf",
    "/usr/share/fonts/truetype/noto/NotoMono-Regular.ttf",
    "/usr/share/fonts/truetype/liberation/LiberationMono-Regular.ttf",
];

pub struct NoisePlugin;

impl Plugin for NoisePlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, load_font).add_systems(
            Update,
            (stream_devices, refresh_live)
                .after(crate::player::PlayerSystems)
                .before(crate::hud::HudSystems),
        );
    }
}

/// A font with more than ASCII, if the system has one.
#[derive(Resource)]
struct NoiseFont(Option<Handle<Font>>);

fn load_font(mut commands: Commands, mut fonts: ResMut<Assets<Font>>) {
    let font = FONTS
        .iter()
        .find_map(|path| fsread::read_limited(path.as_ref(), 8 * 1024 * 1024).ok())
        .map(|bytes| fonts.add(Font::from_bytes(bytes)));
    commands.insert_resource(NoiseFont(font));
}

/// An open device and the lines of it on screen.
struct Stream {
    device: File,
    /// Shown as a hex dump instead of as text.
    hex: bool,
    /// A line kept above the scrolling ones.
    header: Option<&'static str>,
    lines: VecDeque<String>,
    /// The line of text being filled, and its length in characters.
    line: String,
    cols: usize,
    /// Bytes dumped so far.
    offset: u64,
    since_tick: f32,
}

impl Stream {
    /// Reads from the device until `count` more lines have scrolled in.
    fn advance(&mut self, count: usize, ascii_only: bool) -> std::io::Result<()> {
        if self.hex {
            self.advance_hex(count)?;
        } else {
            self.advance_text(count, ascii_only)?;
        }
        while self.lines.len() > ROWS {
            self.lines.pop_front();
        }
        Ok(())
    }

    fn advance_text(&mut self, count: usize, ascii_only: bool) -> std::io::Result<()> {
        let mut done = 0;
        let mut buf = [0u8; 256];
        while done < count {
            self.device.read_exact(&mut buf)?;
            for c in String::from_utf8_lossy(&buf).chars() {
                let end = match c {
                    '\n' | '\r' | '\x0b' | '\x0c' => true,
                    // A terminal would act on the other control characters.
                    c if c.is_control() => continue,
                    c => {
                        self.line.push(if ascii_only && !c.is_ascii() { '?' } else { c });
                        self.cols += 1;
                        self.cols == COLS
                    }
                };
                if end {
                    self.lines.push_back(std::mem::take(&mut self.line));
                    self.cols = 0;
                    done += 1;
                }
            }
        }
        Ok(())
    }

    fn advance_hex(&mut self, count: usize) -> std::io::Result<()> {
        for _ in 0..count {
            let mut buf = [0u8; 16];
            self.device.read_exact(&mut buf)?;
            let hex: Vec<String> = buf.iter().map(|b| format!("{b:02x}")).collect();
            let ascii: String = buf
                .iter()
                .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
                .collect();
            self.lines
                .push_back(format!("{:08x}  {}  |{ascii}|", self.offset, hex.join(" ")));
            self.offset += buf.len() as u64;
        }
        Ok(())
    }

    fn text(&self) -> String {
        self.header
            .into_iter()
            .chain(self.lines.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[derive(Default)]
struct State {
    /// The previewed path this state was worked out for.
    path: Option<PathBuf>,
    stream: Option<Stream>,
    /// The preview's usual font, while the stream's is in its place.
    usual_font: Option<FontSource>,
}

fn stream_devices(
    time: Res<Time>,
    font: Res<NoiseFont>,
    mut preview: ResMut<Preview>,
    mut body: Single<&mut TextFont, With<PreviewBody>>,
    mut state: Local<State>,
) {
    let path = preview.0.as_ref().map(|(p, _)| p);
    if state.path.as_ref() != path {
        state.path = path.cloned();
        state.stream = path.and_then(|p| {
            let (hex, header) = match fsread::device(p)? {
                Device::Random | Device::Urandom => (false, None),
                Device::Zero => (true, None),
                Device::Full => (
                    true,
                    Some("<reads as zeros; writing fails: No space left on device>\n"),
                ),
                Device::Null => return None,
            };
            Some(Stream {
                device: File::open(p).ok()?,
                hex,
                header,
                lines: VecDeque::new(),
                line: String::new(),
                cols: 0,
                offset: 0,
                // Start with a full screen.
                since_tick: TICK * (ROWS / LINES_PER_TICK) as f32,
            })
        });
        // Only the random devices need more than ASCII.
        let mangled = state.stream.as_ref().is_some_and(|s| !s.hex);
        match &font.0 {
            Some(font) if mangled => {
                if state.usual_font.is_none() {
                    state.usual_font = Some(std::mem::replace(&mut body.font, font.into()));
                }
            }
            _ => {
                if let Some(usual) = state.usual_font.take() {
                    body.font = usual;
                }
            }
        }
    }

    let Some(stream) = state.stream.as_mut() else {
        return;
    };
    stream.since_tick += time.delta_secs();
    let ticks = (stream.since_tick / TICK) as usize;
    if ticks == 0 {
        return;
    }
    stream.since_tick -= ticks as f32 * TICK;
    let lines = (ticks * LINES_PER_TICK).min(ROWS);
    let text = match stream.advance(lines, font.0.is_none()) {
        Ok(()) => stream.text(),
        Err(e) => format!("<cannot read: {e}>"),
    };
    if let Some((_, shown)) = preview.0.as_mut() {
        *shown = text;
    }
}

/// Re-reads the previewed file every `LIVE_TICK` if it is a live one.
fn refresh_live(
    time: Res<Time>,
    mut preview: ResMut<Preview>,
    // The path last looked at, whether it is live, and time since its read.
    mut state: Local<(Option<PathBuf>, bool, f32)>,
) {
    let path = preview.0.as_ref().map(|(p, _)| p);
    if state.0.as_ref() != path {
        *state = (path.cloned(), path.is_some_and(|p| fsread::is_live(p)), 0.0);
    }
    if !state.1 {
        return;
    }
    state.2 += time.delta_secs();
    if state.2 < LIVE_TICK {
        return;
    }
    state.2 = 0.0;
    let Some((path, shown)) = preview.0.as_ref() else {
        return;
    };
    let text = fsread::preview(path);
    // Only touch the preview (which redoes its text layout) on a change.
    if text != *shown
        && let Some((_, shown)) = preview.0.as_mut()
    {
        *shown = text;
    }
}

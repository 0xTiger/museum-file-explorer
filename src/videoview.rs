//! Video previews: the frames of a video file, for the HUD's preview panel,
//! from `ffmpeg`, which is run as a program of its own (it only reads the
//! file) and writes the frames to a pipe, one after the other, scaled to
//! the panel. Without `ffmpeg` installed there is no picture.
//!
//! The sound is the audio preview's business (see `audioview.rs`), which
//! plays what it can of the same file; the picture keeps time with it,
//! and so pauses and seeks as it does. A video with no sound that can be
//! played has a clock of its own, and the same keys; so has the picture
//! once the sound has finished.
//!
//! `ffmpeg` only goes forwards: for a jump (seeking, or playing again) it
//! is started afresh from that point in the file.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};

use bevy::asset::RenderAssetUsages;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

use crate::audioview::{AudioPreview, AudioViewSystems};
use crate::fsread;
use crate::imageview::{ImagePreview, MAX_DISPLAY};
use crate::player::Preview;

/// Frames per second the video is shown at, whatever it has.
const FPS: f32 = 24.0;
/// Frames decoded ahead of the one showing, at most: `ffmpeg` waits when
/// there are that many.
const AHEAD: usize = 4;
/// Frames taken from `ffmpeg` in one go, at most, when the picture is
/// behind.
const CATCH_UP: usize = 12;
/// The time jumps (rather than passes) when it goes back by more than
/// this, or on by more than that, in seconds.
const JUMP_BACK: f32 = 0.25;
const JUMP_ON: f32 = 1.0;
/// How far `[` and `]` seek in a video without sound, in seconds.
const SEEK_STEP: f32 = 5.0;
/// Small videos are enlarged at most this much.
const MAX_UPSCALE: f32 = 2.0;

pub struct VideoViewPlugin;

impl Plugin for VideoViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<VideoPreview>().add_systems(
            Update,
            play.after(crate::player::PlayerSystems).after(AudioViewSystems).before(crate::hud::HudSystems),
        );
    }
}

#[derive(Resource, Default)]
pub struct VideoPreview {
    /// File being shown.
    path: Option<PathBuf>,
    bytes: u64,
    /// The `ffmpeg` that is decoding it.
    session: Option<Session>,
    /// Why there is no picture, if there can't be.
    failed: Option<String>,
    /// The image the frames are put in, and its size in pixels.
    image: Option<(Handle<Image>, UVec2)>,
    /// The time of the frame that should be showing, in seconds, and what
    /// it was a moment ago.
    at: f32,
    /// For a video without sound: whether it is paused, and whether it
    /// has got to its end.
    paused: bool,
    ended: bool,
    /// What the preview's text last was set to here.
    text: String,
}

impl VideoPreview {
    /// Starts showing `path`, replacing any previous video.
    pub fn start(&mut self, path: PathBuf) {
        *self = Self { bytes: std::fs::metadata(&path).map_or(0, |m| m.len()), path: Some(path), ..default() };
    }
}

/// A frame: its size in pixels and its pixels, as RGBA.
type Frame = (UVec2, Vec<u8>);

/// An `ffmpeg` decoding a file from `start` seconds in, and the frames it
/// has got ready. It is stopped when this is dropped.
struct Session {
    child: Child,
    /// (Only ever taken from by the one system; the lock makes it a
    /// resource.)
    frames: Mutex<Receiver<Frame>>,
    start: f32,
    /// How many of its frames have been taken.
    taken: usize,
    /// Whether it has no more.
    done: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        // Its pipe goes with it, which ends the thread reading from it.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Session {
    fn start(path: &Path, start: f32) -> Result<Session, String> {
        let filter = format!(
            "fps={FPS},scale=w='min({},iw)':h='min({},ih)':force_original_aspect_ratio=decrease",
            MAX_DISPLAY.x, MAX_DISPLAY.y
        );
        let mut command = Command::new("ffmpeg");
        command
            // Nothing but the file itself is read, whatever it says.
            .args(["-v", "error", "-nostdin", "-protocol_whitelist", "file,pipe"])
            .args(["-ss", &format!("{start:.3}"), "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", &filter])
            // Each frame with its size in front of it.
            .args(["-f", "image2pipe", "-c:v", "ppm", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            // No console window.
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => "no picture: ffmpeg is not installed".to_string(),
            _ => format!("no picture: cannot run ffmpeg: {e}"),
        })?;
        let stdout = child.stdout.take().ok_or("no picture: ffmpeg has no output")?;
        let (send, frames) = sync_channel(AHEAD);
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            while let Some(frame) = read_frame(&mut reader) {
                if send.send(frame).is_err() {
                    break;
                }
            }
        });
        Ok(Session { child, frames: Mutex::new(frames), start, taken: 0, done: false })
    }
}

/// The next frame from `ffmpeg`: a binary PPM, which is "P6", the width,
/// the height and the largest value (255), then three bytes a pixel.
fn read_frame(reader: &mut impl BufRead) -> Option<Frame> {
    let mut header = [0u32; 3];
    let mut magic = [0u8; 2];
    reader.read_exact(&mut magic).ok()?;
    if &magic != b"P6" {
        return None;
    }
    for value in &mut header {
        let mut digits = String::new();
        loop {
            let mut byte = [0u8; 1];
            reader.read_exact(&mut byte).ok()?;
            match byte[0] {
                b'0'..=b'9' => digits.push(byte[0] as char),
                // The one space after a number ends it.
                _ if !digits.is_empty() => break,
                b' ' | b'\n' | b'\r' | b'\t' => {}
                _ => return None,
            }
        }
        *value = digits.parse().ok()?;
    }
    let [width, height, max] = header;
    if max != 255 || width == 0 || height == 0 || width > 8192 || height > 8192 {
        return None;
    }
    let mut rgb = vec![0u8; (width * height * 3) as usize];
    reader.read_exact(&mut rgb).ok()?;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for pixel in rgb.as_chunks::<3>().0 {
        rgba.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
    }
    Some((UVec2::new(width, height), rgba))
}

fn clock(secs: f32) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[allow(clippy::too_many_arguments)]
fn play(
    mut view: ResMut<VideoPreview>,
    mut preview: ResMut<Preview>,
    audio: Res<AudioPreview>,
    mut shown: ResMut<ImagePreview>,
    mut images: ResMut<Assets<Image>>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
) {
    let view = &mut *view;
    // Preview closed or switched to another file: stop, and take the
    // picture down.
    let showing = preview.0.as_ref().map(|(p, _)| p);
    if view.path.is_some() && view.path.as_ref() != showing {
        if let Some((handle, _)) = &view.image
            && shown.shown.as_ref().is_some_and(|(h, _)| h == handle)
        {
            shown.shown = None;
        }
        *view = default();
    }
    let Some(path) = view.path.clone() else {
        return;
    };

    // What time it is in the video: the sound's, while that is playing
    // (the first frame until it is known whether there is any), else its
    // own, which goes on from where the sound stopped. The keys are the
    // sound's if there is any.
    let before = view.at;
    let silent = !audio.loading() && !audio.has_sound();
    if let Some(position) = audio.position {
        view.at = position;
        (view.paused, view.ended) = (false, false);
    } else if !audio.loading() {
        if silent && keys.just_pressed(KeyCode::Space) {
            if view.ended {
                (view.at, view.ended, view.paused) = (0.0, false, false);
            } else {
                view.paused = !view.paused;
            }
        }
        for (key, step) in [(KeyCode::BracketLeft, -SEEK_STEP), (KeyCode::BracketRight, SEEK_STEP)] {
            if silent && keys.just_pressed(key) && !view.ended {
                view.at = (view.at + step).max(0.0);
            }
        }
        if !view.paused && !view.ended && view.image.is_some() {
            view.at += time.delta_secs();
        }
    }

    // `ffmpeg`, from the start, or from where the time has jumped to.
    let jumped = view.at < before - JUMP_BACK || view.at > before + JUMP_ON;
    if view.failed.is_none() && (view.session.is_none() || jumped) {
        view.session = None;
        match Session::start(&path, view.at) {
            Ok(session) => view.session = Some(session),
            Err(e) => view.failed = Some(e),
        }
    }

    // The frame it is time for: the last of those due by now.
    let mut latest = None;
    if let Some(session) = &mut view.session {
        let due = ((view.at - session.start) * FPS) as usize + 1;
        for _ in 0..CATCH_UP {
            if session.taken >= due {
                break;
            }
            match session.frames.get_mut().map_or(Err(TryRecvError::Disconnected), |frames| frames.try_recv()) {
                Ok(frame) => {
                    latest = Some(frame);
                    session.taken += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    session.done = true;
                    // Not one frame: not a video, as far as `ffmpeg` can tell.
                    if session.taken == 0 && session.start == 0.0 {
                        view.failed = Some("no picture: ffmpeg cannot show this file".into());
                    }
                    view.ended = audio.position.is_none() && session.taken < due;
                    break;
                }
            }
        }
    }
    if view.failed.is_some() {
        view.session = None;
    }
    if let Some((size, data)) = latest {
        match &view.image {
            Some((handle, had)) if *had == size => {
                if let Some(mut image) = images.get_mut(handle) {
                    image.data = Some(data);
                }
            }
            _ => {
                let image = Image::new(
                    Extent3d { width: size.x, height: size.y, depth_or_array_layers: 1 },
                    TextureDimension::D2,
                    data,
                    TextureFormat::Rgba8UnormSrgb,
                    RenderAssetUsages::MAIN_WORLD | RenderAssetUsages::RENDER_WORLD,
                );
                let handle = images.add(image);
                let scale = (MAX_DISPLAY / size.as_vec2()).min_element().min(MAX_UPSCALE);
                shown.shown = Some((handle.clone(), size.as_vec2() * scale));
                shown.reel = None;
                view.image = Some((handle, size));
            }
        }
    }

    // The sound says what there is to say, if there is any; else this.
    if !silent {
        return;
    }
    let state = match (&view.failed, view.image.is_some()) {
        (Some(why), _) => why.clone(),
        (None, false) => "starting...".into(),
        (None, true) if view.ended => format!("{}   finished - [Space] play again", clock(view.at)),
        (None, true) if view.paused => format!("{}   paused - [Space] resume   [ / ] seek 5 s", clock(view.at)),
        (None, true) => format!("{}   playing - [Space] pause   [ / ] seek 5 s", clock(view.at)),
    };
    let text = format!("{state}\nno sound that can be played - {}", fsread::human_size(view.bytes));
    if view.text != text
        && let Some((_, shown)) = preview.0.as_mut()
    {
        *shown = text.clone();
        view.text = text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames are read one after the other as `ffmpeg` writes them, and
    /// what isn't a frame ends it.
    #[test]
    fn frames_are_read_from_the_pipe() {
        let mut bytes = b"P6\n2 1\n255\n".to_vec();
        bytes.extend([1, 2, 3, 4, 5, 6]);
        bytes.extend(b"P6\n1 2\n255\n");
        bytes.extend([7, 8, 9, 10, 11, 12]);
        bytes.extend(b"P6\n1 1\n255\n\x01");
        let mut reader = std::io::Cursor::new(bytes);
        assert_eq!(read_frame(&mut reader), Some((UVec2::new(2, 1), vec![1, 2, 3, 255, 4, 5, 6, 255])));
        assert_eq!(read_frame(&mut reader), Some((UVec2::new(1, 2), vec![7, 8, 9, 255, 10, 11, 12, 255])));
        // Cut short.
        assert_eq!(read_frame(&mut reader), None);
        assert_eq!(read_frame(&mut std::io::Cursor::new(b"P5\n1 1\n255\n\x01".to_vec())), None);
        assert_eq!(read_frame(&mut std::io::Cursor::new(b"P6\n1 1\n65535\n\x01\x01".to_vec())), None);
    }

    /// With `ffmpeg` installed: a video it makes is decoded to frames of
    /// the size of the preview, from the start and from further in.
    #[test]
    fn ffmpeg_decodes_a_video() {
        let dir = std::env::temp_dir().join(format!("fv3d-video-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("test.mp4");
        let made = Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i", "testsrc=duration=2:size=1280x720:rate=30", "-pix_fmt", "yuv420p"])
            .arg(&file)
            .status();
        if !made.is_ok_and(|s| s.success()) {
            // No ffmpeg here (or none that can make a video).
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        for (start, frames) in [(0.0, 48), (1.5, 12)] {
            let session = Session::start(&file, start).unwrap();
            let got: Vec<Frame> = session.frames.lock().unwrap().iter().collect();
            assert!(got.len().abs_diff(frames) <= 2, "{} frames from {start}", got.len());
            assert!(got.iter().all(|(size, data)| *size == UVec2::new(600, 338) && data.len() == 600 * 338 * 4));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

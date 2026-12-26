//! Audio previews: plays an audio file through Bevy's audio output and
//! draws its waveform for the HUD's preview panel. The file is read (never
//! written) and decoded in the background.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use bevy::asset::RenderAssetUsages;
use bevy::audio::Source;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::tasks::futures_lite::future::yield_now;
use bevy::tasks::{AsyncComputeTaskPool, Task, block_on, poll_once};

use crate::fsread;
use crate::player::Preview;

/// On-screen size of the waveform in the preview panel (logical px).
pub const WAVE_DISPLAY: Vec2 = Vec2::new(600.0, 120.0);
/// Size of the waveform's texture: twice that, to stay sharp on dense screens.
const WAVE_W: usize = 1200;
const WAVE_H: usize = 240;
/// Frames summed up into one [`Bin`] while decoding.
const BIN_FRAMES: usize = 256;
/// How far `[` and `]` seek.
const SEEK_STEP: Duration = Duration::from_secs(5);

pub struct AudioViewPlugin;

impl Plugin for AudioViewPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AudioPreview>().add_systems(
            Update,
            (poll_tasks, control, describe)
                .chain()
                .in_set(AudioViewSystems)
                .after(crate::player::PlayerSystems)
                .before(crate::hud::HudSystems),
        );
    }
}

#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct AudioViewSystems;

#[derive(Resource, Default)]
pub struct AudioPreview {
    /// File being played (or loaded).
    path: Option<PathBuf>,
    loading: Option<Task<Result<Loaded, String>>>,
    scanning: Option<Task<Scan>>,
    info: Option<Info>,
    source: Option<Handle<AudioSource>>,
    /// The entity playing the file.
    player: Option<Entity>,
    /// Players of earlier files, to be despawned.
    stale: Vec<Entity>,
    /// The waveform, once the whole file has been decoded.
    pub wave: Option<Handle<Image>>,
    /// How far playback is through the file, 0 to 1.
    pub progress: f32,
    /// How far it is in seconds, while it is playing (or paused), not
    /// when it has finished: what a video's picture keeps time with.
    /// Sound that can't be played after all has finished at once.
    pub position: Option<f32>,
    /// Set if the file is a video, whose sound may well not be playable:
    /// then nothing is said about that.
    quiet: bool,
}

impl AudioPreview {
    /// Starts loading `path` in the background, replacing any previous file.
    pub fn start(&mut self, path: PathBuf) {
        self.clear();
        let p = path.clone();
        self.path = Some(path);
        self.loading = Some(AsyncComputeTaskPool::get().spawn(async move { load(p) }));
    }

    /// Starts loading the sound of the video at `path`, likewise. If it
    /// has none that can be played, there is none, and no complaint.
    pub fn start_quiet(&mut self, path: PathBuf) {
        self.start(path);
        self.quiet = true;
    }

    /// Whether the file has sound that can be played, as far as is known.
    pub fn has_sound(&self) -> bool {
        self.info.is_some()
    }

    /// Whether it isn't known yet if the file can be played.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    fn clear(&mut self) {
        self.stale.extend(self.player.take());
        // Dropping a task cancels it.
        *self = Self {
            stale: std::mem::take(&mut self.stale),
            ..default()
        };
    }
}

/// What is known about a file once it has been opened.
#[derive(Clone, Copy)]
struct Info {
    bytes: usize,
    sample_rate: u32,
    channels: u16,
    /// Not known for every format until the whole file has been decoded.
    duration: Option<Duration>,
}

struct Loaded {
    source: AudioSource,
    info: Info,
}

/// Min, max and sum of squares of a run of frames (channels averaged).
#[derive(Clone, Copy)]
struct Bin {
    min: f32,
    max: f32,
    sum_sq: f32,
    frames: u32,
}

impl Bin {
    const EMPTY: Bin = Bin {
        min: f32::MAX,
        max: f32::MIN,
        sum_sq: 0.0,
        frames: 0,
    };

    fn add(&mut self, v: f32) {
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.sum_sq += v * v;
        self.frames += 1;
    }

    fn merge(&mut self, other: &Bin) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
        self.sum_sq += other.sum_sq;
        self.frames += other.frames;
    }
}

struct Scan {
    image: Image,
    duration: Duration,
}

fn decoder(source: &AudioSource) -> Result<rodio::Decoder<Cursor<AudioSource>>, String> {
    // Built the way Bevy does to play it, but without panicking on files
    // that are not audio after all.
    rodio::Decoder::builder()
        .with_byte_len(source.bytes.len() as u64)
        .with_data(Cursor::new(source.clone()))
        .build()
        .map_err(|e| e.to_string())
}

/// Reads the file and checks it can be decoded; quick, so playback starts
/// before the waveform is ready.
fn load(path: PathBuf) -> Result<Loaded, String> {
    let bytes = fsread::read_limited(&path, fsread::MAX_AUDIO_BYTES).map_err(|e| e.to_string())?;
    let source = AudioSource {
        bytes: Arc::from(bytes),
    };
    let dec = decoder(&source)?;
    let info = Info {
        bytes: source.bytes.len(),
        sample_rate: dec.sample_rate().get(),
        channels: dec.channels().get(),
        duration: dec.total_duration(),
    };
    Ok(Loaded { source, info })
}

/// Decodes the whole file into [`Bin`]s.
async fn scan(source: AudioSource) -> Option<Scan> {
    let dec = decoder(&source).ok()?;
    let channels = dec.channels().get() as usize;
    let rate = dec.sample_rate().get();
    let mut bins = Vec::new();
    let mut bin = Bin::EMPTY;
    let mut frames = 0u64;
    let (mut acc, mut in_frame) = (0.0, 0);
    for sample in dec {
        acc += sample;
        in_frame += 1;
        if in_frame < channels {
            continue;
        }
        bin.add(acc / channels as f32);
        (acc, in_frame) = (0.0, 0);
        frames += 1;
        if bin.frames as usize == BIN_FRAMES {
            bins.push(std::mem::replace(&mut bin, Bin::EMPTY));
            // A point at which the task can be cancelled.
            if bins.len() % 256 == 0 {
                yield_now().await;
            }
        }
    }
    if bin.frames > 0 {
        bins.push(bin);
    }
    Some(Scan {
        image: draw(&bins),
        duration: Duration::from_secs_f64(frames as f64 / rate as f64),
    })
}

/// Draws the waveform: the peaks of each column of pixels, and brighter
/// inside them its RMS level.
fn draw(bins: &[Bin]) -> Image {
    const PEAK: [u8; 4] = [70, 120, 190, 255];
    const RMS: [u8; 4] = [150, 205, 255, 255];
    let mut data = vec![0u8; WAVE_W * WAVE_H * 4];
    let mid = (WAVE_H as f32 - 1.0) / 2.0;
    // Row of an amplitude between -1 (bottom) and 1 (top).
    let row = |v: f32| ((1.0 - v.clamp(-1.0, 1.0)) * mid).round() as usize;
    let mut fill = |x: usize, lo: f32, hi: f32, color: [u8; 4]| {
        for y in row(hi)..=row(lo) {
            let i = (y * WAVE_W + x) * 4;
            data[i..i + 4].copy_from_slice(&color);
        }
    };

    for x in 0..WAVE_W {
        let mut col = Bin::EMPTY;
        if !bins.is_empty() {
            let a = x * bins.len() / WAVE_W;
            let b = ((x + 1) * bins.len() / WAVE_W).max(a + 1);
            bins[a..b].iter().for_each(|bin| col.merge(bin));
        }
        if col.frames == 0 {
            fill(x, 0.0, 0.0, PEAK);
            continue;
        }
        let rms = (col.sum_sq / col.frames as f32).sqrt();
        fill(x, col.min, col.max, PEAK);
        fill(x, (-rms).max(col.min), rms.min(col.max), RMS);
    }

    Image::new(
        Extent3d {
            width: WAVE_W as u32,
            height: WAVE_H as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

fn spawn_player(commands: &mut Commands, source: Handle<AudioSource>) -> Entity {
    commands.spawn((AudioPlayer(source), PlaybackSettings::ONCE)).id()
}

fn poll_tasks(
    mut commands: Commands,
    mut view: ResMut<AudioPreview>,
    mut preview: ResMut<Preview>,
    mut sources: ResMut<Assets<AudioSource>>,
    mut images: ResMut<Assets<Image>>,
) {
    // Preview closed or switched to another file: stop playing.
    let showing = preview.0.as_ref().map(|(p, _)| p);
    if view.path.is_some() && view.path.as_ref() != showing {
        view.clear();
    }
    // Despawning a player stops its sound.
    for entity in view.stale.drain(..) {
        commands.entity(entity).despawn();
    }

    if let Some(result) = view.loading.as_mut().and_then(|t| block_on(poll_once(t))) {
        view.loading = None;
        match result {
            Ok(loaded) => {
                view.info = Some(loaded.info);
                let scanned = loaded.source.clone();
                view.scanning = Some(
                    AsyncComputeTaskPool::get().spawn(async move {
                        // A file that stops decoding half way has no waveform.
                        scan(scanned).await.unwrap_or_else(|| Scan {
                            image: draw(&[]),
                            duration: Duration::ZERO,
                        })
                    }),
                );
                let handle = sources.add(loaded.source);
                view.player = Some(spawn_player(&mut commands, handle.clone()));
                view.source = Some(handle);
            }
            Err(_) if view.quiet => {}
            Err(e) => {
                if let Some((_, text)) = preview.0.as_mut() {
                    *text = format!("<cannot play audio: {e}>");
                }
            }
        }
    }

    if let Some(scan) = view.scanning.as_mut().and_then(|t| block_on(poll_once(t))) {
        view.scanning = None;
        view.wave = Some(images.add(scan.image));
        if let Some(info) = view.info.as_mut()
            && scan.duration > Duration::ZERO
        {
            info.duration = Some(scan.duration);
        }
    }
}

/// Space pauses and resumes (or plays again from the start); `[` and `]` seek.
fn control(
    mut commands: Commands,
    keys: Res<ButtonInput<KeyCode>>,
    mut view: ResMut<AudioPreview>,
    sinks: Query<&AudioSink>,
) {
    let Some(sink) = view.player.and_then(|e| sinks.get(e).ok()) else {
        return;
    };
    if keys.just_pressed(KeyCode::Space) {
        if sink.empty() {
            if let (Some(old), Some(source)) = (view.player, view.source.clone()) {
                commands.entity(old).despawn();
                view.player = Some(spawn_player(&mut commands, source));
            }
            return;
        }
        sink.toggle_playback();
    }
    let pos = sink.position();
    let target = if keys.just_pressed(KeyCode::BracketLeft) {
        Some(pos.saturating_sub(SEEK_STEP))
    } else if keys.just_pressed(KeyCode::BracketRight) {
        Some(pos + SEEK_STEP)
    } else {
        None
    };
    if let Some(target) = target
        && let Err(e) = sink.try_seek(target)
    {
        warn!("cannot seek: {e}");
    }
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Keeps the playhead and the preview's text up to date.
fn describe(mut view: ResMut<AudioPreview>, mut preview: ResMut<Preview>, sinks: Query<&AudioSink>) {
    let Some(info) = view.info else {
        return;
    };
    let Some((_, text)) = preview.0.as_ref() else {
        return;
    };
    let sink = view.player.and_then(|e| sinks.get(e).ok());
    let finished = sink.is_some_and(|s| s.empty());
    let pos = match (sink, info.duration) {
        (Some(_), Some(d)) if finished => d,
        (Some(s), _) => s.position(),
        (None, _) => Duration::ZERO,
    };
    let progress = match info.duration {
        Some(d) if d > Duration::ZERO => (pos.as_secs_f32() / d.as_secs_f32()).clamp(0.0, 1.0),
        _ => 0.0,
    };
    if view.progress != progress {
        view.progress = progress;
    }
    let position = sink.filter(|_| !finished).map(|_| pos.as_secs_f32());
    if view.position != position {
        view.position = position;
    }

    let state = match sink {
        None => "starting...",
        Some(_) if finished => "finished - [Space] play again",
        Some(s) if s.is_paused() => "paused - [Space] resume   [ / ] seek 5 s",
        Some(_) => "playing - [Space] pause   [ / ] seek 5 s",
    };
    let channels = match info.channels {
        1 => "mono".into(),
        2 => "stereo".into(),
        n => format!("{n} channels"),
    };
    let mut s = format!(
        "{} / {}   {state}\n{} Hz {channels} - {}",
        clock(pos),
        info.duration.map_or("?".into(), clock),
        info.sample_rate,
        fsread::human_size(info.bytes as u64),
    );
    if view.scanning.is_some() {
        s += "\ndrawing waveform...";
    }
    // Only when it changed: writing makes the HUD lay the text out again.
    if *text != s
        && let Some((_, text)) = preview.0.as_mut()
    {
        *text = s;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A second of a 440 Hz sine as a 16-bit mono WAV file.
    fn sine_wav() -> Vec<u8> {
        let rate = 8000u32;
        let samples: Vec<i16> = (0..rate)
            .map(|i| ((i as f32 * 440.0 * std::f32::consts::TAU / rate as f32).sin() * 16000.0) as i16)
            .collect();
        let data_len = samples.len() as u32 * 2;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + data_len).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend(1u16.to_le_bytes()); // PCM
        wav.extend(1u16.to_le_bytes()); // mono
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(2u16.to_le_bytes());
        wav.extend(16u16.to_le_bytes());
        wav.extend(b"data");
        wav.extend(data_len.to_le_bytes());
        samples.iter().for_each(|s| wav.extend(s.to_le_bytes()));
        wav
    }

    #[test]
    fn scans_a_wav_file() {
        let source = AudioSource {
            bytes: Arc::from(sine_wav()),
        };
        let scan = block_on(scan(source)).expect("decodes");
        assert!((scan.duration.as_secs_f32() - 1.0).abs() < 0.01);
        // The sine peaks near half scale: the middle column is drawn about
        // half way up and down, and no further.
        let data = scan.image.data.as_ref().unwrap();
        let drawn = |y: usize| data[(y * WAVE_W + WAVE_W / 2) * 4 + 3] != 0;
        assert!(drawn(WAVE_H / 2) && drawn(WAVE_H * 3 / 10) && drawn(WAVE_H * 7 / 10));
        assert!(!drawn(WAVE_H / 10) && !drawn(WAVE_H * 9 / 10));
    }

    #[test]
    fn non_audio_is_rejected() {
        assert!(load(PathBuf::from("Cargo.toml")).is_err());
    }
}

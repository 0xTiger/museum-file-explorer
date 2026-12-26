//! Timings printed to stdout while the debug view is on (P), for finding
//! out what a hitch was spent on.
//!
//! Each frame the systems note how long they and their parts took (see
//! [`span`]) and so do the schedules (see [`mark`]); a frame that took [`SLOW_FRAME`] or longer is
//! printed with all of them. What is worth knowing whether the frame was slow
//! or not (a room laid out or built, a git command run) is printed as it
//! happens, with [`log`]. While the debug view is off all of it costs a load
//! of an atomic.

use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Frames at least this long are printed.
const SLOW_FRAME: Duration = Duration::from_millis(50);

/// Parts of a slow frame shorter than this are left out.
const WORTH_LISTING: Duration = Duration::from_micros(500);

static ON: AtomicBool = AtomicBool::new(false);
static STARTED: LazyLock<Instant> = LazyLock::new(Instant::now);
static FRAME: LazyLock<Mutex<Frame>> = LazyLock::new(Mutex::default);

/// Directories listed and entries read in them (see `fsread::list_dir`)
/// since the program started.
static DIRS: AtomicU64 = AtomicU64::new(0);
static ENTRIES: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The span going on in this thread, as its place in `Frame::spans`.
    /// Systems run on several threads, each with spans of its own.
    static CURRENT: Cell<Option<usize>> = const { Cell::new(None) };
}

struct Entry {
    name: &'static str,
    /// The span it is a part of, as its place in `Frame::spans`.
    parent: Option<usize>,
    /// `None` while it is still going on.
    took: Option<Duration>,
    note: String,
}

/// A part of the frame between two [`mark`]s.
struct Phase {
    name: &'static str,
    took: Duration,
    /// Where in `Frame::spans` those begun during it end.
    spans_end: usize,
}

#[derive(Default)]
struct Frame {
    /// When the frame began, once one has begun since the view came on.
    began: Option<Instant>,
    /// When the last [`mark`] was.
    marked: Option<Instant>,
    spans: Vec<Entry>,
    phases: Vec<Phase>,
    /// [`listed`] when the frame began.
    listed: (u64, u64),
}

pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_on(on: bool) {
    if on {
        let mut frame = FRAME.lock().unwrap();
        *frame = Frame::default();
        LazyLock::force(&STARTED);
    }
    ON.store(on, Ordering::Relaxed);
    if on {
        log(|| format!("timings on: frames of {} ms or more are listed", SLOW_FRAME.as_millis()));
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn print(text: &str) {
    let at = STARTED.elapsed().as_secs_f64();
    // A stdout that is closed is no reason to stop.
    let _ = writeln!(std::io::stdout().lock(), "[perf {at:9.3}s] {text}");
}

/// Prints what `text` gives, if the debug view is on. From any thread.
pub fn log(text: impl FnOnce() -> String) {
    if on() {
        print(&text());
    }
}

/// Notes that a directory was listed, and the metadata of `entries` of
/// its entries read.
pub fn count_listing(entries: usize) {
    DIRS.fetch_add(1, Ordering::Relaxed);
    count_entries(entries);
}

/// Notes that the metadata of `entries` entries was read.
pub fn count_entries(entries: usize) {
    ENTRIES.fetch_add(entries as u64, Ordering::Relaxed);
}

/// Directories listed and entries read in them so far: the difference of
/// two of these is what something read.
pub fn listed() -> (u64, u64) {
    (DIRS.load(Ordering::Relaxed), ENTRIES.load(Ordering::Relaxed))
}

/// A part of a frame being timed, until it is dropped.
pub struct Span {
    index: Option<usize>,
    /// The span that was going on in this thread when this one began.
    parent: Option<usize>,
    started: Instant,
}

/// Times a part of the frame, from now until what is returned is dropped.
/// Parts begun meanwhile in the same thread are listed under it. For what
/// begins and ends within a frame: a system, or a part of one.
pub fn span(name: &'static str) -> Span {
    let started = Instant::now();
    if !on() {
        return Span { index: None, parent: None, started };
    }
    let mut frame = FRAME.lock().unwrap();
    let parent = CURRENT.get();
    frame.spans.push(Entry { name, parent, took: None, note: String::new() });
    let index = frame.spans.len() - 1;
    CURRENT.set(Some(index));
    Span { index: Some(index), parent, started }
}

impl Span {
    /// How long it has been going on.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Something to list beside it: which room, how many of what.
    pub fn note(&self, text: impl FnOnce() -> String) {
        if let Some(index) = self.index
            && let Some(entry) = FRAME.lock().unwrap().spans.get_mut(index)
        {
            entry.note = text();
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        let Some(index) = self.index else {
            return;
        };
        CURRENT.set(self.parent);
        let mut frame = FRAME.lock().unwrap();
        if let Some(entry) = frame.spans.get_mut(index) {
            entry.took = Some(self.started.elapsed());
        }
    }
}

/// Notes the time since the last mark as the part of the frame called
/// `name`, with the spans begun since then as parts of it.
pub fn mark(name: &'static str) {
    if !on() {
        return;
    }
    let now = Instant::now();
    let mut frame = FRAME.lock().unwrap();
    if let Some(marked) = frame.marked.replace(now)
        && frame.began.is_some()
    {
        let spans_end = frame.spans.len();
        frame.phases.push(Phase { name, took: now - marked, spans_end });
    }
}

/// Adds the lines for the span at `index` and its parts to `text`.
fn list(text: &mut String, spans: &[Entry], index: usize, depth: usize) {
    let e = &spans[index];
    let took = e.took.unwrap_or_default();
    if took < WORTH_LISTING {
        return;
    }
    *text += &format!("\n{:indent$}{:9.2} ms  {}", "", ms(took), e.name, indent = 4 + 2 * depth);
    if !e.note.is_empty() {
        *text += &format!("  [{}]", e.note);
    }
    // A part comes after what it is a part of.
    for child in index + 1..spans.len() {
        if spans[child].parent == Some(index) {
            list(text, spans, child, depth + 1);
        }
    }
}

/// Ends the frame, and prints it if it was slow. `current` is the room
/// the player is in.
pub fn end_frame(current: &Path) {
    if !on() {
        return;
    }
    let now = Instant::now();
    let mut frame = FRAME.lock().unwrap();
    let listed_now = listed();
    if let Some(began) = frame.began
        && now - began >= SLOW_FRAME
    {
        let mut text = format!(
            "SLOW FRAME {:.1} ms in {} ({} directories listed, {} entries read)",
            ms(now - began),
            current.display(),
            listed_now.0 - frame.listed.0,
            listed_now.1 - frame.listed.1,
        );
        let mut from = 0;
        for phase in &frame.phases {
            text += &format!("\n    {:9.2} ms  {}", ms(phase.took), phase.name);
            let to = phase.spans_end.min(frame.spans.len());
            for index in from..to {
                // Not one left over from before the view came on.
                if frame.spans[index].parent.is_none_or(|p| p >= index) {
                    list(&mut text, &frame.spans, index, 1);
                }
            }
            from = to;
        }
        print(&text);
    }
    frame.began = Some(now);
    frame.marked = Some(now);
    frame.spans.clear();
    frame.phases.clear();
    frame.listed = listed_now;
}

/// The stages of the render world's frame so far, which is timed apart
/// from the main world's: it runs in a thread of its own, a frame behind.
#[derive(Default)]
struct RenderFrame {
    began: Option<Instant>,
    marked: Option<Instant>,
    stages: Vec<(&'static str, Duration)>,
}

static RENDER: LazyLock<Mutex<RenderFrame>> = LazyLock::new(Mutex::default);

/// Notes that the render world's frame begins.
pub fn render_begin() {
    if !on() {
        return;
    }
    let now = Instant::now();
    *RENDER.lock().unwrap() = RenderFrame { began: Some(now), marked: Some(now), stages: Vec::new() };
}

/// Notes the time since the last stage of the render world's frame as
/// the stage called `name`, and with `last` ends the frame, printing it if
/// it was slow. The main world waits for a slow one, which shows there as
/// time outside the schedules.
pub fn render_mark(name: &'static str, last: bool) {
    if !on() {
        return;
    }
    let now = Instant::now();
    let mut frame = RENDER.lock().unwrap();
    let (Some(began), Some(marked)) = (frame.began, frame.marked.replace(now)) else {
        return;
    };
    frame.stages.push((name, now - marked));
    if !last {
        return;
    }
    if now - began >= SLOW_FRAME {
        let mut text = format!("SLOW RENDER {:.1} ms (the frame after the one the main world is at)", ms(now - began));
        for (name, took) in &frame.stages {
            text += &format!("\n    {:9.2} ms  {name}", ms(*took));
        }
        print(&text);
    }
    frame.began = None;
}

//! The plant of the three halls that show the machine itself (on Linux):
//!
//! * `/dev` is a machine hall. Its disks are cabinets with a stack of
//!   platters turning on top, the larger and the more platters the more
//!   the disk holds; the terminals that always mean something (`console`,
//!   `tty`, `tty0`, `ptmx`) are teletypes; and `null` is a pit in the
//!   floor. The other devices are books as anywhere else.
//! * `/boot` is an engine house: each kernel image is an engine, and that
//!   of the kernel that is running runs.
//! * `/sys` is a boiler room: a boiler whose pipes run along the ceiling
//!   to every doorway, and a board of gauges that show what the machine's
//!   sensors read (temperatures, fans, how full the battery is), kept up
//!   to date for as long as they are looked at.
//!
//! What stands on the floor of such a hall is a [`Fixture`]. Which there
//! are and where they stand is decided here; what they look like and how
//! they move is the business of `world/machinery.rs`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

use bevy::prelude::*;

use crate::fsread::{self, EntryKind, FsEntry};
use crate::layout::Place;

/// Which of the halls a folder is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hall {
    Dev,
    Sys,
    Boot,
}

impl Hall {
    /// The hall `path` is, if it is one.
    pub fn of(path: &Path) -> Option<Hall> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        match path.to_str()? {
            "/dev" => Some(Hall::Dev),
            "/sys" => Some(Hall::Sys),
            "/boot" => Some(Hall::Boot),
            _ => None,
        }
    }
}

/// What a sensor measures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorKind {
    /// Degrees Celsius.
    Temp,
    /// Turns per minute.
    Fan,
    /// How full a battery is, in percent of what it held when new (see
    /// [`battery`]).
    Battery,
}

impl SensorKind {
    /// What the number in a sensor's file comes to: temperatures are kept
    /// in thousandths of a degree.
    pub fn scale(self, raw: f32) -> f32 {
        match self {
            SensorKind::Temp => raw / 1000.0,
            SensorKind::Fan | SensorKind::Battery => raw,
        }
    }

    /// The readings at either end of its gauge's scale.
    pub fn range(self) -> (f32, f32) {
        match self {
            SensorKind::Temp | SensorKind::Battery => (0.0, 100.0),
            SensorKind::Fan => (0.0, 6000.0),
        }
    }

    /// How far along its gauge's scale a reading is, from 0 to 1.
    pub fn fraction(self, value: f32) -> f32 {
        let (lo, hi) = self.range();
        ((value - lo) / (hi - lo)).clamp(0.0, 1.0)
    }

    /// A reading as its gauge's label has it (in ASCII: the font has no
    /// degree sign), with what else there is to say of it (`note`): a
    /// battery's is written as `i3status` writes it, `FULL 86.55%`.
    pub fn write(self, value: f32, note: Option<&str>) -> String {
        match self {
            SensorKind::Temp => format!("{value:.0} C"),
            SensorKind::Fan => format!("{value:.0} rpm"),
            SensorKind::Battery => format!("{} {value:.2}%", note.unwrap_or("UNK")),
        }
    }
}

/// One of the machine's sensors, which has a gauge.
#[derive(Clone, Debug)]
pub struct Sensor {
    pub kind: SensorKind,
    /// What it is called on its gauge.
    pub name: String,
    /// The file its reading is in: what is read when the gauge is.
    pub entry: FsEntry,
}

/// What a fixture is.
#[derive(Clone, Debug)]
pub enum FixtureKind {
    /// A disk: so many platters of this radius.
    Disk { platters: usize, radius: f32 },
    Teletype,
    /// `/dev/null`: a hole in the floor.
    Pit,
    /// A kernel's engine, which runs if the kernel does.
    Motor { running: bool },
    Boiler,
    /// The board of gauges, one for each sensor.
    Gauges(Vec<Sensor>),
}

/// Something that stands on the floor of a hall.
#[derive(Clone, Debug)]
pub struct Fixture {
    pub kind: FixtureKind,
    /// The middle of its footprint on the floor (room space); its front is
    /// towards +z of this frame.
    pub place: Place,
    /// The file it stands for, which is looked at and read as a book is.
    pub entry: Option<FsEntry>,
    /// What its label says, if anything.
    pub label: String,
}

/// Half the side of the pit's square hole, and the width of the kerb
/// round it.
pub const PIT_HALF: f32 = 0.6;
pub const PIT_KERB: f32 = 0.18;
/// Height of the top of a disk's cabinet, on which its platters turn.
pub const CABINET_H: f32 = 0.75;
/// How far apart a disk's platters are, one above the other.
pub const PLATTER_PITCH: f32 = 0.07;
/// The boiler's tank: its radius, its length and the height of its axis.
pub const BOILER_R: f32 = 0.9;
pub const BOILER_LEN: f32 = 3.2;
pub const BOILER_Y: f32 = 1.25;
/// Most gauges side by side on the board, the room each takes there, and
/// the height of the board's lower edge.
pub const GAUGE_COLUMNS: usize = 4;
pub const GAUGE_PITCH: Vec2 = Vec2::new(0.6, 0.62);
pub const GAUGE_BOARD_Y: f32 = 1.05;

impl FixtureKind {
    /// Half its footprint (x, z in its own frame) and its height: the box
    /// that is walked into, and that counts as looking at it.
    pub fn half(&self) -> Vec3 {
        match self {
            FixtureKind::Disk { platters, radius } => {
                let half = radius + 0.08;
                Vec3::new(half, CABINET_H + 0.1 + *platters as f32 * PLATTER_PITCH, half)
            }
            FixtureKind::Teletype => Vec3::new(0.36, 1.3, 0.42),
            FixtureKind::Pit => Vec3::new(PIT_HALF + PIT_KERB, 0.95, PIT_HALF + PIT_KERB),
            FixtureKind::Motor { .. } => Vec3::new(0.95, 1.15, 0.45),
            FixtureKind::Boiler => Vec3::new(BOILER_R + 0.05, BOILER_Y + BOILER_R + 0.35, BOILER_LEN / 2.0 + 0.1),
            FixtureKind::Gauges(sensors) => {
                let (columns, rows) = gauge_grid(sensors.len());
                Vec3::new(
                    columns as f32 * GAUGE_PITCH.x / 2.0 + 0.15,
                    GAUGE_BOARD_Y + rows as f32 * GAUGE_PITCH.y + 0.1,
                    // Thicker than the board: too thick to be walked
                    // through between one step and the next.
                    0.15,
                )
            }
        }
    }
}

/// How many gauges there are side by side and above each other on a board
/// of `n`.
pub fn gauge_grid(n: usize) -> (usize, usize) {
    (n.clamp(1, GAUGE_COLUMNS), n.div_ceil(GAUGE_COLUMNS).max(1))
}

/// Where gauge `i` of `n` is on its board, in the board's frame: the
/// middle of its dial, on the board's front face.
pub fn gauge_at(i: usize, n: usize) -> Vec3 {
    let (columns, rows) = gauge_grid(n);
    let (column, row) = (i % GAUGE_COLUMNS, i / GAUGE_COLUMNS);
    Vec3::new(
        (column as f32 - (columns as f32 - 1.0) / 2.0) * GAUGE_PITCH.x,
        GAUGE_BOARD_Y + (rows - row) as f32 * GAUGE_PITCH.y - 0.26,
        0.03,
    )
}

/// What is to stand in a hall, before it is known where.
pub type Item = (FixtureKind, Option<FsEntry>, String);

/// Most disks and most engines that get a fixture: the rest stay books.
const MAX_DISKS: usize = 10;
const MAX_MOTORS: usize = 8;
/// The terminals that are teletypes.
const TELETYPES: [&str; 4] = ["console", "tty", "tty0", "ptmx"];

/// How a disk of `bytes` looks: how many platters, and their radius. One
/// platter up to 10 GiB, and one more for every ten times that, up to five.
fn disk_shape(bytes: u64) -> (usize, f32) {
    let gib = bytes as f64 / (1u64 << 30) as f64;
    let platters = (gib.max(1.0).log10().floor() as usize + 1).min(5);
    (platters, 0.22 + 0.06 * platters as f32)
}

/// Takes out of `files` (those of `/dev`) the devices that are fixtures,
/// and returns those. `disk_bytes` tells what a whole disk of that name
/// holds, and gives nothing for whatever isn't one.
pub fn dev_items(files: &mut Vec<FsEntry>, disk_bytes: impl Fn(&str) -> Option<u64>) -> Vec<Item> {
    let device = |f: &FsEntry| f.kind == EntryKind::Other && !f.is_symlink && !f.broken_link;
    let mut take = |wanted: &dyn Fn(&FsEntry) -> bool| -> Vec<FsEntry> {
        let (taken, kept) = std::mem::take(files).into_iter().partition(|f| device(f) && wanted(f));
        *files = kept;
        taken
    };
    let mut items = Vec::new();
    for pit in take(&|f| f.name == "null") {
        let label = pit.name.clone();
        items.push((FixtureKind::Pit, Some(pit), label));
    }
    for teletype in take(&|f| TELETYPES.contains(&f.name.as_str())) {
        let label = teletype.name.clone();
        items.push((FixtureKind::Teletype, Some(teletype), label));
    }
    // Disks that hold something; those that are only files or memory
    // dressed up as disks come after the real ones.
    let stand_in = |name: &str| ["loop", "ram", "zram"].iter().any(|p| name.starts_with(p));
    let mut disks: Vec<(FsEntry, u64)> = take(&|f| disk_bytes(&f.name).is_some_and(|b| b > 0))
        .into_iter()
        .map(|f| {
            let bytes = disk_bytes(&f.name).unwrap_or(0);
            (f, bytes)
        })
        .collect();
    disks.sort_by_key(|(f, _)| stand_in(&f.name));
    // Those there is no room for are books again.
    for (disk, _) in disks.drain(MAX_DISKS.min(disks.len())..) {
        files.push(disk);
    }
    fsread::sort_entries(files);
    for (disk, bytes) in disks {
        let (platters, radius) = disk_shape(bytes);
        let label = format!("{}\n{}", disk.name, fsread::human_size(bytes));
        items.push((FixtureKind::Disk { platters, radius }, Some(disk), label));
    }
    items
}

/// Whether a file of `/boot` is a kernel's image, by its name.
fn is_kernel(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    ["vmlinuz", "vmlinux", "bzimage"].iter().any(|p| name.starts_with(p))
        || (name.starts_with("kernel") && name.ends_with(".img"))
}

/// Takes out of `files` (those of `/boot`) the kernel images, and returns
/// an engine for each. The one whose name ends in `release` (what the
/// running kernel calls itself) is running; where the images aren't named
/// after their versions and there is only one, it is that one.
pub fn boot_items(files: &mut Vec<FsEntry>, release: Option<&str>) -> Vec<Item> {
    let kernel = |f: &FsEntry| f.kind == EntryKind::File && !f.is_symlink && is_kernel(&f.name);
    let mut kernels = Vec::new();
    files.retain(|f| {
        let taken = kernels.len() < MAX_MOTORS && kernel(f);
        if taken {
            kernels.push(f.clone());
        }
        !taken
    });
    let version = |f: &FsEntry| f.name.split_once('-').map(|(_, v)| v.to_string());
    let named = kernels.iter().position(|f| release.is_some() && version(f).as_deref() == release);
    let running = named.or((kernels.len() == 1).then_some(0));
    kernels
        .into_iter()
        .enumerate()
        .map(|(i, f)| {
            let running = running == Some(i);
            let name = version(&f).unwrap_or_else(|| f.name.clone());
            let label = if running { format!("{name}\nrunning") } else { name };
            (FixtureKind::Motor { running }, Some(f), label)
        })
        .collect()
}

/// What stands in `/sys`: the boiler, and a board for the gauges of
/// `sensors` if there are any.
pub fn sys_items(sensors: Vec<Sensor>) -> Vec<Item> {
    let mut items = vec![(FixtureKind::Boiler, None, String::new())];
    if !sensors.is_empty() {
        items.push((FixtureKind::Gauges(sensors), None, String::new()));
    }
    items
}

/// How far from the centre line the two lines of fixtures stand, how far
/// in the first of them are, and how far apart they are down the room.
const LINE_X: f32 = 2.0;
const FIRST_Z: f32 = 4.2;
const PITCH: f32 = 2.8;
/// Floor kept free beyond the last of them.
const BEYOND: f32 = 2.2;

/// Stands the items of a hall on its floor, and returns them with the
/// least depth the room needs for them. The boiler is on the centre line,
/// its fire door towards the entrance, with the gauges beside it. All
/// else stands in two lines down the room, one on either side of the
/// middle aisle and facing it, nearest the entrance first.
pub fn arrange(items: Vec<Item>) -> (Vec<Fixture>, f32) {
    let mut fixtures = Vec::new();
    let mut depth: f32 = 0.0;
    let mut lined = 0;
    for (kind, entry, label) in items {
        let half = kind.half();
        let place = match kind {
            FixtureKind::Boiler => Place::new(Vec3::new(0.0, 0.0, -(FIRST_Z + 0.8 + half.z)), 0),
            // Level with the boiler's fire door, a way through between them.
            FixtureKind::Gauges(_) => Place::new(Vec3::new(BOILER_R + 0.9 + half.x, 0.0, -(FIRST_Z + 0.8)), 0),
            _ => {
                let (side, quarter) = if lined % 2 == 0 { (-1.0, 1) } else { (1.0, 3) };
                let z = -(FIRST_Z + (lined / 2) as f32 * PITCH);
                lined += 1;
                Place::new(Vec3::new(side * LINE_X, 0.0, z), quarter)
            }
        };
        // What stands in the lines is turned a quarter.
        let reach = if place.is_square() && place.rotate(Vec3::Z).x != 0.0 { half.x } else { half.z };
        depth = depth.max(reach - place.pos.z + BEYOND);
        fixtures.push(Fixture { kind, place, entry, label });
    }
    (fixtures, depth)
}

/// What the whole disk called `name` holds, in bytes, if there is one.
pub fn disk_bytes(name: &str) -> Option<u64> {
    if name.contains(['/', '.']) {
        return None;
    }
    // In sectors of 512 bytes, whatever the disk's own are.
    let sectors: u64 = std::fs::read_to_string(format!("/sys/block/{name}/size")).ok()?.trim().parse().ok()?;
    Some(sectors * 512)
}

/// What the running kernel calls itself.
pub fn kernel_release() -> Option<String> {
    let release = std::fs::read_to_string("/proc/sys/kernel/osrelease").ok()?;
    Some(release.trim().to_string())
}

/// Most gauges on the board.
const MAX_GAUGES: usize = 8;

/// The names in `dir`, those that end in numbers in the order of those.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let number = |name: &str| -> u32 {
        let digits: String = name.chars().filter(char::is_ascii_digit).collect();
        digits.parse().unwrap_or(0)
    };
    names.sort_by(|a, b| number(a).cmp(&number(b)).then(a.cmp(b)));
    names
}

/// Which of the sensors found get a gauge, of at most `max`: every
/// battery and fan there is room for, then the temperatures, one from
/// each chip in turn (`chips`: those of each chip) rather than all of the
/// first chip's, which may well have one for every core.
fn choose<T>(batteries: Vec<T>, fans: Vec<T>, chips: Vec<Vec<T>>, max: usize) -> Vec<T> {
    let mut chosen: Vec<T> = batteries.into_iter().take(2).chain(fans.into_iter().take(2)).collect();
    let mut chips: Vec<_> = chips.into_iter().map(Vec::into_iter).collect();
    loop {
        let before = chosen.len();
        for chip in &mut chips {
            if chosen.len() < max {
                chosen.extend(chip.next());
            }
        }
        if chosen.len() == before {
            return chosen;
        }
    }
}

/// The machine's sensors that get a gauge: what `/sys/class/hwmon` and
/// `/sys/class/power_supply` have. From now on they can be read (see
/// [`reading`]).
pub fn sensors() -> Vec<Sensor> {
    let read = |path: &Path| std::fs::read_to_string(path).ok().map(|s| s.trim().to_string());
    let sensor = |kind: SensorKind, name: String, input: PathBuf| {
        // Only what can be read now gets a gauge.
        read(&input)?.parse::<f32>().ok()?;
        Some(Sensor { kind, name, entry: fsread::entry_at(&input) })
    };
    let mut fans = Vec::new();
    let mut chips = Vec::new();
    let hwmon = Path::new("/sys/class/hwmon");
    for chip in names_in(hwmon) {
        let dir = hwmon.join(&chip);
        let chip_name = read(&dir.join("name")).unwrap_or(chip);
        let mut temps = Vec::new();
        for file in names_in(&dir) {
            let Some(stem) = file.strip_suffix("_input") else {
                continue;
            };
            let kind = if stem.starts_with("temp") {
                SensorKind::Temp
            } else if stem.starts_with("fan") {
                SensorKind::Fan
            } else {
                continue;
            };
            // What the sensor is called, or failing that its chip and
            // which of the chip's it is.
            let name = read(&dir.join(format!("{stem}_label")))
                .filter(|label| !label.is_empty())
                .unwrap_or_else(|| format!("{chip_name} {}", stem.trim_start_matches(|c: char| c.is_ascii_alphabetic())));
            let list = if kind == SensorKind::Temp { &mut temps } else { &mut fans };
            list.extend(sensor(kind, name, dir.join(&file)));
        }
        chips.push(temps);
    }
    let mut batteries = Vec::new();
    let supplies = Path::new("/sys/class/power_supply");
    for supply in names_in(supplies) {
        let dir = supplies.join(&supply);
        if read(&dir.join("type")).as_deref() == Some("Battery") {
            batteries.extend(sensor(SensorKind::Battery, supply, dir.join("capacity")));
        }
    }
    let chosen = choose(batteries, fans, chips, MAX_GAUGES);
    *WATCHED.lock().unwrap() = chosen.iter().map(|s| s.entry.path.clone()).collect();
    chosen
}

/// How often the sensors are read.
const TICK: Duration = Duration::from_secs(1);
/// How long after they were last wanted the reading goes on.
const WANTED_FOR: Duration = Duration::from_secs(3);

/// The files of the sensors that have gauges.
static WATCHED: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
/// What a sensor last read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// The number as it is in the sensor's file (see
    /// [`SensorKind::scale`]); a battery's is worked out (see [`battery`]).
    pub value: f32,
    /// What a battery is doing, in short.
    pub note: Option<&'static str>,
}

/// What was last read from each of them.
static READINGS: LazyLock<Mutex<Arc<HashMap<PathBuf, Reading>>>> = LazyLock::new(Mutex::default);

/// What a battery is doing, as `i3status` abbreviates what the kernel
/// says of it.
fn battery_status(status: &str) -> &'static str {
    match status.trim() {
        "Charging" => "CHR",
        "Discharging" => "BAT",
        "Full" => "FULL",
        "Not charging" => "IDLE",
        _ => "UNK",
    }
}

/// How full a battery is, in percent of what it was designed to hold,
/// given what it holds now and that.
fn battery_percent(now: f32, full_design: f32) -> Option<f32> {
    (full_design > 0.0).then(|| now / full_design * 100.0)
}

/// The reading of the battery whose `capacity` file is given (nothing
/// for a file that isn't one). That file says how full the battery is as
/// a share of what it can still hold, which shrinks as it ages: a worn
/// battery charged as far as it will go is at 100 there. What is shown
/// is its charge as a share of what it held when new, which is what
/// `i3status` shows unless told otherwise, so a worn battery never gets
/// to 100; the number in the file only where the battery doesn't say
/// what it was designed to hold.
fn battery(capacity: &Path, raw: f32) -> Option<Reading> {
    if capacity.file_name()? != "capacity" {
        return None;
    }
    let dir = capacity.parent()?;
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let number = |name: &str| -> Option<f32> { read(name)?.trim().parse().ok() };
    // In units of charge or of energy, whichever the battery counts in.
    let share = |unit: &str| battery_percent(number(&format!("{unit}_now"))?, number(&format!("{unit}_full_design"))?);
    Some(Reading {
        value: share("charge").or_else(|| share("energy")).unwrap_or(raw),
        note: Some(battery_status(&read("status").unwrap_or_default())),
    })
}
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
/// When the sensors were last wanted, in milliseconds since [`EPOCH`].
static WANTED_AT: AtomicU64 = AtomicU64::new(0);

/// Keeps the sensors being read for the next few seconds, and starts the
/// reading if need be. To be called for as long as there are gauges.
pub fn want() {
    WANTED_AT.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(poll);
    });
}

/// What was last read from the sensor whose file is `input`, if it has
/// been read.
pub fn reading(input: &Path) -> Option<Reading> {
    READINGS.lock().unwrap().get(input).copied()
}

/// The reading thread: every sensor every tick while wanted, else nothing.
/// A thread of its own because some sensors take their time to answer.
fn poll() {
    loop {
        let wanted_at = Duration::from_millis(WANTED_AT.load(Ordering::Relaxed));
        if EPOCH.elapsed().saturating_sub(wanted_at) > WANTED_FOR {
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let now = Instant::now();
        let watched = WATCHED.lock().unwrap().clone();
        let readings: HashMap<PathBuf, Reading> = watched
            .into_iter()
            .filter_map(|input| {
                let raw = std::fs::read_to_string(&input).ok()?.trim().parse().ok()?;
                let reading = battery(&input, raw).unwrap_or(Reading { value: raw, note: None });
                Some((input, reading))
            })
            .collect();
        *READINGS.lock().unwrap() = Arc::new(readings);
        std::thread::sleep(TICK.saturating_sub(now.elapsed()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> FsEntry {
        FsEntry {
            name: name.into(),
            path: Path::new("/somewhere").join(name),
            kind,
            is_symlink: false,
            broken_link: false,
            size: 0,
            child_count: None,
            modified: None,
            readonly: false,
            executable: false,
        }
    }

    fn names(files: &[FsEntry]) -> Vec<&str> {
        files.iter().map(|f| f.name.as_str()).collect()
    }

    /// The pit, the teletypes and the disks that hold something leave the
    /// shelves, real disks before stand-ins; partitions, empty disks and
    /// links stay books, and so do the disks there is no room for.
    #[test]
    fn devices_become_fixtures() {
        let gib = 1u64 << 30;
        let mut files: Vec<FsEntry> = ["loop0", "loop1", "null", "nvme0n1", "nvme0n1p1", "sda", "tty", "tty0", "tty7", "zero"]
            .map(|n| entry(n, EntryKind::Other))
            .into();
        files.push(FsEntry { is_symlink: true, ..entry("console", EntryKind::Other) });
        files.push(entry("notes", EntryKind::File));
        let sizes = |name: &str| match name {
            "loop0" => Some(gib / 10),
            "loop1" => Some(0),
            "nvme0n1" => Some(512 * gib),
            "sda" => Some(4000 * gib),
            _ => None,
        };
        let items = dev_items(&mut files, sizes);
        let kinds: Vec<(&str, String)> = items
            .iter()
            .map(|(kind, entry, _)| {
                let what = match kind {
                    FixtureKind::Pit => "pit".to_string(),
                    FixtureKind::Teletype => "teletype".to_string(),
                    FixtureKind::Disk { platters, .. } => format!("disk of {platters}"),
                    other => format!("{other:?}"),
                };
                (entry.as_ref().unwrap().name.as_str(), what)
            })
            .collect();
        assert_eq!(
            kinds,
            [
                ("null", "pit".to_string()),
                ("tty", "teletype".to_string()),
                ("tty0", "teletype".to_string()),
                ("nvme0n1", "disk of 3".to_string()),
                ("sda", "disk of 4".to_string()),
                ("loop0", "disk of 1".to_string()),
            ]
        );
        assert_eq!(items[3].2, "nvme0n1\n512.0 GiB");
        assert_eq!(names(&files), ["notes", "console", "loop1", "nvme0n1p1", "tty7", "zero"]);

        let mut many: Vec<FsEntry> = (0..MAX_DISKS + 3).map(|i| entry(&format!("loop{i:02}"), EntryKind::Other)).collect();
        assert_eq!(dev_items(&mut many, |_| Some(gib)).len(), MAX_DISKS);
        assert_eq!(names(&many), ["loop10", "loop11", "loop12"]);
    }

    /// The larger the disk, the more platters and the larger they are.
    #[test]
    fn disks_are_sized_by_what_they_hold() {
        let gib = 1u64 << 30;
        let platters: Vec<usize> = [0, gib, 9 * gib, 10 * gib, 512 * gib, 2000 * gib, 1 << 50].map(|b| disk_shape(b).0).into();
        assert_eq!(platters, [1, 1, 1, 2, 3, 4, 5]);
        assert!(disk_shape(2000 * gib).1 > disk_shape(gib).1);
    }

    /// Kernel images become engines, and the one named after the running
    /// kernel runs; links to them, and what else is in `/boot`, stay.
    #[test]
    fn kernels_become_engines() {
        let boot = || -> Vec<FsEntry> {
            let mut files: Vec<FsEntry> =
                ["config-6.1.0-9", "initrd.img-6.1.0-9", "vmlinuz-6.1.0-8", "vmlinuz-6.1.0-9"].map(|n| entry(n, EntryKind::File)).into();
            files.push(FsEntry { is_symlink: true, ..entry("vmlinuz", EntryKind::File) });
            files
        };
        let running = |items: &[Item]| -> Vec<bool> {
            items.iter().map(|(kind, ..)| matches!(kind, FixtureKind::Motor { running: true })).collect()
        };
        let mut files = boot();
        let items = boot_items(&mut files, Some("6.1.0-9"));
        assert_eq!(running(&items), [false, true]);
        assert_eq!(items[0].2, "6.1.0-8");
        assert_eq!(items[1].2, "6.1.0-9\nrunning");
        assert_eq!(names(&files), ["config-6.1.0-9", "initrd.img-6.1.0-9", "vmlinuz"]);
        // None is named after it: none can be said to run.
        assert_eq!(running(&boot_items(&mut boot(), Some("6.2.0"))), [false, false]);
        assert_eq!(running(&boot_items(&mut boot(), None)), [false, false]);
        // The only one there is, whatever it is called.
        let mut one = vec![entry("vmlinuz-linux", EntryKind::File), entry("kernel8.img", EntryKind::Dir)];
        assert_eq!(running(&boot_items(&mut one, Some("6.9.1-arch1-1"))), [true]);
        assert!(is_kernel("kernel8.img") && is_kernel("bzImage") && !is_kernel("kernel.txt") && !is_kernel("initrd.img"));
    }

    /// Batteries and fans come first, then a temperature from each chip in
    /// turn, and no more than there is room for.
    #[test]
    fn gauges_are_shared_out_among_the_chips() {
        let chips = vec![vec!["core 0", "core 1", "core 2", "core 3"], vec![], vec!["nvme", "nvme 2"], vec!["board"]];
        assert_eq!(
            choose(vec!["bat"], vec!["fan 1", "fan 2", "fan 3"], chips.clone(), 8),
            ["bat", "fan 1", "fan 2", "core 0", "nvme", "board", "core 1", "nvme 2"]
        );
        assert_eq!(choose(vec![], vec![], chips, 20).len(), 7);
        assert!(choose::<&str>(vec![], vec![], vec![], 8).is_empty());
    }

    #[test]
    fn readings_are_scaled_and_written() {
        assert_eq!(SensorKind::Temp.scale(54_500.0), 54.5);
        assert_eq!(SensorKind::Temp.write(54.4, None), "54 C");
        assert_eq!(SensorKind::Fan.write(2100.0, None), "2100 rpm");
        // A worn battery, charged as far as it will go.
        let worn = battery_percent(3_133_000.0, 3_620_000.0).unwrap();
        assert_eq!(SensorKind::Battery.write(worn, Some(battery_status("Full\n"))), "FULL 86.55%");
        assert_eq!(SensorKind::Battery.write(40.0, None), "UNK 40.00%");
        assert_eq!(["Charging", "Discharging", "Not charging", "?"].map(battery_status), ["CHR", "BAT", "IDLE", "UNK"]);
        assert_eq!(battery_percent(1.0, 0.0), None);
        assert_eq!(battery(Path::new("/sys/class/hwmon/hwmon0/temp1_input"), 1.0), None);
        assert_eq!(SensorKind::Temp.fraction(50.0), 0.5);
        assert_eq!(SensorKind::Fan.fraction(9000.0), 1.0);
        assert_eq!(SensorKind::Battery.fraction(-3.0), 0.0);
    }

    /// Fixtures stand clear of each other and of the middle aisle, in a
    /// room deep enough for them; the gauges of a board are all on it.
    #[test]
    fn fixtures_stand_clear_of_each_other() {
        let footprint = |f: &Fixture| f.place.aabb(-f.kind.half().with_y(0.0), f.kind.half());
        let clear = |fixtures: &[Fixture]| {
            for (i, a) in fixtures.iter().enumerate() {
                for b in &fixtures[i + 1..] {
                    let (a, b) = (footprint(a), footprint(b));
                    let apart = (0..3).any(|k| a.min[k] >= b.max[k] + 0.3 || b.min[k] >= a.max[k] + 0.3);
                    assert!(apart, "{a:?} and {b:?}");
                }
            }
        };
        let mut items: Vec<Item> = vec![(FixtureKind::Pit, None, String::new()), (FixtureKind::Teletype, None, String::new())];
        items.extend((1..=5).map(|platters| (FixtureKind::Disk { platters, radius: 0.22 + 0.06 * platters as f32 }, None, String::new())));
        items.extend([true, false].map(|running| (FixtureKind::Motor { running }, None, String::new())));
        let (fixtures, depth) = arrange(items);
        clear(&fixtures);
        for f in &fixtures {
            let b = footprint(f);
            assert!(b.min.x.abs().min(b.max.x.abs()) >= 0.9, "{b:?} in the aisle");
            assert!(b.max.z < -crate::layout::DOOR_W && b.min.z >= -depth + BEYOND - 1e-3, "{b:?} of {depth}");
        }

        let sensor = |i: usize| Sensor { kind: SensorKind::Temp, name: format!("t{i}"), entry: entry("temp", EntryKind::File) };
        for n in [1, 3, 4, 5, 8] {
            let (fixtures, _) = arrange(sys_items((0..n).map(sensor).collect()));
            clear(&fixtures);
            let board = fixtures[1].kind.half();
            for i in 0..n {
                let at = gauge_at(i, n);
                assert!(at.x.abs() + 0.2 <= board.x && at.y + 0.2 <= board.y && at.y - 0.2 >= GAUGE_BOARD_Y, "{n}: {at}");
                assert!((0..i).all(|j| (gauge_at(j, n) - at).length() >= 0.55), "{n}: {i}");
            }
        }
        assert!(arrange(sys_items(Vec::new())).0.len() == 1);
    }
}

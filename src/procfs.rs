//! Reads the processes out of `/proc` for the engine room (see
//! `world/engine.rs`): what each is called, what state it is in, how busy it
//! has been and how much memory it holds.
//!
//! All of that is in `/proc/<pid>/stat`, one small file per process, which a
//! thread of its own reads once every [`TICK`] for as long as somebody
//! [`want`]s it. Nothing is read otherwise. Only Linux has such a `/proc`:
//! elsewhere there is no engine room, and nothing here is ever asked for.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Once};
use std::time::{Duration, Instant};

/// How often the processes are read.
const TICK: Duration = Duration::from_secs(1);
/// How long after it was last wanted the reading goes on.
const WANTED_FOR: Duration = Duration::from_secs(3);

/// Whether `path` is the folder of the processes.
pub fn is_root(path: &Path) -> bool {
    cfg!(target_os = "linux") && path == Path::new("/proc")
}

/// The process a folder in `/proc` is named after, if it is one's.
pub fn pid_of(name: &str) -> Option<u32> {
    (!name.is_empty() && name.bytes().all(|b| b.is_ascii_digit())).then(|| name.parse().ok())?
}

/// The process whose folder `path` is, if it is one's.
pub fn pid_at(path: &Path) -> Option<u32> {
    (path.parent() == Some(Path::new("/proc"))).then(|| pid_of(path.file_name()?.to_str()?))?
}

/// What the process whose folder is `dir` is called, and whether it is a
/// thread of the kernel's own, if that can be told.
pub fn identity(dir: &Path) -> Option<(String, bool)> {
    let stat = parse_stat(&std::fs::read_to_string(dir.join("stat")).ok()?)?;
    Some((stat.name, stat.kernel))
}

/// The name processes share a rack of the engine room by: their own, so
/// only processes of one name stand together. The kernel's threads are
/// mostly numbered copies of each other, one for each processor or device
/// (`kworker/3:1H`, `ksoftirqd/0`, `irq/128-iwlwifi`): what comes before
/// the number is their name here.
pub fn rack_name(name: &str, kernel: bool) -> &str {
    if !kernel {
        return name;
    }
    let family = name.split(['/', ':']).next().unwrap_or(name);
    if family.is_empty() { name } else { family }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Proc {
    pub pid: u32,
    /// When it started, in the kernel's ticks since boot: with `pid`, what
    /// tells it from a later process that was given the same number.
    pub start: u64,
    /// The kernel's name for it (at most 15 bytes of the program's).
    pub name: String,
    /// The kernel's letter for its state (see [`state_name`]).
    pub state: char,
    /// A thread of the kernel's own rather than a program.
    pub kernel: bool,
    /// Processor time used over the last tick, in processors: 1 is one of
    /// them kept busy throughout.
    pub cpu: f32,
    /// Memory it holds in RAM, in bytes.
    pub rss: u64,
}

/// The processes at one moment, by number.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Goes up with every reading.
    pub seq: u64,
    pub procs: Vec<Proc>,
    /// All the RAM there is, in bytes.
    pub mem_total: u64,
}

/// What a state's letter stands for.
pub fn state_name(state: char) -> &'static str {
    match state {
        'R' => "running",
        'S' => "sleeping",
        'I' => "idle",
        'D' => "waiting for I/O",
        'T' => "stopped",
        't' => "stopped by a debugger",
        'Z' => "zombie",
        'X' | 'x' => "dead",
        _ => "unknown",
    }
}

static LATEST: LazyLock<Mutex<Arc<Snapshot>>> = LazyLock::new(Mutex::default);
static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);
/// When the processes were last wanted, in milliseconds since [`EPOCH`].
static WANTED_AT: AtomicU64 = AtomicU64::new(0);

/// Keeps the processes being read for the next few seconds, and starts the
/// reading if need be. To be called for as long as they are looked at.
pub fn want() {
    WANTED_AT.store(EPOCH.elapsed().as_millis() as u64 + 1, Ordering::Relaxed);
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        std::thread::spawn(poll);
    });
}

/// The last reading: empty (with a `seq` of 0) before the first.
pub fn latest() -> Arc<Snapshot> {
    LATEST.lock().unwrap().clone()
}

/// The process numbered `pid` as of the last reading, if it was there.
pub fn lookup(pid: u32) -> Option<Proc> {
    let snapshot = latest();
    let i = snapshot.procs.binary_search_by_key(&pid, |p| p.pid).ok()?;
    Some(snapshot.procs[i].clone())
}

/// The reading thread: a snapshot every tick while wanted, else nothing.
fn poll() {
    let (ticks_per_sec, page) = kernel_units();
    let mem_total = mem_total();
    // Processor time each process had used, in ticks, as of `then`.
    let mut used: HashMap<(u32, u64), u64> = HashMap::new();
    let mut then: Option<Instant> = None;
    let mut seq = 0;
    loop {
        let wanted_at = Duration::from_millis(WANTED_AT.load(Ordering::Relaxed));
        if EPOCH.elapsed().saturating_sub(wanted_at) > WANTED_FOR {
            // What was used while nobody looked says nothing about now.
            then = None;
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let now = Instant::now();
        let secs = then.map(|t| (now - t).as_secs_f32());
        let mut procs = Vec::new();
        let mut used_now = HashMap::new();
        for name in std::fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.file_name()) {
            let Some(pid) = name.to_str().and_then(pid_of) else {
                continue;
            };
            // Gone already, or not ours to read: not there, then.
            let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
                continue;
            };
            let Some(s) = parse_stat(&stat) else {
                continue;
            };
            let key = (pid, s.start);
            let cpu = match (secs, used.get(&key)) {
                (Some(secs), Some(before)) if secs > 0.0 => {
                    s.ticks.saturating_sub(*before) as f32 / ticks_per_sec / secs
                }
                _ => 0.0,
            };
            used_now.insert(key, s.ticks);
            procs.push(Proc {
                pid,
                start: s.start,
                name: s.name,
                state: s.state,
                kernel: s.kernel,
                cpu,
                rss: s.rss_pages * page,
            });
        }
        procs.sort_by_key(|p| p.pid);
        used = used_now;
        then = Some(now);
        seq += 1;
        *LATEST.lock().unwrap() = Arc::new(Snapshot { seq, procs, mem_total });
        std::thread::sleep(TICK.saturating_sub(now.elapsed()));
    }
}

/// The machine's RAM in bytes, as `/proc/meminfo` has it (in kB): 16 GiB if
/// that can't be read.
fn mem_total() -> u64 {
    let meminfo = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
    meminfo
        .lines()
        .find_map(|l| l.strip_prefix("MemTotal:")?.split_ascii_whitespace().next()?.parse::<u64>().ok())
        .map_or(16 << 30, |kb| kb * 1024)
}

/// What of a `stat` file is of use here.
#[derive(Debug, PartialEq)]
struct Stat {
    name: String,
    state: char,
    kernel: bool,
    /// Processor time used so far, in user and kernel mode together.
    ticks: u64,
    start: u64,
    rss_pages: u64,
}

/// Bit of a process's flags that marks a kernel thread (`PF_KTHREAD`).
const KERNEL_THREAD: u64 = 0x0020_0000;

/// Takes a `stat` file apart: the number, the name in brackets (which may
/// itself hold spaces and brackets, so it ends at the *last* closing one),
/// and then fields separated by spaces, counted from 3 in `proc(5)`.
fn parse_stat(stat: &str) -> Option<Stat> {
    let (open, close) = (stat.find('(')?, stat.rfind(')')?);
    let name = stat.get(open + 1..close)?.to_string();
    let fields: Vec<&str> = stat.get(close + 1..)?.split_ascii_whitespace().collect();
    let field = |n: usize| fields.get(n - 3)?.parse::<u64>().ok();
    Some(Stat {
        name,
        state: fields.first()?.chars().next()?,
        kernel: field(9)? & KERNEL_THREAD != 0,
        ticks: field(14)? + field(15)?,
        start: field(22)?,
        // Negative only in theory.
        rss_pages: field(24).unwrap_or(0),
    })
}

/// The kernel's clock ticks per second (in which it counts processor time)
/// and the size of a page of memory in bytes, as it tells every program in
/// its auxiliary vector: pairs of numbers, the first saying what the second
/// is. The usual values if that can't be read.
fn kernel_units() -> (f32, u64) {
    const AT_PAGESZ: u64 = 6;
    const AT_CLKTCK: u64 = 17;
    let (mut ticks, mut page) = (100, 4096);
    let auxv = std::fs::read("/proc/self/auxv").unwrap_or_default();
    let word = std::mem::size_of::<usize>();
    let number = |bytes: &[u8]| {
        let mut wide = [0u8; 8];
        wide[..word].copy_from_slice(bytes);
        u64::from_le_bytes(wide)
    };
    for pair in auxv.chunks_exact(2 * word).filter(|_| cfg!(target_endian = "little")) {
        match (number(&pair[..word]), number(&pair[word..])) {
            (AT_PAGESZ, v) if v > 0 => page = v,
            (AT_CLKTCK, v) if v > 0 => ticks = v,
            _ => {}
        }
    }
    (ticks as f32, page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat_with_awkward_name() {
        let line = "4242 (Web) Content (x)) S 1 4242 4242 0 -1 4194560 100 0 0 0 \
                    30 12 0 0 20 0 5 0 98765 1000000 2500 18446744073709551615 1 1 0 0 0 0 0 0 0 0 0 0 17 3 0 0 0 0 0";
        assert_eq!(
            parse_stat(line),
            Some(Stat {
                name: "Web) Content (x)".into(),
                state: 'S',
                kernel: false,
                ticks: 42,
                start: 98765,
                rss_pages: 2500,
            })
        );
    }

    #[test]
    fn kernel_thread_flag() {
        let line = "2 (kthreadd) S 0 0 0 0 -1 2129984 0 0 0 0 0 3 0 0 20 0 1 0 2 0 0 18446744073709551615 0 0 0 0 0 0 0";
        let stat = parse_stat(line).unwrap();
        assert!(stat.kernel);
        assert_eq!((stat.ticks, stat.start, stat.rss_pages), (3, 2, 0));
    }

    #[test]
    fn garbage_is_refused() {
        assert_eq!(parse_stat(""), None);
        assert_eq!(parse_stat("12 (x) S 1 2"), None);
    }

    #[test]
    fn rack_names() {
        assert_eq!(rack_name("kworker/3:1H-kblockd", true), "kworker");
        assert_eq!(rack_name("irq/128-iwlwifi", true), "irq");
        assert_eq!(rack_name("kthreadd", true), "kthreadd");
        assert_eq!(rack_name("a/b", false), "a/b");
        assert_eq!(rack_name("/odd", true), "/odd");
    }

    #[test]
    fn pids() {
        assert_eq!(pid_of("1234"), Some(1234));
        assert_eq!(pid_of("self"), None);
        assert_eq!(pid_of(""), None);
        assert_eq!(pid_at(Path::new("/proc/77")), Some(77));
        assert_eq!(pid_at(Path::new("/proc/77/task")), None);
        assert_eq!(pid_at(Path::new("/home/77")), None);
    }
}

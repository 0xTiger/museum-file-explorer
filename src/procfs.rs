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
    /// How many threads it has.
    pub threads: u64,
}

/// How the machine as a whole is doing: what `htop` has at its top.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct System {
    /// Each processor's time over the last tick.
    pub cpus: Vec<CpuLoad>,
    pub memory: Memory,
    pub swap: Swap,
    /// Load averages over 1, 5 and 15 minutes.
    pub load: [f32; 3],
    /// Seconds since boot.
    pub uptime: u64,
}

/// How a processor spent a stretch of time, as shares of it (0 to 1): on
/// programs made less urgent ("nice"), on other programs, in the kernel
/// (interrupts too), and taken by other machines sharing it. The rest it
/// was idle.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuLoad {
    pub nice: f32,
    pub user: f32,
    pub kernel: f32,
    pub stolen: f32,
}

impl CpuLoad {
    pub fn busy(&self) -> f32 {
        self.nice + self.user + self.kernel + self.stolen
    }
}

/// The RAM, in bytes, as `htop` divides it: what programs use, the
/// kernel's buffers, what is shared, and the cache of files.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub buffers: u64,
    pub shared: u64,
    pub cache: u64,
}

/// The swap space, in bytes: what is used, and what of it is also still
/// in RAM.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Swap {
    pub total: u64,
    pub used: u64,
    pub cache: u64,
}

/// The processes at one moment, by number.
#[derive(Debug, Default)]
pub struct Snapshot {
    /// Goes up with every reading.
    pub seq: u64,
    pub procs: Vec<Proc>,
    /// All the RAM there is, in bytes.
    pub mem_total: u64,
    pub system: System,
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
    // The same for each processor, by what it was spent on.
    let mut cpu_times: Vec<CpuTimes> = Vec::new();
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
                threads: s.threads,
            });
        }
        procs.sort_by_key(|p| p.pid);
        used = used_now;
        let read = |file: &str| std::fs::read_to_string(file).unwrap_or_default();
        let cpu_times_now = parse_cpu_times(&read("/proc/stat"));
        let (memory, swap) = parse_meminfo(&read("/proc/meminfo"));
        let numbers = |text: String| -> Vec<f32> {
            text.split_ascii_whitespace().map_while(|n| n.parse().ok()).collect()
        };
        let load = numbers(read("/proc/loadavg"));
        let system = System {
            // Nothing to compare with the first time, or if processors
            // have come or gone.
            cpus: if then.is_some() && cpu_times.len() == cpu_times_now.len() {
                cpu_times.iter().zip(&cpu_times_now).map(|(before, now)| cpu_load(before, now)).collect()
            } else {
                vec![CpuLoad::default(); cpu_times_now.len()]
            },
            memory,
            swap,
            load: std::array::from_fn(|i| load.get(i).copied().unwrap_or(0.0)),
            uptime: numbers(read("/proc/uptime")).first().map_or(0, |secs| *secs as u64),
        };
        cpu_times = cpu_times_now;
        then = Some(now);
        seq += 1;
        *LATEST.lock().unwrap() = Arc::new(Snapshot { seq, procs, mem_total, system });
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

/// A processor's time so far, in ticks, as `/proc/stat` lists it: user,
/// nice, system, idle, waiting for I/O, interrupts, soft interrupts and
/// stolen.
type CpuTimes = [u64; 8];

/// The lines of `/proc/stat` for the processors one by one (`cpu0 ...`,
/// not the `cpu` line for all of them together), in order.
fn parse_cpu_times(stat: &str) -> Vec<CpuTimes> {
    stat.lines()
        .filter_map(|line| {
            let mut fields = line.split_ascii_whitespace();
            let name = fields.next()?.strip_prefix("cpu")?;
            if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let mut times = [0; 8];
            for (time, field) in times.iter_mut().zip(fields) {
                *time = field.parse().ok()?;
            }
            Some(times)
        })
        .collect()
}

/// How a processor spent the time between two readings of its times.
fn cpu_load(before: &CpuTimes, now: &CpuTimes) -> CpuLoad {
    let spent: [u64; 8] = std::array::from_fn(|i| now[i].saturating_sub(before[i]));
    let all = spent.iter().sum::<u64>().max(1) as f32;
    let share = |ticks: u64| ticks as f32 / all;
    CpuLoad {
        user: share(spent[0]),
        nice: share(spent[1]),
        kernel: share(spent[2] + spent[5] + spent[6]),
        stolen: share(spent[7]),
    }
}

/// The RAM and the swap space as `/proc/meminfo` has them (in kB), divided
/// up the way `htop` does.
fn parse_meminfo(meminfo: &str) -> (Memory, Swap) {
    let bytes = |name: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.split_ascii_whitespace().next()?.parse::<u64>().ok())
            .map_or(0, |kb| kb * 1024)
    };
    let (total, free, buffers, shared) = (bytes("MemTotal"), bytes("MemFree"), bytes("Buffers"), bytes("Shmem"));
    // What can be given back at once, which is where what is shared is
    // counted as well.
    let cached = bytes("Cached") + bytes("SReclaimable");
    let (swap_total, swap_cache) = (bytes("SwapTotal"), bytes("SwapCached"));
    (
        Memory {
            total,
            used: total.saturating_sub(free + buffers + cached),
            buffers,
            shared,
            cache: cached.saturating_sub(shared),
        },
        Swap {
            total: swap_total,
            used: swap_total.saturating_sub(bytes("SwapFree") + swap_cache),
            cache: swap_cache,
        },
    )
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
    threads: u64,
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
        threads: field(20).unwrap_or(1),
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
                threads: 5,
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
    fn processors_one_by_one() {
        let stat = "cpu  100 0 50 800 10 5 5 0 0 0\n\
                    cpu0 60 0 20 400 5 5 0 0 0 0\n\
                    cpu1 40 0 30 400 5 0 5 0 0 0\n\
                    intr 12345 0 0\n";
        let before = parse_cpu_times(stat);
        assert_eq!(before, vec![[60, 0, 20, 400, 5, 5, 0, 0], [40, 0, 30, 400, 5, 0, 5, 0]]);
        // A hundred ticks later: 10 on programs, 5 nice, 5 in the kernel.
        let now = [70, 5, 23, 480, 5, 6, 1, 0];
        let load = cpu_load(&before[0], &now);
        assert_eq!(load, CpuLoad { nice: 0.05, user: 0.1, kernel: 0.05, stolen: 0.0 });
        assert!((load.busy() - 0.2).abs() < 1e-6);
        // No time at all between the readings is not a division by zero.
        assert_eq!(cpu_load(&now, &now).busy(), 0.0);
    }

    #[test]
    fn memory_as_htop_has_it() {
        let meminfo = "MemTotal:       16000 kB\nMemFree:         4000 kB\nMemAvailable:   9000 kB\n\
                       Buffers:          500 kB\nCached:          6000 kB\nSwapCached:       100 kB\n\
                       SwapTotal:       8000 kB\nSwapFree:        5000 kB\nShmem:           1000 kB\n\
                       SReclaimable:     500 kB\n";
        let (memory, swap) = parse_meminfo(meminfo);
        let kb = 1024;
        assert_eq!(
            memory,
            Memory { total: 16000 * kb, used: 5000 * kb, buffers: 500 * kb, shared: 1000 * kb, cache: 5500 * kb }
        );
        assert_eq!(swap, Swap { total: 8000 * kb, used: 2900 * kb, cache: 100 * kb });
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

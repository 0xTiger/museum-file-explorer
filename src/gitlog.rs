//! A git repository's history as rooms: what `git log --oneline --graph
//! --all` prints, laid out on the floor of a hall off the repository's
//! root. The branch paths run along the floor, newest commit nearest the
//! entrance; each commit is a mark on its path that can be read like a book
//! (a square, or a star where branches or tags point at it), and a
//! milestone stands wherever the month changes.
//!
//! The hall is a chain of galleries of [`GALLERY`] commits each, every one
//! starting where the one before ends. Being rooms like any other, they
//! are laid out, built, drawn and dropped again by the same means as
//! folders (see `world.rs`), however long the history is. But they are
//! joined openly, with no wall, doorway or corridor between them (see
//! `Door::open`), and share one grid for the graph and one row of lamps,
//! so the hall looks like a single room. Each gallery is as wide as the
//! branch paths in it need: the milestones' side wall runs straight, the
//! other steps in and out.
//!
//! None of them is a folder: the first gallery's path is the repository's
//! root joined with [`ROOM_NAME`], each further one's is the previous one's
//! joined with the number of commits before it, and a commit's is its
//! gallery's joined with its short hash.
//!
//! Git is run as a program (`git log`, `git rev-list`, `git show`), which
//! only reads the repository. Where it is missing there is no hall. The
//! history is listed in the background, a batch at a time as galleries are
//! asked for; a gallery is laid out once its batch has arrived.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

use bevy::prelude::*;

use crate::fsread::{EntryKind, FsEntry};
use crate::layout::{Caption, Door, GLINT_ALPHA, LabelStyle, LampRow, MIN_ROOM_W, Mark, Place, Prism, RoomLayout, Wall};

/// Name of the hall, as the last part of its path. A repository with a
/// real entry of that name in its root gets no hall (see [`door`]).
pub const ROOM_NAME: &str = "commits";

/// Commits in one gallery.
const GALLERY: usize = 50;
/// Commits asked of git at a time.
const BATCH: usize = 200;

/// Floor between one commit and the next.
const ROW: f32 = 1.0;
/// Floor between the entrance and the first commit, and commits in the
/// first gallery, which that floor makes as long as the others.
const LEAD: f32 = 5.0;
const FIRST: usize = GALLERY - 5;
/// Floor between the last commit and the far wall.
const END: f32 = 5.0;
/// Spacing of the hall's ceiling lamps; every gallery but the last is a
/// whole number of them long, so they stay evenly spaced from one gallery
/// to the next.
const LAMP_STEP: f32 = 10.0;
/// The lamps' distance from the milestones' side wall.
const LAMP_X: f32 = 4.0;
/// Lamps of a neighbouring gallery near enough to light this one.
const LAMPS_BEYOND: usize = 2;
/// From the milestones' side wall to the first branch path.
const GRAPH_X: f32 = 1.5;
/// Spacing and width of the branch paths, and size of a commit on them.
const LANE: f32 = 0.7;
const LINE_W: f32 = 0.12;
const NODE: f32 = 0.34;
/// Free floor beyond the last branch path.
const SIDE: f32 = 1.6;
/// How far along a row a path that changes column runs at a slant.
const BEND: f32 = 0.6;
/// Height of the label over a commit that branches or tags point at.
const REF_H: f32 = 0.4;
/// Half the floor (x, z) around a commit that counts as looking at it, and
/// how high above the floor that reaches.
const NODE_REACH: f32 = 0.3;
const NODE_REACH_H: f32 = 0.1;

/// Colours of the branch paths, as a terminal would have them.
const LANE_COLORS: [Color; 8] = [
    Color::srgb(0.94, 0.33, 0.31),
    Color::srgb(0.40, 0.80, 0.42),
    Color::srgb(0.98, 0.80, 0.25),
    Color::srgb(0.35, 0.60, 0.98),
    Color::srgb(0.80, 0.45, 0.90),
    Color::srgb(0.30, 0.82, 0.85),
    Color::srgb(0.98, 0.55, 0.22),
    Color::srgb(0.70, 0.75, 0.80),
];

struct Commit {
    hash: String,
    parents: Vec<String>,
    short: String,
    author: String,
    /// Committer date, ISO 8601-like: `2026-12-24 10:15:00 +0000`.
    date: String,
    /// Branches and tags pointing here, as `git log` decorates them.
    refs: String,
    subject: String,
}

/// A branch path between two rows of the graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bend {
    Straight,
    /// Leaves its column at a slant, then runs straight: out of a commit.
    Start,
    /// Runs straight, then slants into its new column: into a commit.
    End,
}

#[derive(Debug)]
struct Seg {
    /// From this row to the next.
    row: usize,
    from: usize,
    to: usize,
    color: usize,
    bend: Bend,
}

/// A path on its way down to the commit it leads to.
struct Lane {
    expect: String,
    color: usize,
    /// Column the path is in at the row above the one being laid out: its
    /// own, or that of the commit it has just left.
    from: usize,
    /// Columns of other commits in that row that lead here too.
    extra: Vec<usize>,
}

/// The graph of the commits listed so far, which grows a commit at a time.
#[derive(Default)]
struct Graph {
    /// Column and colour of each commit.
    nodes: Vec<(usize, usize)>,
    /// In order of their rows.
    segs: Vec<Seg>,
    lanes: Vec<Option<Lane>>,
    colors: usize,
}

impl Graph {
    fn free_lane(&mut self) -> usize {
        self.lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            self.lanes.push(None);
            self.lanes.len() - 1
        })
    }

    fn new_color(&mut self) -> usize {
        self.colors += 1;
        self.colors - 1
    }

    /// Adds the next commit (children come before parents): it takes over
    /// the leftmost path leading to it, or starts one in the first free
    /// column; its first parent carries the path on, further parents get
    /// paths of their own.
    fn push(&mut self, c: &Commit) {
        let row = self.nodes.len();
        let leads_here = |l: &Option<Lane>| l.as_ref().is_some_and(|l| l.expect == c.hash);
        let (col, color) = match self.lanes.iter().position(leads_here) {
            Some(k) => (k, self.lanes[k].as_ref().map_or(0, |l| l.color)),
            None => (self.free_lane(), self.new_color()),
        };
        // Every path comes down a row, those leading here into this column.
        for (k, lane) in self.lanes.iter_mut().enumerate() {
            let Some(lane) = lane else { continue };
            let to = if lane.expect == c.hash { col } else { k };
            let bend = match (lane.from == k, to == k) {
                (true, true) => Bend::Straight,
                (true, false) => Bend::End,
                (false, _) => Bend::Start,
            };
            self.segs.push(Seg { row: row - 1, from: lane.from, to, color: lane.color, bend });
            for from in lane.extra.drain(..) {
                self.segs.push(Seg { row: row - 1, from, to, color: lane.color, bend: Bend::Start });
            }
            lane.from = k;
        }
        for lane in self.lanes.iter_mut().filter(|l| leads_here(l)) {
            *lane = None;
        }
        self.nodes.push((col, color));
        for (i, parent) in c.parents.iter().enumerate() {
            if let Some(lane) = self.lanes.iter_mut().flatten().find(|l| l.expect == *parent) {
                lane.extra.push(col);
                continue;
            }
            let (k, color) = if i == 0 { (col, color) } else { (self.free_lane(), self.new_color()) };
            self.lanes[k] = Some(Lane { expect: parent.clone(), color, from: col, extra: Vec::new() });
        }
    }

    /// Paths that run on below the last row, to commits not listed (yet):
    /// (column in the last row, column below it, colour).
    fn tails(&self) -> Vec<(usize, usize, usize)> {
        let mut out = Vec::new();
        for (k, lane) in self.lanes.iter().enumerate() {
            if let Some(lane) = lane {
                let from = std::iter::once(lane.from).chain(lane.extra.iter().copied());
                out.extend(from.map(|f| (f, k, lane.color)));
            }
        }
        out
    }
}

/// What is known of a repository's history: its newest commits, as far as
/// galleries have been asked for.
struct History {
    /// Tells this listing from a later one of the same repository.
    id: u64,
    /// Newest first, parents after their children.
    commits: Vec<Commit>,
    graph: Graph,
    /// Whether `commits` is the whole history (or all git would give).
    complete: bool,
    /// Whether git is running to list more.
    fetching: bool,
}

/// Histories by repository root, kept until [`forget`].
static HISTORIES: LazyLock<Mutex<HashMap<PathBuf, History>>> = LazyLock::new(Mutex::default);
static NEXT_ID: AtomicU64 = AtomicU64::new(0);

/// Commits in repositories by root, once git has counted them, each with
/// what tells its counting from a later one. Kept until [`forget`].
static COUNTS: LazyLock<Mutex<HashMap<PathBuf, (u64, Option<usize>)>>> = LazyLock::new(Mutex::default);

/// How many commits `repo` has, once git has counted them: the first call
/// sets it counting in the background. Stays `None` if git fails.
pub fn count(repo: &Path) -> Option<usize> {
    let mut counts = COUNTS.lock().unwrap();
    if let Some((_, count)) = counts.get(repo) {
        return *count;
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    counts.insert(repo.to_path_buf(), (id, None));
    let repo = repo.to_path_buf();
    std::thread::spawn(move || {
        let count = git(&repo, &["rev-list", "--all", "--count"]).and_then(|n| n.trim().parse().ok());
        // Forgotten in the meantime: nobody is waiting for this.
        if let Some(slot) = COUNTS.lock().unwrap().get_mut(&repo).filter(|c| c.0 == id) {
            slot.1 = count;
        }
    });
    None
}

/// Most commits read for the pile in a repository's room and to count each
/// author's: the newest ones. Each of them gets a cube.
pub const PILE_MAX: usize = 200_000;

/// How large a repository is, by its number of commits, which decides what
/// its room is like (see `layout::compute`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RepoSize {
    Small,
    Medium,
    Large,
    Massive,
}

impl RepoSize {
    pub fn of(commits: usize) -> RepoSize {
        match commits {
            0..50 => RepoSize::Small,
            50..200 => RepoSize::Medium,
            200..1000 => RepoSize::Large,
            _ => RepoSize::Massive,
        }
    }
}

/// A commit as the pile in its repository's room shows it.
pub struct PileCommit {
    pub short: String,
    pub author: String,
    date: String,
    pub refs: String,
    pub subject: String,
}

/// One of a repository's authors.
pub struct Author {
    pub name: String,
    /// How many commits they made.
    pub commits: usize,
    /// Whether they are a program rather than a person (see [`is_bot`]).
    pub bot: bool,
}

/// Names (in lower case) that programs commit under which nothing else
/// about them gives away: coding agents, CI and hosting services. GitHub's
/// apps are here too, as they are named where their `[bot]` is left off.
const KNOWN_BOTS: [&str; 10] = [
    "blacksmith-sh",
    "claude",
    "copilot-swe-agent",
    "cubic-dev-ai",
    "cursor",
    "cursor agent",
    "dependabot",
    "fly.io",
    "github-actions",
    "onlook",
];

/// Whether an author's name or e-mail address is a bot's: one of
/// [`KNOWN_BOTS`], marked `[bot]` as GitHub's apps are (`dependabot[bot]`),
/// with "bot" as a word of its own (`renovate-bot`, `Release Bot`), or a
/// single word ending in it (`mergifybot`). A surname like Talbot, after a
/// first name, is not.
pub fn is_bot(name: &str, email: &str) -> bool {
    let name = name.trim().to_lowercase();
    let mut words = name.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty());
    KNOWN_BOTS.contains(&name.as_str())
        || name.contains("[bot]")
        || email.to_lowercase().contains("[bot]")
        || words.clone().any(|w| w == "bot")
        || (words.clone().count() == 1 && words.next().is_some_and(|w| w.len() > 3 && w.ends_with("bot")))
}

impl PileCommit {
    /// What the HUD says of it.
    pub fn info(&self) -> String {
        let mut info = format!("{} {}\n{}  {}", self.short, self.subject, self.author, self.date);
        if !self.refs.is_empty() {
            info += &format!("\n({})", self.refs);
        }
        info
    }
}

/// What a repository's room is made from: its commits, which are those on
/// its main branch if it has one (see [`read_stats`]).
pub struct Stats {
    /// How many commits there are.
    pub count: usize,
    /// Them, newest first, up to [`PILE_MAX`].
    pub commits: Vec<PileCommit>,
    /// The authors, those of most commits first.
    pub authors: Vec<Author>,
}

/// Something git is asked for in the background.
pub enum Known<T> {
    Pending,
    /// Git failed.
    Failed,
    Ready(T),
}

/// Repositories' [`Stats`] by root, once git has read them (`Some(None)`
/// if it failed), each with what tells its reading from a later one. Kept
/// until [`forget`].
type StatsSlot = (u64, Option<Option<Arc<Stats>>>);
static STATS: LazyLock<Mutex<HashMap<PathBuf, StatsSlot>>> = LazyLock::new(Mutex::default);

/// The [`Stats`] of `repo`: the first call sets git reading them in the
/// background.
pub fn stats(repo: &Path) -> Known<Arc<Stats>> {
    let mut all = STATS.lock().unwrap();
    if let Some((_, stats)) = all.get(repo) {
        return match stats {
            None => Known::Pending,
            Some(None) => Known::Failed,
            Some(Some(stats)) => Known::Ready(stats.clone()),
        };
    }
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    all.insert(repo.to_path_buf(), (id, None));
    let repo = repo.to_path_buf();
    std::thread::spawn(move || {
        let stats = read_stats(&repo).map(Arc::new);
        // Forgotten in the meantime: nobody is waiting for this.
        if let Some(slot) = STATS.lock().unwrap().get_mut(&repo).filter(|s| s.0 == id) {
            slot.1 = Some(stats);
        }
    });
    Known::Pending
}

/// The branches that count as a repository's main one, the likeliest
/// first: `main` or `master`, here or as `origin` has it.
const MAIN_REFS: [&str; 4] =
    ["refs/heads/main", "refs/heads/master", "refs/remotes/origin/main", "refs/remotes/origin/master"];

/// Which of `refs` (those of [`MAIN_REFS`] that the repository has) is its
/// main branch: the one checked out (`head`) if it is among them, else the
/// likeliest. `None` if it has none of them.
fn main_ref<'a>(refs: &[&'a str], head: Option<&str>) -> Option<&'a str> {
    let checked_out = refs.iter().find(|r| Some(**r) == head);
    let likeliest = MAIN_REFS.iter().find_map(|m| refs.iter().find(|r| *r == m));
    checked_out.or(likeliest).copied()
}

/// Reads a repository's [`Stats`]: of the commits on its main branch, as
/// the count of commits and the contributors of a repository are usually
/// given, or of all its commits if it has no branch of that name. (The
/// history hall shows all commits either way.)
fn read_stats(repo: &Path) -> Option<Stats> {
    let mut list = vec!["for-each-ref", "--format=%(refname)"];
    list.extend(MAIN_REFS);
    let refs = git(repo, &list).unwrap_or_default();
    let refs: Vec<&str> = refs.lines().map(str::trim).collect();
    let head = git(repo, &["symbolic-ref", "--quiet", "HEAD"]);
    let which = main_ref(&refs, head.as_deref().map(str::trim)).unwrap_or("--all");
    let count = git(repo, &["rev-list", "--count", which])?.trim().parse().ok()?;
    let out = git(
        repo,
        &[
            "log",
            which,
            &format!("--max-count={PILE_MAX}"),
            "--no-show-signature",
            "--no-color",
            "--format=%h%x1f%aN%x1f%aE%x1f%ci%x1f%D%x1f%s",
        ],
    )?;
    let mut commits = Vec::new();
    // Commits of each author, and whether any of them is a bot's.
    let mut by_author: HashMap<&str, (usize, bool)> = HashMap::new();
    for line in out.lines() {
        let mut f = line.splitn(6, '\x1f');
        let (Some(short), Some(author), Some(email)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let known = by_author.entry(author).or_insert_with(|| (0, is_bot(author, "")));
        known.0 += 1;
        known.1 |= email.contains("[bot]");
        let mut next = || f.next().unwrap_or_default().to_owned();
        commits.push(PileCommit {
            short: short.to_owned(),
            author: author.to_owned(),
            date: next(),
            refs: next(),
            subject: next(),
        });
    }
    let authors = by_author.into_iter().map(|(name, (commits, bot))| Author { name: name.to_owned(), commits, bot });
    Some(Stats { count, commits, authors: by_commits(authors.collect()) })
}

/// Authors in the order they are shown in: those of most commits first.
fn by_commits(mut authors: Vec<Author>) -> Vec<Author> {
    authors.sort_by(|a, b| b.commits.cmp(&a.commits).then_with(|| a.name.cmp(&b.name)));
    authors
}

/// Makes `stats` those of `repo` without asking git.
#[cfg(test)]
pub fn set_stats(repo: &Path, stats: Stats) {
    let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    STATS.lock().unwrap().insert(repo.to_path_buf(), (id, Some(Some(Arc::new(stats)))));
}

/// `count` commits by `authors` authors, for tests: the first author made
/// most of them.
#[cfg(test)]
pub fn fake_stats(count: usize, authors: usize) -> Stats {
    let name = |i: usize| format!("author {}", if i % 3 == 0 { i / 3 % authors.max(1) } else { 0 });
    let commits: Vec<PileCommit> = (0..count.min(PILE_MAX))
        .map(|i| PileCommit {
            short: format!("{i:07x}"),
            author: name(i),
            date: "2026-12-24 10:00:00 +0000".into(),
            refs: if i == 0 { "HEAD -> main".into() } else { String::new() },
            subject: ["feat: a change", "fix(ui)!: a change", "a change"][i % 3].into(),
        })
        .collect();
    let mut by_author: HashMap<String, usize> = HashMap::new();
    for c in &commits {
        *by_author.entry(c.author.clone()).or_default() += 1;
    }
    let authors = by_author.into_iter().map(|(name, commits)| Author { bot: is_bot(&name, ""), name, commits });
    Stats { count, commits, authors: by_commits(authors.collect()) }
}

/// What the doorway to a history hall says, given its repository's
/// [`count`].
pub fn door_label(count: Option<usize>) -> String {
    match count {
        None => "commits".into(),
        Some(1) => "1 commit".into(),
        Some(n) => format!("{n} commits"),
    }
}

/// Runs git in `repo` and returns what it printed, if it succeeded.
fn git(repo: &Path, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(repo)
        .args(args)
        // Reading only: no refreshing of the index on the side, no prompts.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        // No console window flashing up beside the game's.
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let started = std::time::Instant::now();
    let out = cmd.output();
    crate::perf::log(|| {
        format!(
            "git {} in {} took {:.1} ms{}",
            args.iter().take(2).copied().collect::<Vec<_>>().join(" "),
            repo.display(),
            started.elapsed().as_secs_f64() * 1000.0,
            // Threads started for git have no name; those of systems do.
            match std::thread::current().name() {
                None => " (in the background)".to_string(),
                Some(name) => format!(" ON THREAD '{name}': may be holding a frame up"),
            },
        )
    });
    let out = out.ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Whether there is a git to run. Asked once.
fn git_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| git(Path::new("."), &["--version"]).is_some())
}

/// Up to `count` commits after the newest `skip`, or `None` if git fails.
fn fetch(repo: &Path, skip: usize, count: usize) -> Option<Vec<Commit>> {
    // `--graph` lists in topological order; so does this.
    let out = git(
        repo,
        &[
            "log",
            "--all",
            "--topo-order",
            &format!("--skip={skip}"),
            &format!("--max-count={count}"),
            "--no-show-signature",
            "--no-color",
            "--format=%H%x1f%P%x1f%h%x1f%an%x1f%ci%x1f%D%x1f%s",
        ],
    )?;
    let commits = out
        .lines()
        .filter_map(|line| {
            let mut f = line.splitn(7, '\x1f');
            let mut next = || f.next().map(str::to_owned);
            Some(Commit {
                hash: next()?,
                parents: next()?.split_whitespace().map(str::to_owned).collect(),
                short: next()?,
                author: next()?,
                date: next()?,
                refs: next()?,
                subject: next()?,
            })
        })
        .collect();
    Some(commits)
}

/// Makes sure the newest `need` commits of `history` get listed: if they
/// aren't and git isn't already at it, runs git in the background for the
/// next batch.
fn request(repo: &Path, history: &mut History, need: usize) {
    if history.complete || history.fetching || history.commits.len() >= need {
        return;
    }
    history.fetching = true;
    let (repo, id, skip) = (repo.to_path_buf(), history.id, history.commits.len());
    std::thread::spawn(move || {
        let batch = fetch(&repo, skip, BATCH);
        let more = batch.as_ref().is_some_and(|b| b.len() == BATCH);
        let mut histories = HISTORIES.lock().unwrap();
        // Forgotten in the meantime: nobody is waiting for this.
        let Some(history) = histories.get_mut(&repo).filter(|h| h.id == id) else {
            return;
        };
        history.fetching = false;
        history.complete = !more;
        for c in batch.unwrap_or_default() {
            history.graph.push(&c);
            history.commits.push(c);
        }
    });
}

/// Forgets the histories listed so far, so they are read again.
pub fn forget() {
    HISTORIES.lock().unwrap().clear();
    COUNTS.lock().unwrap().clear();
    STATS.lock().unwrap().clear();
}

pub fn entry(name: String, path: PathBuf, kind: EntryKind) -> FsEntry {
    FsEntry {
        name,
        path,
        kind,
        is_symlink: false,
        broken_link: false,
        size: 0,
        child_count: None,
        modified: None,
        readonly: true,
        executable: false,
    }
}

/// If `path` is in a repository's history hall (a gallery, or a commit in
/// one) rather than on disk: the repository's root, the hall's path, and
/// how many levels below the hall `path` is (0 for the first gallery).
fn locate(path: &Path) -> Option<(&Path, &Path, usize)> {
    let (below, hall) = path
        .ancestors()
        .enumerate()
        .find(|(_, a)| a.file_name().is_some_and(|n| n == ROOM_NAME))?;
    // A real folder of that name is just a folder.
    if hall.symlink_metadata().is_ok() {
        return None;
    }
    Some((hall.parent()?, hall, below))
}

/// Whether `path` is a gallery of a repository's history hall rather than
/// a folder.
pub fn is_log_room(path: &Path) -> bool {
    locate(path).is_some()
}

/// The doorway to the history hall of `dir`, if `dir` is the root of a git
/// repository and there is a git to list its history with.
pub fn door(dir: &Path) -> Option<FsEntry> {
    // A worktree's or submodule's `.git` is a file.
    if !dir.join(".git").exists() {
        return None;
    }
    let path = dir.join(ROOM_NAME);
    // In the unlikely case of a real entry of that name, it keeps the name.
    if path.symlink_metadata().is_ok() || !git_available() {
        return None;
    }
    Some(entry(ROOM_NAME.into(), path, EntryKind::Dir))
}

/// Whether a branch named `master` or `main`, here or on a remote, is among
/// `refs`: a commit's decorations as `git log`'s `%D` lists them
/// (`HEAD -> main, origin/main, tag: v1`).
fn is_main(refs: &str) -> bool {
    refs.split(", ").any(|r| {
        let r = r.strip_prefix("HEAD -> ").unwrap_or(r);
        !r.starts_with("tag: ") && matches!(r.rsplit('/').next(), Some("master" | "main"))
    })
}

/// The pieces of a path [`LINE_W`] wide through `points` (x, z; each further
/// from the entrance, at a lower z, than the one before), each as its four
/// corners: those at its first point, then those at its second. Where two
/// pieces meet at a bend both are cut along the line that halves the angle
/// (a mitre), so they share those corners and neither sticks out past the
/// other; the path's own ends are square, half its width beyond the point.
/// Only what lies between z = `near` and z = `far` is kept: where a
/// neighbouring gallery begins, which draws the rest.
fn strip(points: &[Vec2], near: f32, far: f32) -> Vec<[Vec2; 4]> {
    let half = LINE_W / 2.0;
    let dirs: Vec<Vec2> = points.windows(2).map(|w| (w[1] - w[0]).normalize_or_zero()).collect();
    let left = |d: Vec2| Vec2::new(-d.y, d.x);
    // From point `i` to the path's left edge there, and how far the path
    // runs on beyond the point (at its ends).
    let edge = |i: usize| -> (Vec2, Vec2) {
        let before = i.checked_sub(1).map(|j| dirs[j]);
        let after = dirs.get(i).copied();
        match (before, after) {
            (Some(d0), Some(d1)) => {
                let (n0, n1) = (left(d0), left(d1));
                ((n0 + n1) * half / (1.0 + n0.dot(n1)).max(0.1), Vec2::ZERO)
            }
            (None, Some(d)) => (left(d) * half, -d * half),
            (Some(d), None) => (left(d) * half, d * half),
            (None, None) => (Vec2::ZERO, Vec2::ZERO),
        }
    };
    // The point of the edge from `p` to `q` at z, or the nearest it has.
    let cut = |p: Vec2, q: Vec2, z: f32| {
        let dz = q.y - p.y;
        if dz.abs() < 1e-6 { p } else { p + (q - p) * ((z - p.y) / dz).clamp(0.0, 1.0) }
    };
    let mut pieces = Vec::new();
    for i in 0..dirs.len() {
        let (a, b) = (points[i], points[i + 1]);
        if dirs[i] == Vec2::ZERO || a.y <= far || b.y >= near {
            continue;
        }
        let ((ea, ca), (eb, cb)) = (edge(i), edge(i + 1));
        let (a, b) = (a + ca, b + cb);
        // Its left edge runs from the first of these to the last, its
        // right edge from the second to the third.
        let c = [a + ea, a - ea, b - eb, b + eb];
        let clip = |p: Vec2, q: Vec2| {
            if p.y > near {
                cut(p, q, near)
            } else if p.y < far {
                cut(p, q, far)
            } else {
                p
            }
        };
        pieces.push([clip(c[0], c[3]), clip(c[1], c[2]), clip(c[2], c[1]), clip(c[3], c[0])]);
    }
    pieces
}

/// The commits of gallery `gallery` of a hall: from the first of these
/// indices up to (not including) the second, as far as there are any.
fn span(gallery: usize) -> (usize, usize) {
    let start = if gallery == 0 { 0 } else { FIRST + (gallery - 1) * GALLERY };
    (start, FIRST + gallery * GALLERY)
}

/// The part of a history that one gallery shows.
struct Part<'a> {
    /// Index of its first commit, and one past its last.
    start: usize,
    end: usize,
    /// Whether another gallery follows.
    has_next: bool,
    /// Paths between its rows and across its ends.
    segs: &'a [Seg],
    /// In the last gallery, paths that run on to commits git didn't list.
    tails: Vec<(usize, usize, usize)>,
    /// Columns of the graph in use here.
    tracks: usize,
}

impl Part<'_> {
    /// Width of the gallery: room for its columns, at their fixed spacing.
    fn width(&self) -> f32 {
        (GRAPH_X + LANE * (self.tracks - 1) as f32 + SIDE).max(MIN_ROOM_W)
    }

    /// Length of the gallery.
    fn depth(&self) -> f32 {
        let lead = if self.start == 0 { LEAD } else { 0.0 };
        lead + (self.end - self.start) as f32 * ROW + if self.has_next { 0.0 } else { END }
    }
}

/// Gallery `gallery` of `history`, once git has listed enough to know all
/// of it: its commits, and one more or the end of the history.
fn part(history: &History, gallery: usize) -> Option<Part<'_>> {
    let (start, cap) = span(gallery);
    let len = history.commits.len();
    let end = cap.min(len);
    let has_next = len > end;
    if end <= start || !(has_next || history.complete) {
        return None;
    }
    let all = &history.graph.segs;
    let first = all.partition_point(|s| s.row + 1 < start);
    let last = all.partition_point(|s| s.row < end);
    let segs = &all[first..last];
    let tails = if has_next { Vec::new() } else { history.graph.tails() };
    let cols = history.graph.nodes[start..end]
        .iter()
        .map(|n| n.0)
        .chain(segs.iter().flat_map(|s| [s.from, s.to]))
        .chain(tails.iter().flat_map(|t| [t.0, t.1]));
    let tracks = cols.max().map_or(1, |c| c + 1);
    Some(Part { start, end, has_next, segs, tails, tracks })
}

/// What the HUD says of the gallery at `path` in place of its path and its
/// contents: the hall's path, and which commits are here.
pub fn describe(path: &Path) -> Option<(PathBuf, String)> {
    let (repo, hall, gallery) = locate(path)?;
    let histories = HISTORIES.lock().unwrap();
    let history = histories.get(repo)?;
    let (start, cap) = span(gallery);
    let end = cap.min(history.commits.len());
    let total = match count(repo) {
        _ if history.complete => format!(" of {}", history.commits.len()),
        Some(total) => format!(" of {total}"),
        None => String::new(),
    };
    let commits = if end > start {
        format!("commits {}-{end}{total}, newest first", start + 1)
    } else {
        "no commits".into()
    };
    Some((hall.to_path_buf(), commits))
}

/// What `git show --stat` prints for the commit behind a mark, whose
/// path is its gallery's joined with the commit's hash.
pub fn show(commit: &Path) -> String {
    let found = locate(commit).map(|(repo, ..)| repo).zip(commit.file_name());
    let Some((repo, hash)) = found else {
        return "<not a commit>".into();
    };
    // As wide as fits the preview panel.
    let args = ["show", "--stat=74", "--no-color", "--no-show-signature", &hash.to_string_lossy()];
    match git(repo, &args) {
        Some(out) => {
            const MAX_LINES: usize = 600;
            let mut lines: Vec<&str> = out.lines().take(MAX_LINES).collect();
            if out.lines().count() > MAX_LINES {
                lines.push("...");
            }
            lines.join("\n").replace('\t', "    ")
        }
        None => "<git show failed>".into(),
    }
}

/// Lays out the gallery at `path` (see [`is_log_room`]). Until git has
/// listed its commits, and the next gallery's, the result is `pending`: an
/// empty room, to be asked for again.
pub fn layout(path: &Path) -> RoomLayout {
    let mut l = RoomLayout { arched: true, ..RoomLayout::blank(path) };
    let Some((repo, _, gallery)) = locate(path) else {
        return l;
    };
    let mut histories = HISTORIES.lock().unwrap();
    let history = histories.entry(repo.to_path_buf()).or_insert_with(|| History {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        commits: Vec::new(),
        graph: Graph::default(),
        complete: false,
        fetching: false,
    });
    // The next gallery's width decides where the two meet, so that one has
    // to be known as well; one commit more than it holds tells where its
    // paths go on to.
    let need = span(gallery + 1).1 + 1;
    request(repo, history, need);
    if !history.complete && history.commits.len() < need {
        l.pending = true;
        return l;
    }
    let Some(part) = part(history, gallery) else {
        l.error = Some("git lists no commits here".into());
        return l;
    };
    let (start, end, has_next) = (part.start, part.end, part.has_next);
    let commits = &history.commits[start..end];
    let nodes = &history.graph.nodes[start..end];
    l.width = part.width();
    l.depth = part.depth();
    let (hw, depth) = (l.width / 2.0, l.depth);

    // Everything is placed from the side wall the milestones stand along,
    // which runs straight through the whole hall, and rows keep their
    // spacing across the joins: a gallery's ends lie halfway between rows.
    let lane_x = |col: usize| -hw + GRAPH_X + col as f32 * LANE;
    let lead = if start == 0 { LEAD } else { 0.0 };
    let row_z = |row: usize| -(lead + (row as f32 - start as f32 + 0.5) * ROW);

    // The neighbouring galleries are as wide as their own paths need, and
    // joined openly: side walls flush along the milestones, the opening as
    // wide as the narrower of the two.
    let prev = gallery.checked_sub(1).and_then(|g| self::part(history, g));
    let next = if has_next { self::part(history, gallery + 1) } else { None };
    l.arched = prev.is_none();
    l.entrance = prev.as_ref().map(|p| (-hw, -hw + l.width.min(p.width())));
    if let Some(next) = &next {
        let open = (-hw, -hw + l.width.min(next.width()));
        l.doors.push(Door {
            entry: entry("older commits".into(), path.join(end.to_string()), EntryKind::Dir),
            wall: Wall::North,
            point: Vec3::new((open.0 + open.1) / 2.0, 0.0, -depth),
            outward: Vec3::NEG_Z,
            child_place: Place::new(Vec3::new(next.width() / 2.0 - hw, 0.0, -depth), 0),
            floor: 0,
            arched: false,
            open: Some(open),
            locked: None,
        });
    }
    // One row of lamps for the whole hall.
    let lamps = ((depth / LAMP_STEP).round() as usize).max(1);
    l.lamps = Some(LampRow {
        x: -hw + LAMP_X,
        z: -LAMP_STEP / 2.0,
        step: -LAMP_STEP,
        count: lamps,
        before: if prev.is_some() { LAMPS_BEYOND } else { 0 },
        after: if next.is_some() { LAMPS_BEYOND } else { 0 },
    });

    // Everything on the floor is a flat box standing on it; what should
    // show on top where two cross is the taller.
    let mut paint: Vec<(Transform, Color)> = Vec::new();
    let slab = |paint: &mut Vec<_>, min: Vec2, max: Vec2, top: f32, color: Color| {
        let (c, size) = ((min + max) / 2.0, max - min);
        paint.push((
            Transform::from_xyz(c.x, top / 2.0, c.y).with_scale(Vec3::new(size.x, top, size.y)),
            color,
        ));
    };
    // A path through `points` (x, z; each further from the entrance than
    // the one before), in a neighbouring gallery too: each draws its part.
    let near = if prev.is_some() { 0.0 } else { f32::INFINITY };
    let far = if next.is_some() { -depth } else { f32::NEG_INFINITY };
    let mut prisms = Vec::new();
    let mut line = |points: &[Vec2], color: usize| {
        // Each colour at its own height: crossing paths never share a face.
        let top = 0.02 + 0.002 * (color % LANE_COLORS.len()) as f32;
        let color = LANE_COLORS[color % LANE_COLORS.len()];
        prisms.extend(strip(points, near, far).into_iter().map(|corners| Prism { corners, top, color }));
    };

    // A dark runner under it all, like the terminal the graph comes from,
    // from one end of the hall to the other.
    slab(
        &mut paint,
        Vec2::new(lane_x(0) - 0.9, if has_next { -depth } else { row_z(end - 1) - ROW }),
        Vec2::new(lane_x(part.tracks - 1) + 0.9, if start > 0 { 0.0 } else { row_z(0) + ROW }),
        0.008,
        Color::srgb(0.035, 0.035, 0.045),
    );

    for s in part.segs {
        let (a, b) = (Vec2::new(lane_x(s.from), row_z(s.row)), Vec2::new(lane_x(s.to), row_z(s.row + 1)));
        let bend = if s.from == s.to { Bend::Straight } else { s.bend };
        match bend {
            Bend::Straight => line(&[a, b], s.color),
            Bend::Start => line(&[a, Vec2::new(b.x, a.y - BEND * ROW), b], s.color),
            Bend::End => line(&[a, Vec2::new(a.x, b.y + BEND * ROW), b], s.color),
        }
    }
    for &(from, to, color) in &part.tails {
        let z = row_z(end - 1);
        line(&[Vec2::new(lane_x(from), z), Vec2::new(lane_x(to), z - BEND * ROW)], color);
    }

    for (i, (c, &(col, color))) in commits.iter().zip(nodes).enumerate() {
        let row = start + i;
        let (x, z) = (lane_x(col), row_z(row));
        let lane_color = LANE_COLORS[color % LANE_COLORS.len()];

        // The commit: a white square with its path's colour at the centre.
        // Commits that branches or tags point at are gold, eight-pointed
        // stars instead: two squares, one turned an eighth. The star of the
        // main branch glints.
        let marked = !c.refs.is_empty();
        let glints = is_main(&c.refs);
        let face = if marked { Color::srgb(1.0, 0.82, 0.3) } else { Color::srgb(0.95, 0.95, 0.95) };
        let turns: &[f32] = if marked { &[0.0, std::f32::consts::FRAC_PI_4] } else { &[0.0] };
        for (size, top, tint) in [(NODE, 0.04, face), (NODE * 0.5, 0.046, lane_color)] {
            for &turn in turns {
                paint.push((
                    Transform::from_xyz(x, top / 2.0, z)
                        .with_rotation(Quat::from_rotation_y(turn))
                        .with_scale(Vec3::new(size, top, size)),
                    if glints && size == NODE { tint.with_alpha(GLINT_ALPHA) } else { tint },
                ));
            }
        }

        // Over a star, what makes it one: each branch and tag on a line.
        if marked {
            l.captions.push(Caption {
                pos: Vec3::new(x, REF_H, z),
                text: c.refs.replace(", ", "\n"),
                style: LabelStyle::Ref,
            });
        }

        let mut info = format!("{} {}\n{}  {}", c.short, c.subject, c.author, c.date);
        if marked {
            info += &format!("\n({})", c.refs);
        }
        l.marks.push(Mark {
            entry: entry(info, path.join(&c.short), EntryKind::Other),
            min: Vec3::new(x - NODE_REACH, 0.0, z - NODE_REACH),
            max: Vec3::new(x + NODE_REACH, NODE_REACH_H, z + NODE_REACH),
        });

        // A milestone against the side wall and a line across the floor
        // where the month changes (and at the very start), named for the
        // month that begins there. Both lie just inside the commit's own
        // gallery when it is the first of one.
        let month = |c: &Commit| c.date.get(..7).map(str::to_owned);
        if row == 0 || month(c) != month(&history.commits[row - 1]) {
            let zb = z + ROW / 2.0 - 0.08;
            let stone_x = -hw + 0.3;
            slab(
                &mut paint,
                Vec2::new(stone_x, zb - 0.025),
                Vec2::new(lane_x(part.tracks - 1) + 0.6, zb + 0.025),
                0.017,
                Color::srgb(0.9, 0.75, 0.3),
            );
            paint.push((
                Transform::from_xyz(stone_x, 0.35, zb).with_scale(Vec3::new(0.34, 0.7, 0.14)),
                Color::srgb(0.5, 0.48, 0.45),
            ));
            l.captions.push(Caption {
                pos: Vec3::new(stone_x, 0.95, zb),
                text: month(c).unwrap_or_else(|| "?".into()),
                style: LabelStyle::Month,
            });
        }
    }

    l.paint = paint;
    l.prisms = prisms;
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(hash: &str, parents: &[&str]) -> Commit {
        Commit {
            hash: hash.into(),
            parents: parents.iter().map(|p| p.to_string()).collect(),
            short: hash.into(),
            author: "someone".into(),
            date: "2026-12-24 10:00:00 +0000".into(),
            refs: String::new(),
            subject: "a change".into(),
        }
    }

    fn graph(commits: &[Commit]) -> Graph {
        let mut g = Graph::default();
        commits.iter().for_each(|c| g.push(c));
        g
    }

    /// Every commit is joined to each of its parents by a path that leaves
    /// its column and arrives in the parent's, unbroken from row to row.
    fn assert_connected(commits: &[Commit], g: &Graph) {
        let row_of = |hash: &str| commits.iter().position(|c| c.hash == hash);
        for (row, c) in commits.iter().enumerate() {
            for parent in &c.parents {
                let Some(end) = row_of(parent) else { continue };
                // Columns a path from this commit can be in, row by row.
                let mut cols = vec![g.nodes[row].0];
                for r in row..end {
                    cols = g
                        .segs
                        .iter()
                        .filter(|s| s.row == r && cols.contains(&s.from))
                        .map(|s| s.to)
                        .collect();
                    assert!(!cols.is_empty(), "{} -> {parent}: path stops at row {r}", c.hash);
                }
                assert!(cols.contains(&g.nodes[end].0), "{} -> {parent}: path misses it", c.hash);
            }
        }
    }

    #[test]
    fn a_straight_history_is_one_column() {
        let commits = [commit("c", &["b"]), commit("b", &["a"]), commit("a", &[])];
        let g = graph(&commits);
        assert_eq!(g.lanes.len(), 1);
        assert_eq!(g.segs.len(), 2);
        assert!(g.segs.iter().all(|s| s.bend == Bend::Straight));
        assert!(g.tails().is_empty());
        assert_connected(&commits, &g);
    }

    #[test]
    fn branches_merges_and_extra_tips_stay_connected() {
        // A merge of two branches, a second tip off an older commit, and an
        // octopus merge; `x`'s parent is beyond the end of the list.
        let commits = [
            commit("m", &["d", "e"]),
            commit("t", &["b"]),
            commit("d", &["c"]),
            commit("e", &["c"]),
            commit("o", &["c", "b", "x"]),
            commit("c", &["b"]),
            commit("b", &["a"]),
            commit("x", &["gone"]),
            commit("a", &[]),
        ];
        let g = graph(&commits);
        assert_eq!(g.nodes.len(), commits.len());
        assert!(g.lanes.len() >= 3);
        assert_connected(&commits, &g);
        // Paths are recorded in the order of their rows.
        assert!(g.segs.windows(2).all(|w| w[0].row <= w[1].row));
        // The path to the commit that isn't listed runs off the end.
        assert_eq!(g.tails().len(), 1);
        // The merge's second parent gets a colour of its own.
        assert_ne!(g.nodes[0].1, g.nodes[3].1);
    }

    #[test]
    fn the_main_branch_is_found() {
        let (main, master) = ("refs/heads/main", "refs/heads/master");
        let (remote_main, remote_master) = ("refs/remotes/origin/main", "refs/remotes/origin/master");
        assert_eq!(main_ref(&[], Some("refs/heads/dev")), None);
        assert_eq!(main_ref(&[master], Some("refs/heads/dev")), Some(master));
        assert_eq!(main_ref(&[master, remote_main], None), Some(master));
        assert_eq!(main_ref(&[remote_master, remote_main], Some("refs/heads/dev")), Some(remote_main));
        // With both, the one checked out, or `main`.
        assert_eq!(main_ref(&[master, main], Some(master)), Some(master));
        assert_eq!(main_ref(&[master, main], Some("refs/heads/dev")), Some(main));
    }

    #[test]
    fn bots_are_told_from_people() {
        for name in ["dependabot[bot]", "github-actions[bot]", "renovate-bot", "Release Bot", "mergifybot", "BOT"] {
            assert!(is_bot(name, "someone@example.com"), "{name}");
        }
        // Known by name alone, however it is written.
        for name in ["Cursor Agent", "Claude", " claude ", "Fly.io", "Onlook", "github-actions", "copilot-swe-agent"] {
            assert!(is_bot(name, "someone@example.com"), "{name}");
        }
        assert!(KNOWN_BOTS.iter().all(|name| *name == name.trim().to_lowercase()));
        // Only the whole name counts.
        for name in ["Claude Shannon", "Jean-Claude", "Cursor Agent Smith", "fly", "onlooker"] {
            assert!(!is_bot(name, "someone@example.com"), "{name}");
        }
        assert!(is_bot("Renovate", "29139614+renovate[bot]@users.noreply.github.com"));
        for name in ["", "Bo", "bot1234 smith", "Charles Talbot", "Abbot Costello", "Robot Wars Fan", "0xTiger"] {
            assert!(!is_bot(name, "someone@example.com"), "{name}");
        }
    }

    #[test]
    fn main_branches_are_told_from_other_refs() {
        for refs in ["master", "HEAD -> main", "tag: v1, origin/main", "HEAD -> dev, upstream/master"] {
            assert!(is_main(refs), "{refs}");
        }
        for refs in ["", "tag: main", "HEAD -> maintenance", "origin/HEAD", "main-2, tag: master"] {
            assert!(!is_main(refs), "{refs}");
        }
    }

    /// The two pieces of a bent path share the corners where they meet,
    /// keep their width, and stay within the edges of the straight one.
    #[test]
    fn paths_are_mitred_at_bends() {
        let (inf, half) = (f32::INFINITY, LINE_W / 2.0);
        let points = [Vec2::new(0.0, 0.0), Vec2::new(1.4, -0.6), Vec2::new(1.4, -1.0)];
        let pieces = strip(&points, inf, -inf);
        assert_eq!(pieces.len(), 2);
        let (slant, straight) = (pieces[0], pieces[1]);
        assert!(slant[3].distance(straight[0]) < 1e-5 && slant[2].distance(straight[1]) < 1e-5);
        // The slanted piece is as wide as the path, measured across it.
        let d = (points[1] - points[0]).normalize();
        for (l, r) in [(slant[0], slant[1]), (slant[3], slant[2])] {
            assert!(((l - r).perp_dot(d).abs() - LINE_W).abs() < 1e-5);
        }
        for p in slant.into_iter().chain(straight) {
            assert!(p.x <= 1.4 + half + 1e-5, "{p} sticks out");
        }
        // Its far end is square, half the width beyond the last point.
        assert!((straight[2].y - (-1.0 - half)).abs() < 1e-5 && (straight[3].y - straight[2].y).abs() < 1e-5);

        // Cut where the next gallery begins, each part ends on that line.
        let (here, there) = (strip(&points, inf, -0.5), strip(&points, -0.5, -inf));
        assert_eq!((here.len(), there.len()), (1, 2));
        assert!(here[0][2].y == -0.5 && here[0][3].y == -0.5);
        assert!(there[0][0].y == -0.5 && there[0][1].y == -0.5);
        assert!(here[0][2].distance(there[0][1]) < 1e-5 && here[0][3].distance(there[0][0]) < 1e-5);
    }

    /// A gallery's path gives its repository and its place in the chain,
    /// however deep; a commit's path leads back to the repository too.
    #[test]
    fn galleries_are_found_by_their_paths() {
        let repo = std::env::temp_dir().join(format!("fv3d-gitlog-{}", std::process::id()));
        let hall = repo.join(ROOM_NAME);
        assert_eq!(locate(&hall), Some((repo.as_path(), hall.as_path(), 0)));
        let third = hall.join("45").join("95");
        assert_eq!(locate(&third), Some((repo.as_path(), hall.as_path(), 2)));
        assert!(is_log_room(&third));
        assert_eq!(locate(&third.join("abc1234")).map(|l| l.0), Some(repo.as_path()));
        assert!(!is_log_room(&repo) && !is_log_room(&repo.join("src")));
    }

    /// Galleries follow one another without a gap, and each but the last
    /// is a whole number of lamp spacings long, so the lamps of the hall
    /// stay evenly spaced.
    #[test]
    fn galleries_tile_the_history() {
        assert_eq!(span(0), (0, FIRST));
        for g in 0..5 {
            assert_eq!(span(g).1, span(g + 1).0);
        }
        let part = |start, end| Part { start, end, has_next: true, segs: &[], tails: Vec::new(), tracks: 1 };
        for (start, end) in [span(0), span(1), span(7)] {
            let depth = part(start, end).depth();
            assert!((depth / LAMP_STEP).fract() == 0.0, "gallery of {depth} m");
        }
        // Wider only once the paths need more than the narrowest room has.
        let wide = Part { tracks: 12, ..part(0, FIRST) };
        assert_eq!(part(0, FIRST).width(), MIN_ROOM_W);
        assert!((wide.width() - (GRAPH_X + 11.0 * LANE + SIDE)).abs() < 1e-4);
    }
}

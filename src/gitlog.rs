//! A git repository's history as a room: what `git log --oneline --graph
//! --all` prints, laid out on the floor of a long hall off the repository's
//! root. The branch paths run along the floor, newest commit nearest the
//! entrance; each commit has a placard beside the graph, and a milestone
//! stands wherever the month changes.
//!
//! The hall is not a folder: its path is the repository's root joined with
//! [`ROOM_NAME`], and each commit's is that joined with its short hash.
//!
//! Git is run as a program (`git log`, `git rev-list`, `git show`), which
//! only reads the repository. Where it is missing or fails there is simply
//! no hall. It runs in the background: a repository whose history takes
//! longer than [`GRACE`] to list gets its doorway when the list arrives.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use bevy::prelude::*;

use crate::fsread::{EntryKind, FsEntry};
use crate::layout::{Caption, LabelStyle, MAX_ROOM_W, MIN_ROOM_W, RoomLayout, Sign};

/// Name of the hall, as the last part of its path and on its doorway.
pub const ROOM_NAME: &str = "git log --oneline --graph --all";

/// Most commits laid out (the newest ones).
const MAX_COMMITS: usize = 300;
/// How long the first request for a repository's history waits for git
/// before carrying on without it.
const GRACE: Duration = Duration::from_millis(200);

/// Floor between one commit and the next.
const ROW: f32 = 1.0;
/// z distance from the entrance to the newest commit.
const TOP: f32 = 3.0;
/// Spacing of the branch paths, unless there are too many to fit.
const LANE_MAX: f32 = 0.7;
/// Widest the graph gets; with more paths they move closer together.
const GRAPH_MAX_W: f32 = 7.0;
/// From the last path to the row of placards.
const SIGN_GAP: f32 = 1.0;
/// Free floor on either side of the graph and its placards.
const SIDE: f32 = 1.6;
/// How far along a row a path that changes column runs at a slant.
const BEND: f32 = 0.6;
/// Height of a placard's centre, and its tilt towards the graph (radians).
const SIGN_H: f32 = 1.0;
const SIGN_TILT: f32 = 0.6;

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

struct GitLog {
    /// Newest first, parents after their children.
    commits: Vec<Commit>,
    /// Commits in the repository, of which `commits` are the newest.
    total: usize,
}

enum Slot {
    Running(Receiver<Option<Arc<GitLog>>>),
    Done(Option<Arc<GitLog>>),
}

/// Histories by repository root, kept until [`forget`].
static LOGS: LazyLock<Mutex<HashMap<PathBuf, Slot>>> = LazyLock::new(Mutex::default);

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
    let out = cmd.output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn fetch(repo: &Path) -> Option<GitLog> {
    // `--graph` lists in topological order; so does this.
    let out = git(
        repo,
        &[
            "log",
            "--all",
            "--topo-order",
            &format!("--max-count={MAX_COMMITS}"),
            "--no-show-signature",
            "--no-color",
            "--format=%H%x1f%P%x1f%h%x1f%an%x1f%ci%x1f%D%x1f%s",
        ],
    )?;
    let commits: Vec<Commit> = out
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
    if commits.is_empty() {
        return None;
    }
    let total = if commits.len() < MAX_COMMITS {
        commits.len()
    } else {
        git(repo, &["rev-list", "--all", "--count"])
            .and_then(|n| n.trim().parse().ok())
            .unwrap_or(commits.len())
    };
    Some(GitLog { commits, total })
}

/// The history of the repository at `repo`, if git has listed it. The first
/// request starts git and waits [`GRACE`] for it; a list that takes longer
/// is announced by [`arrived`].
fn log(repo: &Path) -> Option<Arc<GitLog>> {
    let mut logs = LOGS.lock().unwrap();
    if !logs.contains_key(repo) {
        let (tx, rx) = mpsc::channel();
        let dir = repo.to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(fetch(&dir).map(Arc::new));
        });
        let slot = match rx.recv_timeout(GRACE) {
            Ok(log) => Slot::Done(log),
            Err(RecvTimeoutError::Timeout) => Slot::Running(rx),
            Err(RecvTimeoutError::Disconnected) => Slot::Done(None),
        };
        logs.insert(repo.to_path_buf(), slot);
    }
    match &logs[repo] {
        Slot::Done(log) => log.clone(),
        Slot::Running(_) => None,
    }
}

/// Repositories whose history has been listed since [`log`] gave up waiting
/// for it: their rooms were laid out without the hall's doorway.
pub fn arrived() -> Vec<PathBuf> {
    let mut logs = LOGS.lock().unwrap();
    let mut out = Vec::new();
    for (repo, slot) in logs.iter_mut() {
        let Slot::Running(rx) = slot else { continue };
        let log = match rx.try_recv() {
            Ok(log) => log,
            Err(TryRecvError::Empty) => continue,
            Err(TryRecvError::Disconnected) => None,
        };
        if log.is_some() {
            out.push(repo.clone());
        }
        *slot = Slot::Done(log);
    }
    out
}

/// Forgets the histories listed so far, so they are read again.
pub fn forget() {
    LOGS.lock().unwrap().retain(|_, slot| matches!(slot, Slot::Running(_)));
}

fn entry(name: String, path: PathBuf, kind: EntryKind, children: Option<usize>) -> FsEntry {
    FsEntry {
        name,
        path,
        kind,
        is_symlink: false,
        broken_link: false,
        size: 0,
        child_count: children,
        modified: None,
        readonly: true,
        executable: false,
    }
}

/// Whether `path` is a repository's history hall rather than a folder.
pub fn is_log_room(path: &Path) -> bool {
    path.file_name().is_some_and(|n| n == ROOM_NAME) && path.symlink_metadata().is_err()
}

/// The doorway to the history hall of `dir`, if `dir` is the root of a git
/// repository whose history git can list.
pub fn door(dir: &Path) -> Option<FsEntry> {
    // A worktree's or submodule's `.git` is a file.
    if !dir.join(".git").exists() {
        return None;
    }
    let path = dir.join(ROOM_NAME);
    // In the unlikely case of a real entry of that name, it keeps the name.
    if path.symlink_metadata().is_ok() {
        return None;
    }
    let log = log(dir)?;
    Some(entry(ROOM_NAME.into(), path, EntryKind::Dir, Some(log.commits.len())))
}

/// What `git show --stat` prints for the commit behind a placard, whose
/// path is the hall's joined with the commit's hash.
pub fn show(commit: &Path) -> String {
    let found = commit.parent().and_then(Path::parent).zip(commit.file_name());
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

struct Graph {
    /// Column and colour of each commit.
    nodes: Vec<(usize, usize)>,
    segs: Vec<Seg>,
    cols: usize,
    /// Paths that run on below the last row, to commits not laid out:
    /// (column in the last row, column below it, colour).
    tails: Vec<(usize, usize, usize)>,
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

/// Arranges commits (children before parents) into columns: each commit
/// takes over the leftmost path leading to it, or starts one in the first
/// free column; its first parent carries the path on, further parents get
/// paths of their own.
fn graph(commits: &[Commit]) -> Graph {
    fn free(lanes: &mut Vec<Option<Lane>>) -> usize {
        lanes.iter().position(Option::is_none).unwrap_or_else(|| {
            lanes.push(None);
            lanes.len() - 1
        })
    }
    let mut lanes: Vec<Option<Lane>> = Vec::new();
    let mut colors = 0;
    let mut out = Graph { nodes: Vec::new(), segs: Vec::new(), cols: 0, tails: Vec::new() };
    for (row, c) in commits.iter().enumerate() {
        let leads_here = |l: &Option<Lane>| l.as_ref().is_some_and(|l| l.expect == c.hash);
        let (col, color) = match lanes.iter().position(leads_here) {
            Some(k) => (k, lanes[k].as_ref().map_or(0, |l| l.color)),
            None => {
                colors += 1;
                (free(&mut lanes), colors - 1)
            }
        };
        // Every path comes down a row, those leading here into this column.
        for (k, lane) in lanes.iter_mut().enumerate() {
            let Some(lane) = lane else { continue };
            let to = if lane.expect == c.hash { col } else { k };
            let bend = match (lane.from == k, to == k) {
                (true, true) => Bend::Straight,
                (true, false) => Bend::End,
                (false, _) => Bend::Start,
            };
            out.segs.push(Seg { row: row - 1, from: lane.from, to, color: lane.color, bend });
            for from in lane.extra.drain(..) {
                out.segs.push(Seg { row: row - 1, from, to, color: lane.color, bend: Bend::Start });
            }
            lane.from = k;
        }
        for lane in lanes.iter_mut().filter(|l| leads_here(l)) {
            *lane = None;
        }
        out.nodes.push((col, color));
        for (i, parent) in c.parents.iter().enumerate() {
            if let Some(lane) = lanes.iter_mut().flatten().find(|l| l.expect == *parent) {
                lane.extra.push(col);
                continue;
            }
            let (k, color) = if i == 0 {
                (col, color)
            } else {
                colors += 1;
                (free(&mut lanes), colors - 1)
            };
            lanes[k] = Some(Lane { expect: parent.clone(), color, from: col, extra: Vec::new() });
        }
    }
    out.cols = lanes.len().max(1);
    for (k, lane) in lanes.iter().enumerate() {
        if let Some(lane) = lane {
            let from = std::iter::once(lane.from).chain(lane.extra.iter().copied());
            out.tails.extend(from.map(|f| (f, k, lane.color)));
        }
    }
    out
}

/// Lays out the history hall at `path` (see [`is_log_room`]).
pub fn layout(path: &Path) -> RoomLayout {
    let repo = path.parent().unwrap_or(path);
    let mut l = RoomLayout {
        path: path.to_path_buf(),
        width: MIN_ROOM_W,
        depth: 8.0,
        has_entrance: true,
        floors: 1,
        doors: Vec::new(),
        hearth_z: None,
        units: Vec::new(),
        books: Vec::new(),
        readme: None,
        shelf_dirs: 0,
        books_not_shown: 0,
        rooms_not_shown: 0,
        error: None,
        arched: true,
        paint: Vec::new(),
        signs: Vec::new(),
        captions: Vec::new(),
    };
    let Some(log) = log(repo) else {
        l.error = Some("git has not listed this repository's history".into());
        return l;
    };
    let commits = &log.commits;
    let g = graph(commits);

    let pitch = (GRAPH_MAX_W / g.cols as f32).min(LANE_MAX);
    let graph_w = pitch * (g.cols - 1) as f32;
    let block_w = graph_w + SIGN_GAP;
    let lane_x = |col: usize| -block_w / 2.0 + col as f32 * pitch;
    let row_z = |row: usize| -(TOP + row as f32 * ROW);
    let sign_x = lane_x(0) + block_w;
    // Left edge of the graph, where the milestones stand.
    let edge_x = lane_x(0) - pitch / 2.0 - 0.6;
    let line_w = (pitch * 0.28).clamp(0.03, 0.12);
    let node = (pitch * 0.55).clamp(0.08, 0.34);
    let truncated = log.total > commits.len();
    let last_z = row_z(commits.len() - 1) - if g.tails.is_empty() { 0.5 } else { ROW };
    l.width = (block_w + 2.0 * SIDE).clamp(MIN_ROOM_W, MAX_ROOM_W);
    l.depth = -last_z + 3.0;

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
    // A line between two points (x, z), with square caps.
    let line = |paint: &mut Vec<_>, a: Vec2, b: Vec2, color: usize| {
        let d = b - a;
        let rot = if d.x.abs() < 1e-5 { Quat::IDENTITY } else { Quat::from_rotation_y(d.x.atan2(d.y)) };
        let mid = (a + b) / 2.0;
        // Each colour at its own height: crossing paths never share a face.
        let top = 0.02 + 0.002 * (color % LANE_COLORS.len()) as f32;
        paint.push((
            Transform::from_xyz(mid.x, top / 2.0, mid.y)
                .with_rotation(rot)
                .with_scale(Vec3::new(line_w, top, d.length() + line_w)),
            LANE_COLORS[color % LANE_COLORS.len()],
        ));
    };

    // A dark runner under it all, like the terminal the graph comes from.
    slab(
        &mut paint,
        Vec2::new(edge_x - 0.3, last_z),
        Vec2::new(sign_x + 0.5, row_z(0) + ROW),
        0.008,
        Color::srgb(0.035, 0.035, 0.045),
    );

    for s in &g.segs {
        let (a, b) = (Vec2::new(lane_x(s.from), row_z(s.row)), Vec2::new(lane_x(s.to), row_z(s.row + 1)));
        let bend = if s.from == s.to { Bend::Straight } else { s.bend };
        match bend {
            Bend::Straight => line(&mut paint, a, b, s.color),
            Bend::Start => {
                let corner = Vec2::new(b.x, a.y - BEND * ROW);
                line(&mut paint, a, corner, s.color);
                line(&mut paint, corner, b, s.color);
            }
            Bend::End => {
                let corner = Vec2::new(a.x, b.y + BEND * ROW);
                line(&mut paint, a, corner, s.color);
                line(&mut paint, corner, b, s.color);
            }
        }
    }
    for &(from, to, color) in &g.tails {
        let z = row_z(commits.len() - 1);
        line(&mut paint, Vec2::new(lane_x(from), z), Vec2::new(lane_x(to), z - BEND * ROW), color);
    }

    let wood = Color::srgb(0.2, 0.12, 0.07);
    for (row, (c, &(col, color))) in commits.iter().zip(&g.nodes).enumerate() {
        let (x, z) = (lane_x(col), row_z(row));
        let lane_color = LANE_COLORS[color % LANE_COLORS.len()];

        // The commit: a white octagon with its path's colour at the centre.
        for (size, top, tint) in [(node, 0.04, Color::srgb(0.95, 0.95, 0.95)), (node * 0.5, 0.046, lane_color)] {
            for turn in [0.0, std::f32::consts::FRAC_PI_4] {
                paint.push((
                    Transform::from_xyz(x, top / 2.0, z)
                        .with_rotation(Quat::from_rotation_y(turn))
                        .with_scale(Vec3::new(size, top, size)),
                    tint,
                ));
            }
        }
        // A faint line across to its placard, under the paths it crosses.
        slab(
            &mut paint,
            Vec2::new(x, z - 0.012),
            Vec2::new(sign_x, z + 0.012),
            0.013,
            Color::srgb(0.3, 0.3, 0.33),
        );

        // The placard: a post with a board tilted towards the graph, on a
        // backing in the path's colour. Commits that branches or tags
        // point at get a brighter board.
        let post = Vec3::new(sign_x, 0.0, z);
        paint.push((
            Transform::from_translation(post + Vec3::Y * SIGN_H / 2.0).with_scale(Vec3::new(0.06, SIGN_H, 0.06)),
            wood,
        ));
        let tilt = Quat::from_rotation_z(SIGN_TILT);
        let centre = post + Vec3::Y * SIGN_H;
        let board = if c.refs.is_empty() { Color::srgb(0.80, 0.75, 0.62) } else { Color::srgb(1.0, 0.88, 0.45) };
        paint.push((
            Transform::from_translation(centre).with_rotation(tilt).with_scale(Vec3::new(0.42, 0.02, 0.78)),
            lane_color,
        ));
        paint.push((
            Transform::from_translation(centre + tilt * Vec3::Y * 0.014)
                .with_rotation(tilt)
                .with_scale(Vec3::new(0.34, 0.02, 0.7)),
            board,
        ));

        let mut info = format!("{} {}\n{}  {}", c.short, c.subject, c.author, c.date);
        if !c.refs.is_empty() {
            info += &format!("\n({})", c.refs);
        }
        let half = Vec3::new(0.2, 0.16, 0.39);
        l.signs.push(Sign {
            entry: entry(info, path.join(&c.short), EntryKind::Other, None),
            post,
            min: centre - half,
            max: centre + half,
        });

        // A milestone and a line across the floor where the month changes
        // (and at the start), named for the month that begins there.
        let month = |c: &Commit| c.date.get(..7).map(str::to_owned);
        if row == 0 || month(c) != month(&commits[row - 1]) {
            let zb = z + ROW / 2.0;
            slab(
                &mut paint,
                Vec2::new(edge_x, zb - 0.025),
                Vec2::new(sign_x + 0.3, zb + 0.025),
                0.017,
                Color::srgb(0.9, 0.75, 0.3),
            );
            paint.push((
                Transform::from_xyz(edge_x, 0.35, zb).with_scale(Vec3::new(0.34, 0.7, 0.14)),
                Color::srgb(0.5, 0.48, 0.45),
            ));
            l.captions.push(Caption {
                pos: Vec3::new(edge_x, 0.95, zb),
                text: month(c).unwrap_or_else(|| "?".into()),
                style: LabelStyle::Month,
            });
        }
    }

    let name = repo.file_name().unwrap_or(repo.as_os_str()).to_string_lossy();
    let count = if truncated {
        format!("the newest {} of {} commits", commits.len(), log.total)
    } else {
        format!("{} commits, newest first", commits.len())
    };
    l.captions.push(Caption {
        pos: Vec3::new(0.0, 2.3, -1.4),
        text: format!("{name}\n{count}"),
        style: LabelStyle::Git,
    });
    if truncated {
        l.captions.push(Caption {
            pos: Vec3::new(0.0, 1.6, last_z - 1.0),
            text: format!("+{} older commits not shown", log.total - commits.len()),
            style: LabelStyle::Plain,
        });
    }
    l.paint = paint;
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
        assert_eq!(g.cols, 1);
        assert_eq!(g.segs.len(), 2);
        assert!(g.segs.iter().all(|s| s.bend == Bend::Straight));
        assert!(g.tails.is_empty());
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
        assert!(g.cols >= 3);
        // Paths in the same row lead to different commits, or share a column.
        assert_connected(&commits, &g);
        // The path to the commit that isn't listed runs off the end.
        assert_eq!(g.tails.len(), 1);
        // The merge's second parent gets a colour of its own.
        assert_ne!(g.nodes[0].1, g.nodes[3].1);
    }
}

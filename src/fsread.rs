//! Read-only filesystem access.
//!
//! Everything in this module only *reads*: it lists directories, reads
//! metadata and reads the first few bytes of files for previews. Nothing in
//! this program ever creates, writes, renames or deletes anything on disk.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use std::collections::HashSet;
use std::sync::RwLock;

/// Folders the config file excludes (see `config.rs`): they and all in
/// them are never read, as if reading them were not permitted.
static EXCLUDED: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// What reading an excluded folder fails with.
pub const EXCLUDED_ERROR: &str = "excluded by config file";

pub fn set_excluded(paths: Vec<PathBuf>) {
    *EXCLUDED.write().unwrap() = paths;
}

/// Opens a directory for listing, unless the config file excludes it.
pub fn read_dir(dir: &Path) -> io::Result<fs::ReadDir> {
    if EXCLUDED.read().unwrap().iter().any(|x| dir.starts_with(x)) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, EXCLUDED_ERROR));
    }
    fs::read_dir(dir)
}

/// Bytes read from a file for its preview.
const PREVIEW_BYTES: u64 = 128 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Dir,
    File,
    Other,
}

#[derive(Clone, Debug)]
pub struct FsEntry {
    pub name: String,
    pub path: PathBuf,
    pub kind: EntryKind,
    pub is_symlink: bool,
    /// A symlink whose target can't be reached (missing, or a loop).
    pub broken_link: bool,
    /// File size in bytes (0 for directories).
    pub size: u64,
    /// Number of visible children for directories, `None` if unknown/unreadable.
    pub child_count: Option<usize>,
    pub modified: Option<SystemTime>,
    pub readonly: bool,
    /// A regular file with an execute bit set (always false off Unix).
    pub executable: bool,
}

/// Lists a directory. Directories come first, then files, both sorted
/// case-insensitively by name. Hidden entries are skipped unless
/// `show_hidden` is set or the path is in `always_show`.
pub fn list_dir(
    dir: &Path,
    show_hidden: bool,
    always_show: &HashSet<PathBuf>,
) -> io::Result<Vec<FsEntry>> {
    let mut entries: Vec<FsEntry> = scan_dir(dir, show_hidden, always_show)?.map(Listed::read).collect();
    sort_entries(&mut entries);
    Ok(entries)
}

/// Sorts entries as [`list_dir`] gives them: directories first, then
/// files, both case-insensitively by name.
pub fn sort_entries(entries: &mut [FsEntry]) {
    entries.sort_by(|a, b| {
        let rank = |e: &FsEntry| match e.kind {
            EntryKind::Dir => 0,
            EntryKind::File => 1,
            EntryKind::Other => 2,
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

/// An entry of a directory as its listing alone gives it: no more is known
/// of it than its name and whether it is a directory, which costs nothing
/// to find out (but for a symlink). The rest takes reading its metadata
/// (see [`Listed::read`]), which for many entries is what takes the time.
pub struct Listed {
    pub name: String,
    pub path: PathBuf,
    /// A directory, or a symlink to one.
    pub is_dir: bool,
}

impl Listed {
    /// All there is to know of the entry, from its metadata.
    pub fn read(self) -> FsEntry {
        crate::perf::count_entries(1);
        read_entry(self.path, self.name)
    }
}

/// The entries of a directory, in no order, without reading their metadata.
/// Hidden entries are skipped as in [`list_dir`]. The entries are read as
/// they are asked for, so stopping early saves reading the rest.
pub fn scan_dir<'a>(
    dir: &Path,
    show_hidden: bool,
    always_show: &'a HashSet<PathBuf>,
) -> io::Result<impl Iterator<Item = Listed> + 'a> {
    let entries = read_dir(dir)?;
    crate::perf::count_listing(0);
    Ok(entries.filter_map(|e| e.ok()).filter_map(move |e| {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let hidden = name.starts_with('.');
        if hidden && !show_hidden && !always_show.contains(&path) {
            return None;
        }
        // The listing says what kind of entry it is, except where a symlink
        // leads, or on filesystems that don't say: only then is it looked up.
        let is_dir = match e.file_type() {
            Ok(t) if !t.is_symlink() => t.is_dir(),
            _ => fs::metadata(&path).is_ok_and(|m| m.is_dir()),
        };
        Some(Listed { name, path, is_dir })
    }))
}

/// The entry at `path`, whatever folder it is in.
pub fn entry_at(path: &Path) -> FsEntry {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
    read_entry(path.to_path_buf(), name)
}

fn read_entry(path: PathBuf, name: String) -> FsEntry {
    let link_meta = fs::symlink_metadata(&path).ok();
    let is_symlink = link_meta.as_ref().is_some_and(|m| m.file_type().is_symlink());
    // Follow symlinks for the target's type and size; fall back to the link
    // itself. What isn't a symlink is its own target: no need to ask twice.
    let target_meta = if is_symlink { fs::metadata(&path).ok() } else { link_meta.clone() };
    let broken_link = is_symlink && target_meta.is_none();
    let meta = target_meta.or(link_meta);

    let kind = match &meta {
        Some(m) if m.is_dir() => EntryKind::Dir,
        Some(m) if m.is_file() => EntryKind::File,
        _ => EntryKind::Other,
    };

    FsEntry {
        name,
        kind,
        is_symlink,
        broken_link,
        size: meta.as_ref().filter(|m| m.is_file()).map_or(0, |m| m.len()),
        child_count: None,
        modified: meta.as_ref().and_then(|m| m.modified().ok()),
        readonly: meta.as_ref().is_some_and(|m| m.permissions().readonly()),
        executable: meta.as_ref().is_some_and(is_executable),
        path,
    }
}

#[cfg(unix)]
fn is_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn is_executable(_: &fs::Metadata) -> bool {
    false
}

/// Reads the beginning of a file (read-only) and renders it as text, or as a
/// hex dump if it looks binary.
pub fn preview(path: &Path) -> String {
    let mut buf = Vec::new();
    let read = File::open(path).and_then(|f| f.take(PREVIEW_BYTES).read_to_end(&mut buf));
    if let Err(e) = read {
        return format!("<cannot read: {e}>");
    }
    if buf.is_empty() {
        return "<empty file>".into();
    }

    let text = match std::str::from_utf8(&buf) {
        Ok(s) => Some(s),
        // The read may have cut a multi-byte character in half at the end.
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&buf[..e.valid_up_to()]).ok(),
        Err(_) => None,
    };

    match text {
        Some(s) if !s.contains('\0') => {
            const MAX_LINES: usize = 3000;
            // Markdown is laid out by the HUD, which wraps its long lines.
            let max_cols = if is_markdown(path) { usize::MAX } else { 90 };
            let mut out: Vec<String> = s
                .lines()
                .take(MAX_LINES)
                .map(|l| {
                    let l = l.replace('\t', "    ");
                    if l.chars().count() > max_cols {
                        l.chars().take(max_cols).chain("…".chars()).collect()
                    } else {
                        l
                    }
                })
                .collect();
            if s.lines().count() > MAX_LINES || buf.len() as u64 == PREVIEW_BYTES {
                out.push("…".into());
            }
            out.join("\n")
        }
        _ => {
            let mut out = String::from("<binary file>\n\n");
            for (i, chunk) in buf.chunks(16).take(16).enumerate() {
                let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
                let ascii: String = chunk
                    .iter()
                    .map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '.' })
                    .collect();
                out.push_str(&format!("{:08x}  {:<48} {}\n", i * 16, hex.join(" "), ascii));
            }
            out
        }
    }
}

/// The kernel's memory devices that get a preview of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(unix), allow(dead_code))]
pub enum Device {
    Null,
    Zero,
    Full,
    Random,
    Urandom,
}

/// Which of those devices a path is (following symlinks), if any.
#[cfg(unix)]
pub fn device(path: &Path) -> Option<Device> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let meta = fs::metadata(path).ok()?;
    if !meta.file_type().is_char_device() {
        return None;
    }
    // Character devices with major 1; the low byte is the minor.
    match meta.rdev() {
        0x103 => Some(Device::Null),
        0x105 => Some(Device::Zero),
        0x107 => Some(Device::Full),
        0x108 => Some(Device::Random),
        0x109 => Some(Device::Urandom),
        _ => None,
    }
}

/// Without Unix character devices there is nothing to recognise.
#[cfg(not(unix))]
pub fn device(_: &Path) -> Option<Device> {
    None
}

/// Whether a file's preview should be laid out as markdown.
pub fn is_markdown(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .is_some_and(|ext| matches!(ext.as_str(), "md" | "markdown" | "mdown" | "mkd"))
}

/// Whether a preview's text is a note from [`preview`] in place of the
/// file's own text.
pub fn is_notice(text: &str) -> bool {
    text == "<empty file>" || text.starts_with("<cannot read: ") || text.starts_with("<binary file>\n")
}

/// Whether `path` is a folder for temporary files or anywhere inside one:
/// the one the system gives programs for theirs (`/tmp` or `$TMPDIR`, `%TEMP%` on Windows), or
/// one of the others there usually are (`/var/tmp`, `C:\Windows\Temp`).
pub fn in_temp_dir(path: &Path) -> bool {
    static DIRS: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    let dirs = DIRS.get_or_init(|| {
        let mut dirs = vec![std::env::temp_dir()];
        if cfg!(unix) {
            dirs.extend(["/tmp", "/var/tmp"].map(PathBuf::from));
        }
        if cfg!(windows)
            && let Some(root) = std::env::var_os("SystemRoot")
        {
            dirs.push(PathBuf::from(root).join("Temp"));
        }
        // Also as they really are, where they are links (as `/tmp` is on
        // macOS) or are spelt otherwise.
        let real: Vec<PathBuf> = dirs.iter().filter_map(|dir| dir.canonicalize().ok()).collect();
        dirs.extend(real);
        dirs
    });
    dirs.iter().any(|dir| path.starts_with(dir))
}

/// Files in `/proc` whose preview is kept up to date while it is open.
const LIVE_PROC: &[&str] = &["uptime", "loadavg", "meminfo", "stat", "interrupts"];

/// The same in a process's folder, `/proc/<pid>`.
const LIVE_PROCESS: &[&str] = &["status", "stat", "statm", "io", "sched", "schedstat"];

/// Whether a file's preview should be re-read while it is open.
pub fn is_live(path: &Path) -> bool {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else {
        return false;
    };
    (dir == Path::new("/proc") && LIVE_PROC.contains(&name))
        || (crate::procfs::pid_at(dir).is_some() && LIVE_PROCESS.contains(&name))
}

/// Where a symlink points, as written in the link.
pub fn link_target(path: &Path) -> Option<String> {
    fs::read_link(path).ok().map(|t| t.to_string_lossy().into_owned())
}

/// Describes a symlink whose target can't be reached.
pub fn broken_link_preview(path: &Path) -> String {
    let target = link_target(path).unwrap_or_else(|| "<unknown>".into());
    let why = match fs::metadata(path) {
        Err(e) => e.to_string(),
        Ok(_) => "the target exists again".into(),
    };
    format!("<broken symbolic link>\n\npoints to: {target}\n{why}")
}

/// Model files larger than this stay books: they are not loaded to be
/// shown.
pub const MAX_MODEL_BYTES: u64 = 64 * 1024 * 1024;

/// Whether a file name has the extension of a 3D model that can be shown:
/// glTF, as text (`.gltf`) or binary (`.glb`).
pub fn is_model(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "gltf" | "glb")
}

/// Image files larger than this are not previewed.
pub const MAX_IMAGE_BYTES: u64 = 64 * 1024 * 1024;

/// Whether a file name has an image extension we can preview.
pub fn is_image(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" | "tga" | "qoi"
            | "pnm" | "pbm" | "pgm" | "ppm"
    )
}

/// Width and height in pixels of the image file at `path`, read from its
/// header alone; `None` if it isn't an image we can show.
pub fn image_size(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

/// Whether a file name has the extension of a video, which `ffmpeg` is
/// asked to show.
pub fn is_video(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp4" | "m4v" | "mkv" | "webm" | "mov" | "avi" | "mpg" | "mpeg" | "wmv" | "flv" | "ogv" | "3gp"
    )
}

/// PDF files larger than this are not shown.
pub const MAX_PDF_BYTES: u64 = 256 * 1024 * 1024;

/// Whether a file name has the extension of a PDF.
pub fn is_pdf(name: &str) -> bool {
    Path::new(name).extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

/// What the preview of a secret file says until it is unsealed.
pub const SEALED_NOTICE: &str = "THIS MAY CONTAIN SENSITIVE INFO, HOLD E TO VIEW";

/// Whether a file's name is that of one that usually holds secrets: an
/// environment file, a private key or a certificate bundle. Templates of
/// environment files (`.env.example`) are not.
pub fn is_secret(name: &str) -> bool {
    let lower = name.to_lowercase();
    if matches!(lower.as_str(), "id_rsa" | "id_dsa" | "id_ecdsa" | "id_ed25519") {
        return true;
    }
    if lower == ".env" || lower.ends_with(".env") {
        return true;
    }
    if let Some(rest) = lower.strip_prefix(".env.") {
        return !matches!(rest, "example" | "sample" | "template" | "dist");
    }
    let ext = Path::new(&lower).extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_default();
    matches!(ext.as_str(), "pem" | "key" | "p12" | "pfx")
}

/// Audio files larger than this are not played.
pub const MAX_AUDIO_BYTES: u64 = 512 * 1024 * 1024;

/// Whether a file name has an audio extension we can play.
pub fn is_audio(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "m4a" | "aac" | "mp4"
    )
}

/// Reads a whole file (opened read-only), refusing files larger than `max`.
pub fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    File::open(path)?.take(max + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max {
        return Err(io::Error::other(format!(
            "file is larger than {}",
            human_size(max)
        )));
    }
    Ok(buf)
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = bytes as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit < UNITS.len() - 1 {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

pub fn human_age(t: Option<SystemTime>) -> String {
    let Some(t) = t else { return "unknown".into() };
    let Ok(age) = SystemTime::now().duration_since(t) else {
        return "in the future".into();
    };
    let s = age.as_secs();
    match s {
        0..60 => format!("{s}s ago"),
        60..3600 => format!("{}m ago", s / 60),
        3600..86400 => format!("{}h ago", s / 3600),
        86400..2_592_000 => format!("{}d ago", s / 86400),
        2_592_000..31_536_000 => format!("{} months ago", s / 2_592_000),
        _ => format!("{:.1} years ago", s as f64 / 31_536_000.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An excluded folder can't be listed, nor can any folder in it; the
    /// folders round it can.
    #[test]
    fn excluded_folders_are_not_read() {
        let root = std::env::temp_dir().join(format!("fv3d-excluded-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("secret/inner")).unwrap();
        fs::create_dir_all(root.join("secrets")).unwrap();
        set_excluded(vec![root.join("secret")]);
        let list = |p: &str| list_dir(&root.join(p), false, &HashSet::new());
        for p in ["secret", "secret/inner"] {
            assert_eq!(list(p).unwrap_err().to_string(), EXCLUDED_ERROR);
        }
        assert_eq!(list("").unwrap().len(), 2);
        assert!(list("secrets").is_ok(), "only a like name");
        set_excluded(Vec::new());
        assert!(list("secret").is_ok());
        let _ = fs::remove_dir_all(&root);
    }
}

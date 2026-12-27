//! The config file: `config.toml` in the operating system's usual place
//! for an application's settings. It is the only file this program ever
//! writes, and only when a setting is changed.
//!
//! * Windows: `%APPDATA%\museum-file-explorer\config.toml`
//! * macOS: `~/Library/Application Support/museum-file-explorer/config.toml`
//! * Linux and others: `$XDG_CONFIG_HOME/museum-file-explorer/config.toml`,
//!   or `~/.config/museum-file-explorer/config.toml` if that isn't set.

use std::fs;
use std::path::PathBuf;

use bevy::prelude::*;

const APP_DIR: &str = "museum-file-explorer";
const FILE_NAME: &str = "config.toml";
const SHOW_HIDDEN: &str = "show_hidden";
const EXCLUDE: &str = "exclude";
const MOUSE_SENSITIVITY: &str = "mouse_sensitivity";
const FOV: &str = "fov";
const VSYNC: &str = "vsync";

const DEFAULT_MOUSE_SENSITIVITY: f32 = 1.0;
const DEFAULT_FOV: f32 = 75.0;
/// The widest and narrowest views that are still usable, in degrees.
const FOV_RANGE: std::ops::RangeInclusive<f32> = 30.0..=120.0;

#[derive(Resource)]
pub struct Config {
    /// Where the file is, or would be. `None` if the system doesn't say
    /// (no home directory, say): settings then last until exit.
    pub path: Option<PathBuf>,
    /// Whether hidden files and folders are shown.
    pub show_hidden: bool,
    /// Folders that are not to be read: `exclude` in the file, a list of
    /// paths, of which one that starts with `~` is in the home directory.
    /// Their doorways are shut by locked doors, as are those of folders
    /// that may not be read.
    pub exclude: Vec<PathBuf>,
    /// How fast the mouse turns the view, as a multiple of the usual.
    pub mouse_sensitivity: f32,
    /// The vertical field of view, in degrees.
    pub fov: f32,
    /// Whether frames wait for the display's refresh.
    pub vsync: bool,
    /// What the file says, for the help: as last read or written, or what
    /// it would say if there isn't one yet.
    pub contents: String,
    /// Whether the file exists.
    pub saved: bool,
    /// What went wrong reading or writing it, if anything did.
    pub error: Option<String>,
    /// The settings in the file whose values can't be used, and so are
    /// ignored: the key of each, and what it should have been.
    pub invalid: Vec<(&'static str, String)>,
}

/// The folder for this program's settings.
fn dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")?
    } else if cfg!(target_os = "macos") {
        std::env::home_dir()?.join("Library").join("Application Support")
    } else {
        // The XDG specification has relative paths ignored.
        match var("XDG_CONFIG_HOME").filter(|p| p.is_absolute()) {
            Some(p) => p,
            None => std::env::home_dir()?.join(".config"),
        }
    };
    Some(base.join(APP_DIR))
}

/// A number, written with or without a decimal point.
fn number(value: &toml::Value) -> Option<f32> {
    match value {
        toml::Value::Float(f) => Some(*f as f32),
        toml::Value::Integer(i) => Some(*i as f32),
        _ => None,
    }
}

/// The paths of an `exclude` list, if it is one. Each is given as it is
/// written and, where that differs, as it is with its symlinks followed,
/// since rooms go by the paths walked to them.
fn excluded_paths(value: &toml::Value) -> Option<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for item in value.as_array()? {
        let text = item.as_str()?;
        let path = match text.strip_prefix('~') {
            Some(rest) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                let rest = rest.trim_start_matches(['/', '\\']);
                std::env::home_dir().map_or_else(|| PathBuf::from(text), |home| home.join(rest))
            }
            _ => PathBuf::from(text),
        };
        // An empty or relative path would exclude nothing sensible.
        if !path.is_absolute() {
            continue;
        }
        // No trailing separator, and so on.
        let path: PathBuf = path.components().collect();
        if let Ok(real) = path.canonicalize()
            && real != path
        {
            paths.push(real);
        }
        paths.push(path);
    }
    Some(paths)
}

impl Config {
    /// Reads the file, if there is one; otherwise the defaults.
    pub fn load() -> Self {
        Self::load_from(dir().map(|d| d.join(FILE_NAME)))
    }

    fn load_from(path: Option<PathBuf>) -> Self {
        let mut config = Config {
            path,
            show_hidden: false,
            exclude: Vec::new(),
            mouse_sensitivity: DEFAULT_MOUSE_SENSITIVITY,
            fov: DEFAULT_FOV,
            vsync: true,
            contents: String::new(),
            saved: false,
            error: None,
            invalid: Vec::new(),
        };
        let read = config.path.as_ref().map(fs::read_to_string);
        match read {
            Some(Ok(text)) => {
                config.saved = true;
                match text.parse::<toml::Table>() {
                    Ok(table) => {
                        match table.get(SHOW_HIDDEN) {
                            Some(toml::Value::Boolean(on)) => config.show_hidden = *on,
                            Some(_) => config.invalid.push((SHOW_HIDDEN, format!("{SHOW_HIDDEN} must be true or false"))),
                            None => {}
                        }
                        match table.get(EXCLUDE).map(excluded_paths) {
                            Some(Some(paths)) => config.exclude = paths,
                            Some(None) => config.invalid.push((EXCLUDE, format!("{EXCLUDE} must be a list of paths"))),
                            None => {}
                        }
                        match table.get(MOUSE_SENSITIVITY).map(number) {
                            Some(Some(n)) if n.is_finite() && n > 0.0 => config.mouse_sensitivity = n,
                            Some(_) => config
                                .invalid
                                .push((MOUSE_SENSITIVITY, format!("{MOUSE_SENSITIVITY} must be a number above 0"))),
                            None => {}
                        }
                        match table.get(FOV).map(number) {
                            Some(Some(n)) if FOV_RANGE.contains(&n) => config.fov = n,
                            Some(_) => config.invalid.push((
                                FOV,
                                format!("{FOV} must be from {} to {} (degrees)", FOV_RANGE.start(), FOV_RANGE.end()),
                            )),
                            None => {}
                        }
                        match table.get(VSYNC) {
                            Some(toml::Value::Boolean(on)) => config.vsync = *on,
                            Some(_) => config.invalid.push((VSYNC, format!("{VSYNC} must be true or false"))),
                            None => {}
                        }
                    }
                    Err(e) => config.error = Some(e.message().to_string()),
                }
                config.contents = text;
            }
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => {
                config.error = Some(e.to_string());
            }
            _ => {}
        }
        if !config.saved {
            config.contents = config.table().to_string();
        }
        config
    }

    /// The settings as a table: those of the file, whatever else it holds,
    /// with ours set to what they are now.
    fn table(&self) -> toml::Table {
        let mut table = if self.saved {
            self.contents.parse::<toml::Table>().unwrap_or_default()
        } else {
            toml::Table::new()
        };
        table.insert(SHOW_HIDDEN.into(), toml::Value::Boolean(self.show_hidden));
        // Only so that it is there to be seen and filled in.
        table.entry(EXCLUDE).or_insert_with(|| toml::Value::Array(Vec::new()));
        table
            .entry(MOUSE_SENSITIVITY)
            .or_insert(toml::Value::Float(DEFAULT_MOUSE_SENSITIVITY.into()));
        table.entry(FOV).or_insert(toml::Value::Integer(DEFAULT_FOV as i64));
        table.entry(VSYNC).or_insert(toml::Value::Boolean(true));
        table
    }

    /// The lines of `contents`, each with whether it is of a setting whose
    /// value can't be used.
    pub fn marked_lines(&self) -> Vec<(&str, bool)> {
        // A value may run over several lines: it lasts until the next key.
        let mut bad = false;
        // Keys below a `[table]` heading are not ours.
        let mut in_table = false;
        self.contents
            .lines()
            .map(|line| {
                let text = line.trim();
                let heading = text.trim_start_matches('[').trim_end_matches(']').trim();
                if text.starts_with('[')
                    && text.ends_with(']')
                    && !heading.is_empty()
                    && heading.chars().all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c))
                {
                    in_table = true;
                    bad = false;
                } else if let Some((key, _)) = text.split_once('=')
                    && let key = key.trim()
                    && !key.is_empty()
                    && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
                {
                    bad = !in_table && self.invalid.iter().any(|(k, _)| *k == key);
                }
                (line, bad && !text.is_empty() && !text.starts_with('#'))
            })
            .collect()
    }

    /// Changes whether hidden files are shown, and writes the file.
    pub fn set_show_hidden(&mut self, on: bool) {
        self.show_hidden = on;
        let text = self.table().to_string();
        let Some(path) = &self.path else {
            self.contents = text;
            return;
        };
        let written = path
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(path, &text));
        match written {
            Ok(()) => {
                self.saved = true;
                self.error = None;
                self.contents = text;
                // Whatever the file said of it, it now says this.
                self.invalid.retain(|(key, _)| *key != SHOW_HIDDEN);
            }
            Err(e) => {
                self.error = Some(format!("not saved: {e}"));
                if !self.saved {
                    self.contents = text;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setting that is changed is there the next time, and whatever else
    /// the file holds is kept.
    #[test]
    fn settings_are_kept() {
        let dir = std::env::temp_dir().join(format!("fv3d-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("nested").join(FILE_NAME);

        let mut config = Config::load_from(Some(path.clone()));
        assert!(!config.show_hidden && !config.saved && config.error.is_none());
        assert_eq!(
            config.contents.trim(),
            "exclude = []\nfov = 75\nmouse_sensitivity = 1.0\nshow_hidden = false\nvsync = true"
        );
        assert!(config.mouse_sensitivity == 1.0 && config.fov == 75.0 && config.vsync);
        assert!(!path.exists(), "nothing is written until a setting changes");

        config.set_show_hidden(true);
        assert!(config.saved && config.error.is_none());
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            "exclude = []\nfov = 75\nmouse_sensitivity = 1.0\nshow_hidden = true\nvsync = true"
        );
        assert!(Config::load_from(Some(path.clone())).show_hidden);

        fs::write(&path, "other = 3\nshow_hidden = true\nexclude = [\"/a/b/\", \"~/c\", \"rel\"]\n").unwrap();
        let mut config = Config::load_from(Some(path.clone()));
        config.set_show_hidden(false);
        let again = Config::load_from(Some(path.clone()));
        assert!(!again.show_hidden);
        assert!(again.contents.contains("other = 3"));
        let mut want = vec![PathBuf::from("/a/b")];
        want.extend(std::env::home_dir().map(|h| h.join("c")));
        assert_eq!(again.exclude, want);

        fs::write(&path, "show_hidden = \"yes\"\n").unwrap();
        let bad = Config::load_from(Some(path.clone()));
        assert!(!bad.show_hidden && bad.invalid.len() == 1 && bad.error.is_none());
        fs::write(&path, "exclude = \"/a\"\n").unwrap();
        let bad = Config::load_from(Some(path.clone()));
        assert!(bad.exclude.is_empty() && bad.invalid.len() == 1);

        fs::write(&path, "mouse_sensitivity = 2\nfov = 90.5\nvsync = false\n").unwrap();
        let set = Config::load_from(Some(path.clone()));
        assert!(set.mouse_sensitivity == 2.0 && set.fov == 90.5 && !set.vsync);
        assert!(set.error.is_none() && set.invalid.is_empty());
        for wrong in ["mouse_sensitivity = 0", "mouse_sensitivity = \"fast\"", "fov = 500", "fov = true", "vsync = 1"] {
            fs::write(&path, wrong).unwrap();
            let bad = Config::load_from(Some(path.clone()));
            assert!(bad.invalid.len() == 1, "{wrong}");
            assert!(bad.mouse_sensitivity == 1.0 && bad.fov == 75.0 && bad.vsync, "{wrong}");
        }

        // Each wrong value is marked, to its end, and nothing else is.
        let text = "# fov = 500\nfov = 500\nvsync = true\nexclude = [\n  3,\n]\nshow_hidden = 1\n\n[other]\nfov = 500\n";
        fs::write(&path, text).unwrap();
        let mut bad = Config::load_from(Some(path));
        assert_eq!(bad.invalid.len(), 3);
        let marks: Vec<bool> = bad.marked_lines().iter().map(|(_, bad)| *bad).collect();
        assert_eq!(marks, [false, true, false, true, true, true, true, false, false, false]);
        // Toggling it sets it right.
        bad.set_show_hidden(true);
        assert_eq!(bad.invalid.len(), 2);
        assert!(bad.marked_lines().iter().all(|(line, bad)| !bad || !line.starts_with(SHOW_HIDDEN)));
        let _ = fs::remove_dir_all(&dir);
    }
}

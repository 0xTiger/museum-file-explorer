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

#[derive(Resource)]
pub struct Config {
    /// Where the file is, or would be. `None` if the system doesn't say
    /// (no home directory, say): settings then last until exit.
    pub path: Option<PathBuf>,
    /// Whether hidden files and folders are shown.
    pub show_hidden: bool,
    /// What the file says, for the help: as last read or written, or what
    /// it would say if there isn't one yet.
    pub contents: String,
    /// Whether the file exists.
    pub saved: bool,
    /// What went wrong reading or writing it, if anything did.
    pub error: Option<String>,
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

impl Config {
    /// Reads the file, if there is one; otherwise the defaults.
    pub fn load() -> Self {
        Self::load_from(dir().map(|d| d.join(FILE_NAME)))
    }

    fn load_from(path: Option<PathBuf>) -> Self {
        let mut config = Config {
            path,
            show_hidden: false,
            contents: String::new(),
            saved: false,
            error: None,
        };
        let read = config.path.as_ref().map(fs::read_to_string);
        match read {
            Some(Ok(text)) => {
                config.saved = true;
                match text.parse::<toml::Table>() {
                    Ok(table) => match table.get(SHOW_HIDDEN) {
                        Some(toml::Value::Boolean(on)) => config.show_hidden = *on,
                        Some(_) => config.error = Some(format!("{SHOW_HIDDEN} must be true or false")),
                        None => {}
                    },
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
        table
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
        assert_eq!(config.contents.trim(), "show_hidden = false");
        assert!(!path.exists(), "nothing is written until a setting changes");

        config.set_show_hidden(true);
        assert!(config.saved && config.error.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap().trim(), "show_hidden = true");
        assert!(Config::load_from(Some(path.clone())).show_hidden);

        fs::write(&path, "other = 3\nshow_hidden = true\n").unwrap();
        let mut config = Config::load_from(Some(path.clone()));
        config.set_show_hidden(false);
        let again = Config::load_from(Some(path.clone()));
        assert!(!again.show_hidden);
        assert!(again.contents.contains("other = 3"));

        fs::write(&path, "show_hidden = \"yes\"\n").unwrap();
        let bad = Config::load_from(Some(path));
        assert!(!bad.show_hidden && bad.error.is_some());
        let _ = fs::remove_dir_all(&dir);
    }
}

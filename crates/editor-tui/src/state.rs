//! State kept between runs: recently opened files per folder, in a small JSON file under the
//! OS state folder. Read and written on background threads.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

/// Recent files kept per folder.
pub const RECENT_LIMIT: usize = 100;

/// `recent.json` in the OS's per-user folder for application state.
pub fn state_file() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support")
    } else {
        std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/state")))?
    };

    Some(dir.join("tvscode").join("recent.json"))
}

/// The folder for user configuration: `%APPDATA%\tvscode`, `~/Library/Application Support/tvscode`
/// or `$XDG_CONFIG_HOME/tvscode` (`~/.config/tvscode`). User themes go in its `themes` folder.
pub fn config_dir() -> Option<PathBuf> {
    let dir = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME")?).join("Library/Application Support")
    } else {
        std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?
    };

    Some(dir.join("tvscode"))
}

/// Theme files in `dir`, with the names they give (else their file names), sorted by name.
pub fn list_themes(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut themes: Vec<(String, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .map(|path| {
            let name = fs::read_to_string(&path)
                .ok()
                .and_then(|s| editor_core::jsonc::parse(&s).ok())
                .and_then(|v| v["name"].as_str().map(String::from))
                .or_else(|| path.file_stem().map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_default();

            (name, path)
        })
        .collect();

    themes.sort_by_key(|(name, _)| name.to_lowercase());

    themes
}

/// Reads a VS Code colour theme file and the files it includes, relative to it.
pub fn load_theme(path: &Path) -> Result<editor_core::theme::Theme, String> {
    let src = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;

    let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();

    editor_core::theme::Theme::parse(&src, &|include| fs::read_to_string(dir.join(include)).ok())
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// The key for a window: its folder, or "" without one.
pub fn key(folder: Option<&Path>) -> String {
    folder
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn read(file: &Path) -> Map<String, Value> {
    fs::read_to_string(file)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| match v {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

/// The recent files saved for `key`, most recent first. Missing or broken files give none.
pub fn load_recent(file: &Path, key: &str) -> Vec<PathBuf> {
    read(file)
        .get(key)
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(Value::as_str)
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// Saves the recent files for `key`, keeping other folders' lists.
pub fn save_recent(file: &Path, key: &str, recent: &[PathBuf]) -> io::Result<()> {
    let list = recent
        .iter()
        .take(RECENT_LIMIT)
        .map(|p| Value::String(p.to_string_lossy().into_owned()))
        .collect();

    save_entry(file, key, Value::Array(list))
}

/// The value kept for `key` in a state file.
pub fn load_entry(file: &Path, key: &str) -> Option<Value> {
    read(file).remove(key)
}

/// Keeps `value` for `key` in a state file, with the other keys. Writes a temporary file and
/// renames it, so a crash never leaves half a file.
pub fn save_entry(file: &Path, key: &str, value: Value) -> io::Result<()> {
    let mut map = read(file);

    map.insert(key.to_string(), value);

    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }

    let tmp = file.with_extension("json.tmp");

    fs::write(
        &tmp,
        serde_json::to_string_pretty(&Value::Object(map)).map_err(io::Error::other)?,
    )?;

    fs::rename(&tmp, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_per_folder() {
        let file = std::env::temp_dir().join("tvscode-state-test/recent.json");

        let _ = fs::remove_file(&file);

        assert!(load_recent(&file, "a").is_empty());

        save_recent(&file, "a", &[PathBuf::from("/x/1"), PathBuf::from("/x/2")]).unwrap();

        save_recent(&file, "b", &[PathBuf::from("/y")]).unwrap();

        assert_eq!(
            load_recent(&file, "a"),
            [PathBuf::from("/x/1"), PathBuf::from("/x/2")]
        );

        assert_eq!(load_recent(&file, "b"), [PathBuf::from("/y")]);

        fs::write(&file, "not json").unwrap();

        assert!(load_recent(&file, "a").is_empty());

        let _ = fs::remove_file(&file);
    }
}

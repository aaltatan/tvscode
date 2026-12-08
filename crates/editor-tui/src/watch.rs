//! Notices files and folders changing on disk by polling their modified time and size on a
//! background thread. Cheap for the open files and expanded folders it is given.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, SystemTime};

/// Modified time and size, or `None` when the path does not exist.
pub type Stamp = Option<(SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let meta = std::fs::metadata(path).ok()?;

    Some((meta.modified().ok()?, meta.len()))
}

/// Starts the poller. Send it the full list of paths to watch whenever it changes. `changed`
/// receives each path whose stamp differs from the last poll (and every path on first sight).
pub fn spawn(
    interval: Duration,
    changed: impl Fn(Vec<(PathBuf, Stamp)>) + Send + 'static,
) -> Sender<Vec<PathBuf>> {
    let (tx, rx) = mpsc::channel::<Vec<PathBuf>>();

    thread::spawn(move || {
        let mut paths: Vec<PathBuf> = Vec::new();

        let mut seen: HashMap<PathBuf, Stamp> = HashMap::new();

        loop {
            match rx.recv_timeout(interval) {
                Ok(list) => {
                    // Only the newest list matters.
                    paths = rx.try_iter().last().unwrap_or(list);

                    seen.retain(|p, _| paths.contains(p));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }

            let mut changes = Vec::new();

            for path in &paths {
                let now = stamp(path);

                if seen.get(path) != Some(&now) {
                    seen.insert(path.clone(), now);

                    changes.push((path.clone(), now));
                }
            }

            if !changes.is_empty() {
                changed(changes);
            }
        }
    });

    tx
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn reports_new_paths_and_changes() {
        let path = std::env::temp_dir().join("tvscode-watch-test.txt");

        fs::write(&path, "a").unwrap();

        let (tx, rx) = mpsc::channel();

        let watcher = spawn(Duration::from_millis(10), move |c| {
            let _ = tx.send(c);
        });

        watcher.send(vec![path.clone()]).unwrap();

        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        assert_eq!(first, [(path.clone(), stamp(&path))]);

        // The size changes even where the clock is coarse.
        fs::write(&path, "abc").unwrap();

        let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();

        assert_eq!(second[0].1.map(|(_, len)| len), Some(3));

        let _ = fs::remove_file(&path);
    }
}

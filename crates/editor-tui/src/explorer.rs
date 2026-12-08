//! The file explorer: a lazily listed tree of the open folder. Listings and the project scan run
//! on background threads; this model only keeps their results and the visible rows.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use ignore::WalkBuilder;
use ignore::overrides::Override;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Child {
    pub name: String,
    pub is_dir: bool,
    /// Matched by a `.gitignore` (or `.ignore`): shown dimmed, as in VS Code.
    pub ignored: bool,
}

/// Lists a folder: folders first, then files, each by name ignoring case. `excludes` (from
/// `files.exclude`) are left out.
pub fn list_dir(dir: &Path, excludes: &Override) -> io::Result<Vec<Child>> {
    let kept: HashSet<PathBuf> = walker(dir, excludes)
        .max_depth(Some(1))
        .build()
        .filter_map(Result::ok)
        .map(|e| e.into_path())
        .collect();

    let mut children = Vec::new();

    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;

        let name = entry.file_name().to_string_lossy().into_owned();

        // Follows symlinks, so a link to a folder lists as a folder.
        let is_dir = std::fs::metadata(entry.path()).is_ok_and(|m| m.is_dir());

        if excludes.matched(entry.path(), is_dir).is_ignore() {
            continue;
        }

        children.push(Child {
            ignored: !kept.contains(&entry.path()),
            name,
            is_dir,
        });
    }

    children.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    Ok(children)
}

/// Every file under `root` that `.gitignore` and `files.exclude` do not hide. For quick open.
pub fn scan(root: &Path, excludes: &Override) -> Vec<PathBuf> {
    walker(root, excludes)
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
        .map(|e| e.into_path())
        .collect()
}

/// A walk that honours ignore files but, like VS Code, still shows hidden (dot) files.
fn walker(dir: &Path, excludes: &Override) -> WalkBuilder {
    let mut builder = WalkBuilder::new(dir);

    builder.hidden(false).overrides(excludes.clone());

    builder
}

/// One row of the tree, as shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub is_dir: bool,
    pub ignored: bool,
    pub expanded: bool,
}

/// A row as stored: indices into the listings, so rebuilding a huge folder allocates nothing.
#[derive(Clone, Copy, Debug)]
struct Slot {
    /// Index into `Explorer::dirs`.
    dir: u32,
    /// Index into that folder's listing.
    child: u32,
    depth: u32,
    expanded: bool,
}

#[derive(Debug, Default)]
pub struct Explorer {
    pub root: Option<PathBuf>,
    listings: HashMap<PathBuf, Vec<Child>>,
    expanded: HashSet<PathBuf>,
    /// The folders the rows are in, root first.
    dirs: Vec<PathBuf>,
    /// The visible tree, flattened.
    rows: Vec<Slot>,
    pub cursor: usize,
    pub top: usize,
    /// Rows on screen, set when drawn, for paging.
    pub height: usize,
}

impl Explorer {
    pub fn new(root: Option<PathBuf>) -> Self {
        Self {
            root,
            ..Self::default()
        }
    }

    /// Folders whose listings are shown: the root and every expanded folder.
    pub fn shown_dirs(&self) -> Vec<PathBuf> {
        self.root
            .iter()
            .cloned()
            .chain(self.expanded.iter().cloned())
            .collect()
    }

    /// Stores a folder's listing. A folder that cannot be read lists as empty.
    pub fn listed(&mut self, dir: PathBuf, children: io::Result<Vec<Child>>) {
        match children {
            Ok(children) => {
                self.listings.insert(dir, children);
            }
            Err(_) => {
                self.listings.remove(&dir);

                self.expanded.remove(&dir);
            }
        }

        self.rebuild();
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn row(&self, i: usize) -> Option<Row> {
        let slot = self.rows.get(i)?;

        let dir = &self.dirs[slot.dir as usize];

        let child = self.listings.get(dir)?.get(slot.child as usize)?;

        Some(Row {
            path: dir.join(&child.name),
            name: child.name.clone(),
            depth: slot.depth as usize,
            is_dir: child.is_dir,
            ignored: child.ignored,
            expanded: slot.expanded,
        })
    }

    pub fn selected(&self) -> Option<Row> {
        self.row(self.cursor)
    }

    /// The folder new files go in: the selected folder, or the selected file's folder.
    pub fn target_dir(&self) -> Option<PathBuf> {
        match self.selected() {
            Some(row) if row.is_dir => Some(row.path),
            Some(row) => row.path.parent().map(Path::to_path_buf),
            None => self.root.clone(),
        }
    }

    /// Expands the selected folder. Returns it when its listing must be read.
    pub fn expand(&mut self) -> Option<PathBuf> {
        let row = self.selected().filter(|r| r.is_dir && !r.expanded)?;

        self.expanded.insert(row.path.clone());

        self.rebuild();

        (!self.listings.contains_key(&row.path)).then_some(row.path)
    }

    /// `list.collapse`: collapses the selected folder, or moves to the parent folder.
    pub fn collapse(&mut self) {
        let Some(row) = self.selected() else {
            return;
        };

        if row.is_dir && row.expanded {
            self.expanded.remove(&row.path);

            self.rebuild();
        } else if let Some(parent) = row.path.parent() {
            self.select_path(parent);
        }
    }

    pub fn collapse_all(&mut self) {
        self.expanded.clear();

        self.rebuild();
    }

    /// Moves the selection by `by` rows, clamped to the tree.
    pub fn move_by(&mut self, by: isize) {
        let last = self.rows.len().saturating_sub(1) as isize;

        self.cursor = (self.cursor as isize + by).clamp(0, last) as usize;
    }

    /// Selects the row of `path`, when it is shown.
    pub fn select_path(&mut self, path: &Path) {
        if let Some(i) = self.find(path) {
            self.cursor = i;
        }
    }

    fn find(&self, path: &Path) -> Option<usize> {
        let (parent, name) = (path.parent()?, path.file_name()?.to_str()?);

        let dir = self.dirs.iter().position(|d| d == parent)? as u32;

        let children = self.listings.get(parent)?;

        self.rows.iter().position(|s| {
            s.dir == dir
                && children
                    .get(s.child as usize)
                    .is_some_and(|c| c.name == name)
        })
    }

    /// Rebuilds the rows from the listings, keeping the selection on the same path.
    fn rebuild(&mut self) {
        let selected = self.selected().map(|r| r.path);

        let mut dirs = Vec::new();

        let mut rows = Vec::new();

        if let Some(root) = &self.root {
            push_rows(
                &self.listings,
                &self.expanded,
                root.clone(),
                0,
                &mut dirs,
                &mut rows,
            );
        }

        self.dirs = dirs;

        self.rows = rows;

        match selected.and_then(|path| self.find(&path)) {
            Some(i) => self.cursor = i,
            None => self.move_by(0),
        }
    }
}

fn push_rows(
    listings: &HashMap<PathBuf, Vec<Child>>,
    expanded: &HashSet<PathBuf>,
    dir: PathBuf,
    depth: u32,
    dirs: &mut Vec<PathBuf>,
    rows: &mut Vec<Slot>,
) {
    let Some(children) = listings.get(&dir) else {
        return;
    };

    let d = dirs.len();

    dirs.push(dir);

    for (i, child) in children.iter().enumerate() {
        // Only folders need their path, and only while some folder is expanded.
        let open = (child.is_dir && !expanded.is_empty())
            .then(|| dirs[d].join(&child.name))
            .filter(|p| expanded.contains(p));

        rows.push(Slot {
            dir: d as u32,
            child: i as u32,
            depth,
            expanded: open.is_some(),
        });

        if let Some(path) = open {
            push_rows(listings, expanded, path, depth + 1, dirs, rows);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn default_excludes(root: &Path) -> Override {
        crate::config::excludes(
            root,
            &editor_core::settings::Settings::default().files_exclude(),
        )
    }

    /// A temporary folder that is a git repository with a `.gitignore`.
    fn project(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("tvscode-explorer-{name}"));

        let _ = fs::remove_dir_all(&root);

        fs::create_dir_all(root.join(".git")).unwrap();

        fs::create_dir_all(root.join("src/deep")).unwrap();

        fs::create_dir_all(root.join("target")).unwrap();

        fs::write(root.join(".gitignore"), "target/\n*.log\n").unwrap();

        fs::write(root.join("b.txt"), "").unwrap();

        fs::write(root.join("A.txt"), "").unwrap();

        fs::write(root.join("debug.log"), "").unwrap();

        fs::write(root.join("src/main.rs"), "").unwrap();

        fs::write(root.join("src/deep/x.rs"), "").unwrap();

        fs::write(root.join("target/out"), "").unwrap();

        root
    }

    #[test]
    fn listing_sorts_hides_excluded_and_marks_ignored() {
        let root = project("list");

        let names: Vec<(String, bool)> = list_dir(&root, &default_excludes(&root))
            .unwrap()
            .into_iter()
            .map(|c| (c.name, c.ignored))
            .collect();

        let expected = [
            ("src", false),
            ("target", true),
            (".gitignore", false),
            ("A.txt", false),
            ("b.txt", false),
            ("debug.log", true),
        ];

        assert_eq!(
            names,
            expected.map(|(n, i)| (n.to_string(), i)),
            "folders first, .git hidden, ignored marked"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn scan_respects_gitignore() {
        let root = project("scan");

        let mut files: Vec<String> = scan(&root, &default_excludes(&root))
            .iter()
            .filter_map(|p| p.strip_prefix(&root).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .collect();

        files.sort();

        assert_eq!(
            files,
            [
                ".gitignore",
                "A.txt",
                "b.txt",
                "src/deep/x.rs",
                "src/main.rs"
            ]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tree_expands_lazily_and_collapses() {
        let root = project("tree");

        let mut explorer = Explorer::new(Some(root.clone()));

        explorer.listed(root.clone(), list_dir(&root, &default_excludes(&root)));

        assert_eq!(explorer.len(), 6);

        // `src` is selected; expanding asks for its listing once.
        assert_eq!(explorer.expand(), Some(root.join("src")));

        explorer.listed(
            root.join("src"),
            list_dir(&root.join("src"), &default_excludes(&root)),
        );

        let names: Vec<String> = (0..3)
            .filter_map(|i| explorer.row(i))
            .map(|r| r.name)
            .collect();

        assert_eq!(names, ["src", "deep", "main.rs"]);

        assert_eq!(explorer.row(1).map(|r| r.depth), Some(1));

        // Left on a child goes to its parent, then collapses it.
        explorer.move_by(2);

        explorer.collapse();

        assert_eq!(explorer.cursor, 0);

        explorer.collapse();

        assert_eq!(explorer.len(), 6);

        // Expanding again needs no new listing.
        assert_eq!(explorer.expand(), None);

        assert_eq!(explorer.target_dir(), Some(root.join("src")));

        let _ = fs::remove_dir_all(&root);
    }
}

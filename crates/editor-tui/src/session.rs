//! Session restore: each folder's open editors, layout, cursors and scroll positions, saved on
//! quit and brought back on the next start. With `files.hotExit` (on by default, as in VS Code)
//! quitting keeps unsaved changes in backup files instead of asking about them, and they come
//! back as unsaved edits.

use std::io;
use std::path::{Path, PathBuf};

use editor_core::{Buffer, Range, Selection};
use serde_json::{Value, json};

use crate::app::{App, Job};
use crate::layout::{GroupId, Layout};
use crate::state;
use crate::tabs::{DocId, Group, Tab};

/// Sessions by folder, next to the recent files.
const SESSIONS: &str = "sessions.json";

/// Unsaved text kept by hot exit, one file per document.
const BACKUPS: &str = "backups";

/// A tab's view to bring back once its document has loaded: view, selection (anchor, head)
/// pairs with the primary's index, and the scroll position.
#[derive(Clone, Debug)]
pub(crate) struct ViewRestore {
    view: u64,
    ranges: Vec<(usize, usize)>,
    primary: usize,
    top: usize,
    left: usize,
}

/// What `Job::SaveSession` writes.
pub struct SessionWrite {
    file: PathBuf,
    key: String,
    session: Value,
    dir: PathBuf,
    prefix: String,
    backups: Vec<(PathBuf, Buffer)>,
}

impl SessionWrite {
    /// Writes the backups, dropping this folder's old ones, then the session.
    pub fn run(self) -> io::Result<()> {
        if let Ok(entries) = std::fs::read_dir(&self.dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with(&self.prefix)
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }

        if !self.backups.is_empty() {
            std::fs::create_dir_all(&self.dir)?;
        }

        for (path, buffer) in &self.backups {
            buffer.save(path)?;
        }

        state::save_entry(&self.file, &self.key, self.session)
    }
}

/// A stable name prefix for a folder's backups (FNV-1a of its key).
fn prefix(key: &str) -> String {
    let hash = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    });

    format!("{hash:016x}-")
}

impl App {
    fn sessions_file(&self) -> Option<PathBuf> {
        Some(self.state_file.as_ref()?.with_file_name(SESSIONS))
    }

    fn session_key(&self) -> String {
        state::key(self.explorer.root.as_deref())
    }

    /// Quits once the session is saved. `keep_unsaved` (hot exit) also backs up unsaved
    /// documents; otherwise their changes are dropped.
    pub(crate) fn finish_quit(&mut self, keep_unsaved: bool) {
        self.lsp_shutdown();

        let Some(file) = self.sessions_file() else {
            self.quit = true;

            return;
        };

        if self.saving_session {
            return;
        }

        let dir = file.with_file_name(BACKUPS);

        let key = self.session_key();

        let prefix = prefix(&key);

        let (session, backups) = self.snapshot(keep_unsaved, &dir, &prefix);

        self.saving_session = true;

        self.status = "Saving the session…".into();

        self.job(Job::SaveSession(SessionWrite {
            file,
            key,
            session,
            dir,
            prefix,
            backups,
        }));
    }

    pub(crate) fn session_saved(&mut self, result: io::Result<()>) {
        self.saving_session = false;

        match result {
            Ok(()) => self.quit = true,
            // Unsaved changes may not be backed up: ask about them instead of losing them.
            Err(e) => {
                self.status = format!("Could not save the session: {e}");

                self.request_quit_asking();
            }
        }
    }

    /// The session as JSON, and the backups to write with it.
    fn snapshot(
        &mut self,
        keep_unsaved: bool,
        dir: &Path,
        prefix: &str,
    ) -> (Value, Vec<(PathBuf, Buffer)>) {
        let mut docs = Vec::new();

        let mut backups = Vec::new();

        let mut kept: Vec<DocId> = Vec::new();

        for (&id, d) in &self.docs {
            let dirty = d.editor.is_dirty();

            // Untitled documents come back only with their text.
            if d.path.is_none() && !(keep_unsaved && dirty) {
                continue;
            }

            let backup = (keep_unsaved && dirty).then(|| dir.join(format!("{prefix}{id}.txt")));

            if let Some(path) = &backup {
                backups.push((path.clone(), d.editor.buffer().clone()));
            }

            docs.push(json!({
                "id": id,
                "path": d.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
                "backup": backup.map(|p| p.to_string_lossy().into_owned()),
            }));

            kept.push(id);
        }

        let mut groups = Vec::new();

        for g in &self.groups {
            let mut tabs = Vec::new();

            for tab in g.tabs.iter().filter(|t| kept.contains(&t.doc)) {
                let Some(d) = self.docs.get_mut(&tab.doc) else {
                    continue;
                };

                let editor = &mut d.editor;

                editor.activate_view(tab.view);

                let selection = editor.selection();

                let ranges: Vec<[usize; 2]> = selection
                    .ranges()
                    .iter()
                    .map(|r| [r.anchor, r.head])
                    .collect();

                tabs.push(json!({
                    "doc": tab.doc,
                    "pinned": tab.pinned,
                    "preview": tab.preview,
                    "selection": ranges,
                    "primary": selection.primary_index(),
                    "top": editor.view.top,
                    "left": editor.view.left,
                }));
            }

            // The active tab, counted among the tabs kept.
            let active = g
                .tabs
                .iter()
                .take(g.active)
                .filter(|t| kept.contains(&t.doc))
                .count();

            groups.push(json!({ "id": g.id, "active": active, "tabs": tabs }));
        }

        let session = json!({
            "docs": docs,
            "groups": groups,
            "layout": self.layout.to_json(),
            "activeGroup": self.active_group,
            "sidebar": self.sidebar_visible,
        });

        (session, backups)
    }

    /// Brings back this folder's session, read now so the first frame shows it. Returns whether
    /// any editor came back.
    pub fn restore_session_now(&mut self) -> bool {
        let Some(file) = self.sessions_file() else {
            return false;
        };

        let Some(session) = state::load_entry(&file, &self.session_key()) else {
            return false;
        };

        self.restore(&session)
    }

    fn restore(&mut self, session: &Value) -> bool {
        let list = |key: &str| session.get(key).and_then(Value::as_array).cloned();

        let (Some(docs), Some(groups)) = (list("docs"), list("groups")) else {
            return false;
        };

        // Old document IDs to new ones.
        let mut ids: Vec<(u64, DocId)> = Vec::new();

        for entry in &docs {
            let Some(old) = entry.get("id").and_then(Value::as_u64) else {
                continue;
            };

            let path = entry.get("path").and_then(Value::as_str).map(PathBuf::from);

            let backup = entry
                .get("backup")
                .and_then(Value::as_str)
                .map(PathBuf::from);

            // A file already open (from the command line) keeps its document.
            let existing = path.as_ref().and_then(|p| {
                self.docs
                    .iter()
                    .find(|(_, d)| d.path.as_ref() == Some(p))
                    .map(|(id, _)| *id)
            });

            let id = existing.unwrap_or_else(|| self.add_doc(path.clone()));

            if let (Some(backup), Some(d)) = (backup, self.docs.get_mut(&id)) {
                d.backup = Some(backup.clone());

                // A path document loads first; an untitled one has nothing else to load.
                if path.is_none() {
                    self.job(Job::LoadBackup {
                        doc: id,
                        path: backup,
                    });
                }
            }

            ids.push((old, id));
        }

        let new_id = |old: u64| ids.iter().find(|(o, _)| *o == old).map(|(_, n)| *n);

        let mut restored: Vec<Group> = Vec::new();

        for g in &groups {
            let Some(id) = g.get("id").and_then(Value::as_u64) else {
                continue;
            };

            let Ok(id) = GroupId::try_from(id) else {
                continue;
            };

            let mut group = Group::new(id);

            for t in g
                .get("tabs")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let Some(doc) = t.get("doc").and_then(Value::as_u64).and_then(new_id) else {
                    continue;
                };

                let Some(view) = self.new_view(doc) else {
                    continue;
                };

                let mut tab = Tab::new(doc, view, t["preview"].as_bool().unwrap_or(false));

                tab.pinned = t["pinned"].as_bool().unwrap_or(false);

                let ranges = t["selection"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|r| {
                        Some((r.get(0)?.as_u64()? as usize, r.get(1)?.as_u64()? as usize))
                    })
                    .collect();

                let number = |key: &str| t[key].as_u64().unwrap_or(0) as usize;

                if let Some(d) = self.docs.get_mut(&doc) {
                    d.restore_views.push(ViewRestore {
                        view,
                        ranges,
                        primary: number("primary"),
                        top: number("top"),
                        left: number("left"),
                    });
                }

                group.tabs.push(tab);
            }

            group.active = g["active"]
                .as_u64()
                .map_or(0, |a| a as usize)
                .min(group.tabs.len().saturating_sub(1));

            restored.push(group);
        }

        let layout = session.get("layout").and_then(Layout::from_json);

        let matches = layout.as_ref().is_some_and(|l| {
            let mut a = l.groups();

            let mut b: Vec<GroupId> = restored.iter().map(|g| g.id).collect();

            a.sort_unstable();

            b.sort_unstable();

            a == b
        });

        let any_tab = restored.iter().any(|g| !g.tabs.is_empty());

        match layout {
            Some(layout) if matches && any_tab => {
                // Tabs already open (from the command line) join the first restored group.
                let open: Vec<Tab> = self.groups.iter().flat_map(|g| g.tabs.clone()).collect();

                self.groups = restored;

                if let Some(first) = self.groups.first_mut() {
                    for tab in open {
                        if first.find(tab.doc).is_none() {
                            first.tabs.push(tab);

                            first.active = first.tabs.len() - 1;
                        }
                    }
                }

                self.layout = layout;

                self.next_group = self.groups.iter().map(|g| g.id).max().unwrap_or(0) + 1;

                let active = session["activeGroup"]
                    .as_u64()
                    .and_then(|g| GroupId::try_from(g).ok());

                self.active_group = active
                    .filter(|a| self.groups.iter().any(|g| g.id == *a))
                    .unwrap_or(self.groups[0].id);
            }
            // A layout that does not fit: every tab goes into the active group.
            _ => {
                let tabs: Vec<Tab> = restored.into_iter().flat_map(|g| g.tabs).collect();

                if let Some(group) = self.active_group_mut() {
                    group.tabs.extend(tabs);
                }
            }
        }

        if let Some(sidebar) = session["sidebar"].as_bool() {
            self.sidebar_visible = sidebar && self.explorer.root.is_some();
        }

        // Untitled documents without a backup have nothing to wait for.
        let ready: Vec<DocId> = self
            .docs
            .iter()
            .filter(|(_, d)| !d.loading && d.backup.is_none())
            .map(|(id, _)| *id)
            .collect();

        for doc in ready {
            self.restore_views(doc);
        }

        any_tab
    }

    /// After a document loads: its hot-exit backup goes next, else its views come back.
    pub(crate) fn restore_after_load(&mut self, doc: DocId) {
        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        match d.backup.clone() {
            Some(path) => self.job(Job::LoadBackup { doc, path }),
            None => self.restore_views(doc),
        }
    }

    /// A backup's text replaces the document's as one undoable edit, so it shows as unsaved and
    /// undo goes back to the file.
    pub(crate) fn backup_loaded(&mut self, doc: DocId, result: io::Result<Buffer>) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        d.backup = None;

        match result {
            Ok(buffer) => {
                if let Some(change) = editor_core::change::diff(d.editor.text(), buffer.text())
                    && let Err(e) = d.editor.edit(vec![change])
                {
                    self.status = e;
                }
            }
            Err(e) => self.status = format!("Could not restore unsaved changes: {e}"),
        }

        self.restore_views(doc);
    }

    fn restore_views(&mut self, doc: DocId) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        let current = d.editor.view_id();

        for v in std::mem::take(&mut d.restore_views) {
            if !d.editor.activate_view(v.view) {
                continue;
            }

            let ranges: Vec<Range> = v.ranges.iter().map(|&(a, h)| Range::new(a, h)).collect();

            if !ranges.is_empty() {
                let primary = v.primary.min(ranges.len() - 1);

                d.editor.set_selection(Selection::new(ranges, primary));
            }

            d.editor.view.top = v.top;

            d.editor.view.left = v.left;
        }

        d.editor.activate_view(current);
    }
}

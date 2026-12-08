//! What the workbench commands do: open, save and close documents, manage tabs and groups,
//! answer the quick-input box, and act on the explorer.

use std::io;
use std::path::{Path, PathBuf};

use editor_core::theme::Theme;
use editor_core::{Buffer, Change, language};

use crate::app::{App, Doc, Focus, FsOp, Job, SideView};
use crate::layout::{Direction, GroupId};
use crate::quick_input::{Accept, QuickInput, ThemeChoice};
use crate::tabs::{DocId, Group, Tab};
use crate::watch::Stamp;

const SAVE: &str = "Save";

const DONT_SAVE: &str = "Don't Save";

const SAVE_ALL: &str = "Save All";

const CANCEL: &str = "Cancel";

/// Where a relative path typed into a prompt starts: the open folder, else the working folder.
fn resolve(base: Option<&Path>, typed: &str) -> PathBuf {
    let typed = PathBuf::from(typed.trim());

    if typed.is_absolute() {
        return typed;
    }

    match base {
        Some(base) => base.join(typed),
        None => std::path::absolute(&typed).unwrap_or(typed),
    }
}

impl App {
    fn tick(&mut self) -> u64 {
        self.clock += 1;

        self.clock
    }

    fn group_index(&self, id: GroupId) -> Option<usize> {
        self.groups.iter().position(|g| g.id == id)
    }

    fn tab_count(&self, doc: DocId) -> usize {
        self.groups
            .iter()
            .flat_map(|g| &g.tabs)
            .filter(|t| t.doc == doc)
            .count()
    }

    /// A view of `doc` for a new tab: the document's own view while no tab shows it.
    pub(crate) fn new_view(&mut self, doc: DocId) -> Option<u64> {
        let unused = self.tab_count(doc) == 0;

        let editor = &mut self.docs.get_mut(&doc)?.editor;

        Some(if unused {
            editor.view_id()
        } else {
            editor.add_view()
        })
    }

    pub(crate) fn add_doc(&mut self, path: Option<PathBuf>) -> DocId {
        let id = self.next_doc;

        self.next_doc += 1;

        let untitled = if path.is_none() {
            self.untitled_count += 1;

            self.untitled_count
        } else {
            0
        };

        if let Some(path) = &path {
            self.job(Job::Load {
                doc: id,
                path: path.clone(),
            });
        }

        self.docs.insert(id, Doc::new(path, untitled));

        id
    }

    /// Opens a file in the active group, or activates its tab there.
    pub fn open_file(&mut self, path: PathBuf, preview: bool, focus: bool) {
        let path = std::path::absolute(&path).unwrap_or(path);

        let path_for_recent = path.clone();

        let doc = match self
            .docs
            .iter()
            .find(|(_, d)| d.path.as_deref() == Some(&path))
        {
            Some((&id, _)) => id,
            None => self.add_doc(Some(path)),
        };

        self.show_doc(doc, preview);

        self.note_recent_file(path_for_recent);

        if focus {
            self.focus = Focus::Editor;
        }
    }

    /// Shows a document in the active group, in its existing tab there or a new one.
    pub(crate) fn show_doc(&mut self, doc: DocId, preview: bool) {
        let now = self.tick();

        let existing = self.active_group().and_then(|g| g.find(doc));

        if let Some(i) = existing {
            if let Some(group) = self.active_group_mut() {
                group.activate(i, now);

                if !preview {
                    group.tabs[i].preview = false;
                }
            }

            return;
        }

        let Some(view) = self.new_view(doc) else {
            return;
        };

        let replaced = self
            .active_group_mut()
            .and_then(|g| g.open(Tab::new(doc, view, preview), now));

        if let Some(old) = replaced {
            self.drop_view(old.doc, old.view);
        }
    }

    /// `workbench.action.files.newUntitledFile`.
    pub fn new_untitled(&mut self) {
        let doc = self.add_doc(None);

        self.show_doc(doc, false);

        self.focus = Focus::Editor;
    }

    /// Shows `root` in the explorer and starts listing and scanning it.
    pub fn open_folder(&mut self, root: PathBuf) {
        let root = std::path::absolute(&root).unwrap_or(root);

        self.explorer = crate::explorer::Explorer::new(Some(root.clone()));

        self.sidebar_visible = true;

        self.files = Default::default();

        self.excludes = crate::config::excludes(&root, &self.settings.files_exclude());

        self.job(Job::List(root.clone(), self.excludes.clone()));

        self.job(Job::Scan(root, self.excludes.clone()));

        self.side_view = SideView::Explorer;

        self.recent_files.clear();

        self.load_recent();

        if self.active_doc().is_none() {
            self.focus = Focus::Explorer;
        }
    }

    pub(crate) fn loaded(&mut self, doc: DocId, result: io::Result<(Buffer, Stamp)>) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        d.loading = false;

        match result {
            Ok((buffer, stamp)) => {
                if buffer.read_only() {
                    self.status = "Not valid UTF-8: opened read-only".into();
                }

                // Keeps the views of tabs opened while loading.
                d.editor.replace_buffer(buffer);

                if let Some(path) = &d.path {
                    let language = language::detect_in(path, d.editor.text());

                    d.editor.set_language(language);
                }

                d.disk = stamp;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.status = "New file".into(),
            Err(e) => {
                self.status = format!("Cannot open {}: {e}", d.name());

                // Never save over something that could not be read.
                d.path = None;
            }
        }

        // A restored session's unsaved changes and cursors come back now.
        self.restore_after_load(doc);
    }

    /// `workbench.action.files.save`.
    pub fn save_active(&mut self) {
        if let Some(doc) = self.active_doc() {
            self.save(doc);
        }
    }

    pub(crate) fn save(&mut self, doc: DocId) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        if d.loading {
            return;
        }

        if d.path.is_none() {
            self.prompt_save_as(doc);

            return;
        }

        if d.editor.buffer().read_only() {
            self.status = "Read-only: the file is not valid UTF-8".into();

            return;
        }

        if d.conflict {
            let name = d.name();

            self.quick_input = Some(QuickInput::pick(
                format!("{name} changed on disk. Overwrite it with your changes?"),
                vec!["Overwrite", CANCEL],
                Accept::Overwrite(doc),
            ));

            return;
        }

        if d.saving {
            d.save_again = true;

            return;
        }

        d.saving = true;

        self.status = "Saving…".into();

        // Edits after this point form a new version, so the saved one stays identifiable.
        d.editor.push_undo_stop();

        let job = Job::Save {
            doc,
            buffer: d.editor.buffer().clone(),
            path: d.path.clone().unwrap_or_default(),
            version: d.editor.version(),
        };

        self.job(job);
    }

    pub(crate) fn saved(&mut self, doc: DocId, version: u64, result: io::Result<Stamp>) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        d.saving = false;

        let ok = result.is_ok();

        match result {
            Ok(stamp) => {
                d.editor.mark_saved(version);

                d.disk = stamp;

                d.conflict = false;

                self.status = "Saved".into();
            }
            Err(e) => {
                self.status = format!("Save failed: {e}");

                d.close_after_save = false;

                self.closing.clear();

                self.quitting = false;
            }
        }

        if std::mem::take(&mut d.save_again) {
            self.save(doc);
        }

        if ok {
            self.lsp_saved(doc);
        }

        self.continue_closing();

        self.continue_quit();
    }

    /// `workbench.action.files.saveAs`.
    pub fn save_as_active(&mut self) {
        if let Some(doc) = self.active_doc() {
            self.prompt_save_as(doc);
        }
    }

    fn prompt_save_as(&mut self, doc: DocId) {
        let Some(d) = self.docs.get(&doc) else {
            return;
        };

        let value = match &d.path {
            Some(path) => path.to_string_lossy().into_owned(),
            None => self
                .base_dir()
                .join(d.name())
                .to_string_lossy()
                .into_owned(),
        };

        let len = value.chars().count();

        // Select the name, like VS Code's save dialog.
        let name_start = value
            .rfind(['/', '\\'])
            .map_or(0, |i| value[..=i].chars().count());

        self.quick_input = Some(QuickInput::text(
            "Save As".into(),
            &value,
            (name_start, len),
            Accept::SaveAs(doc),
        ));
    }

    /// The open folder, else the working folder.
    fn base_dir(&self) -> PathBuf {
        self.explorer
            .root
            .clone()
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default()
    }

    fn save_to(&mut self, doc: DocId, path: PathBuf) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        let language = language::detect_in(&path, d.editor.text());

        d.editor.set_language(language);

        d.path = Some(path);

        d.conflict = false;

        // Treat the content as a new file.
        d.disk = None;

        self.save(doc);
    }

    /// `workbench.action.files.saveAll`.
    pub fn save_all(&mut self) {
        let dirty: Vec<DocId> = self
            .docs
            .iter()
            .filter(|(_, d)| d.editor.is_dirty() && d.path.is_some())
            .map(|(&id, _)| id)
            .collect();

        for doc in dirty {
            self.save(doc);
        }
    }

    pub(crate) fn reloaded(
        &mut self,
        doc: DocId,
        version: u64,
        result: io::Result<(Buffer, Option<Change>, Stamp)>,
    ) {
        let Some(d) = self.docs.get_mut(&doc) else {
            return;
        };

        match result {
            Ok((buffer, change, stamp)) => {
                if d.editor.reload(buffer, change, version) {
                    d.disk = stamp;
                } else {
                    // Edited while reloading: keep the edits and warn.
                    d.conflict = true;
                }
            }
            Err(e) => self.status = format!("Cannot reload {}: {e}", d.name()),
        }
    }

    /// Paths the watcher saw change: reload unchanged documents, flag edited ones, and
    /// re-list folders.
    pub(crate) fn changed_on_disk(&mut self, changes: Vec<(PathBuf, Stamp)>) {
        let shown = self.explorer.shown_dirs();

        for (path, stamp) in changes {
            if self.config_changed(&path, stamp) {
                continue;
            }

            if shown.contains(&path) {
                self.job(Job::List(path.clone(), self.excludes.clone()));
            }

            let ids: Vec<DocId> = self
                .docs
                .iter()
                .filter(|(_, d)| d.path.as_ref() == Some(&path))
                .map(|(&id, _)| id)
                .collect();

            for doc in ids {
                let Some(d) = self.docs.get_mut(&doc) else {
                    continue;
                };

                // Deleted files keep their text, as in VS Code.
                if d.loading || d.saving || d.disk == stamp || stamp.is_none() {
                    continue;
                }

                d.disk = stamp;

                if d.editor.is_dirty() {
                    d.conflict = true;

                    self.status = format!("{} changed on disk", d.name());
                } else {
                    let job = Job::Reload {
                        doc,
                        path: path.clone(),
                        old: d.editor.text().clone(),
                        version: d.editor.version(),
                    };

                    self.job(job);
                }
            }
        }
    }

    // --- Closing and quitting ---

    /// Closes tabs, each `(doc, view)`. Unsaved changes in a document's last tab are asked about.
    pub fn close_tabs(&mut self, tabs: Vec<(DocId, u64)>) {
        self.closing.extend(tabs);

        self.continue_closing();
    }

    pub fn close_active(&mut self) {
        if let Some(tab) = self.active_group().and_then(Group::active_tab) {
            let tab = (tab.doc, tab.view);

            self.close_tabs(vec![tab]);
        }
    }

    /// Closes queued tabs until one needs an answer about unsaved changes.
    pub(crate) fn continue_closing(&mut self) {
        while let Some(&(doc, view)) = self.closing.front() {
            if self.quick_input.is_some() {
                return;
            }

            let Some(d) = self.docs.get(&doc) else {
                self.closing.pop_front();

                continue;
            };

            let ask = self.tab_count(doc) == 1 && d.editor.is_dirty() && !d.discard;

            if ask {
                if d.close_after_save {
                    // A save is running; closing continues when it is done.
                    return;
                }

                self.quick_input = Some(QuickInput::pick(
                    format!("Do you want to save the changes you made to {}?", d.name()),
                    vec![SAVE, DONT_SAVE, CANCEL],
                    Accept::Close,
                ));

                return;
            }

            self.closing.pop_front();

            self.close_tab_now(doc, view);
        }
    }

    /// Removes a tab without asking. The document goes when its last tab does, and a group
    /// goes when its last tab does, unless it is the only one.
    fn close_tab_now(&mut self, doc: DocId, view: u64) {
        let now = self.tick();

        let Some(gi) = self
            .groups
            .iter()
            .position(|g| g.tabs.iter().any(|t| t.doc == doc && t.view == view))
        else {
            return;
        };

        let group = &mut self.groups[gi];

        if let Some(i) = group
            .tabs
            .iter()
            .position(|t| t.doc == doc && t.view == view)
        {
            group.remove(i, now);
        }

        let empty = group.tabs.is_empty();

        let id = group.id;

        self.drop_view(doc, view);

        if empty && self.groups.len() > 1 {
            self.remove_group(id);
        }

        if self.active_doc().is_none() && self.explorer.root.is_some() && self.groups.len() == 1 {
            self.focus = Focus::Explorer;
        }
    }

    /// Forgets a view whose tab is gone, and the document when it has no tabs left.
    fn drop_view(&mut self, doc: DocId, view: u64) {
        if self.tab_count(doc) > 0 {
            if let Some(d) = self.docs.get_mut(&doc) {
                d.editor.remove_view(view);
            }

            return;
        }

        if let Some(d) = self.docs.remove(&doc)
            && let Some(path) = d.path
        {
            self.recently_closed.retain(|p| *p != path);

            self.recently_closed.push(path);
        }
    }

    fn remove_group(&mut self, id: GroupId) {
        if self.groups.len() < 2 {
            return;
        }

        let order = self.layout.groups();

        let at = order.iter().position(|&g| g == id).unwrap_or(0);

        self.layout.remove(id);

        self.groups.retain(|g| g.id != id);

        if self.active_group == id {
            let next = self.layout.groups();

            self.active_group = next[at.min(next.len() - 1)];
        }

        self.maximized = false;
    }

    /// `workbench.action.quit`: asks about unsaved changes first.
    /// `workbench.action.quit`. With hot exit, unsaved changes are kept for the next start and
    /// nothing is asked.
    pub fn request_quit(&mut self) {
        if self.settings.hot_exit() && self.state_file.is_some() {
            self.finish_quit(true);

            return;
        }

        self.request_quit_asking();
    }

    /// Quits, first asking about unsaved changes.
    pub(crate) fn request_quit_asking(&mut self) {
        let dirty: Vec<String> = self
            .docs
            .values()
            .filter(|d| d.editor.is_dirty())
            .map(Doc::name)
            .collect();

        let title = match dirty.as_slice() {
            [] => {
                self.finish_quit(false);

                return;
            }
            [name] => format!("Do you want to save the changes you made to {name}?"),
            names => format!(
                "Do you want to save the changes to the following {} files? {}",
                names.len(),
                names.join(", ")
            ),
        };

        self.quick_input = Some(QuickInput::pick(
            title,
            vec![SAVE_ALL, DONT_SAVE, CANCEL],
            Accept::Quit,
        ));
    }

    /// While quitting after Save All: asks for names of untitled documents, waits for saves,
    /// then quits.
    pub(crate) fn continue_quit(&mut self) {
        if !self.quitting || self.quick_input.is_some() {
            return;
        }

        if self.docs.values().any(|d| d.saving) {
            return;
        }

        let dirty = self
            .docs
            .iter()
            .find(|(_, d)| d.editor.is_dirty())
            .map(|(&id, d)| (id, d.path.is_none()));

        match dirty {
            Some((doc, true)) => self.prompt_save_as(doc),
            // Its save failed; the error is in the status bar.
            Some((_, false)) => self.quitting = false,
            None => self.finish_quit(false),
        }
    }

    // --- The quick-input box ---

    /// `quickInput.accept`.
    pub fn accept_quick_input(&mut self) {
        let Some(q) = self.quick_input.take() else {
            return;
        };

        let value = q.value();

        let choice = q.choice().unwrap_or(CANCEL).to_string();

        let choice = choice.as_str();

        let selected = q.selected;

        match q.accept {
            Accept::SaveAs(doc) => {
                if value.trim().is_empty() {
                    self.cancel_flows();

                    return;
                }

                let path = resolve(Some(&self.base_dir()), &value);

                let same = self.docs.get(&doc).and_then(|d| d.path.as_ref()) == Some(&path);

                if path.exists() && !same {
                    self.quick_input = Some(QuickInput::pick(
                        format!(
                            "{} already exists. Do you want to replace it?",
                            path.display()
                        ),
                        vec!["Replace", CANCEL],
                        Accept::Replace(doc, path),
                    ));
                } else {
                    self.save_to(doc, path);
                }
            }
            Accept::Replace(doc, path) => match choice {
                "Replace" => self.save_to(doc, path),
                _ => self.cancel_flows(),
            },
            Accept::OpenFile if !value.trim().is_empty() => {
                let path = resolve(Some(&self.base_dir()), &value);

                self.open_file(path, false, true);
            }
            Accept::OpenFolder if !value.trim().is_empty() => {
                let path = resolve(Some(&self.base_dir()), &value);

                self.open_folder(path);

                self.focus = Focus::Explorer;
            }
            Accept::OpenFile | Accept::OpenFolder => {}
            Accept::NewFile(dir) if !value.trim().is_empty() => {
                self.job(Job::Fs(FsOp::NewFile(resolve(Some(&dir), &value))));
            }
            Accept::NewFolder(dir) if !value.trim().is_empty() => {
                self.job(Job::Fs(FsOp::NewFolder(resolve(Some(&dir), &value))));
            }
            Accept::NewFile(_) | Accept::NewFolder(_) => {}
            Accept::Rename(from) => {
                let name = value.trim();

                if !name.is_empty()
                    && let Some(parent) = from.parent()
                {
                    let to = parent.join(name);

                    if to != from {
                        self.job(Job::Fs(FsOp::Rename(from, to)));
                    }
                }
            }
            Accept::Close => match (choice, self.closing.front().copied()) {
                (SAVE, Some((doc, _))) => {
                    if let Some(d) = self.docs.get_mut(&doc) {
                        d.close_after_save = true;
                    }

                    self.save(doc);

                    self.continue_closing();
                }
                (DONT_SAVE, Some((doc, _))) => {
                    if let Some(d) = self.docs.get_mut(&doc) {
                        d.discard = true;
                    }

                    self.continue_closing();
                }
                _ => self.cancel_flows(),
            },
            Accept::Quit => match choice {
                SAVE_ALL => {
                    self.quitting = true;

                    self.save_all();

                    self.continue_quit();
                }
                DONT_SAVE => self.finish_quit(false),
                _ => self.cancel_flows(),
            },
            Accept::Trash(path) if choice == "Move to Trash" => {
                self.job(Job::Fs(FsOp::Trash(path)));
            }
            Accept::Delete(path) if choice == "Delete" => {
                self.job(Job::Fs(FsOp::Delete(path)));
            }
            Accept::Trash(_) | Accept::Delete(_) => {}
            Accept::Theme(choices) => match choices.get(selected) {
                Some(ThemeChoice::Builtin(name)) => {
                    if let Some(theme) = Theme::builtin(name) {
                        self.theme = theme;

                        self.save_theme_setting();
                    }
                }
                Some(ThemeChoice::File(path)) => self.job(Job::LoadTheme(path.clone())),
                None => {}
            },
            Accept::ReplaceInFiles => {
                if choice == "Replace" {
                    self.replace_in_files();
                }
            }
            Accept::RenameSymbol(doc, pos) => self.rename_to(doc, pos, value),
            Accept::CodeAction => self.code_action_chosen(selected),
            Accept::Overwrite(doc) => match choice {
                "Overwrite" => {
                    if let Some(d) = self.docs.get_mut(&doc) {
                        d.conflict = false;
                    }

                    self.save(doc);
                }
                _ => self.cancel_flows(),
            },
        }
    }

    /// `quickInput.hide`: cancels the question and whatever was waiting on it.
    pub fn hide_quick_input(&mut self) {
        if self.quick_input.take().is_some() {
            self.cancel_flows();
        }
    }

    /// Stops closing and quitting after a "Cancel".
    fn cancel_flows(&mut self) {
        self.closing.clear();

        self.quitting = false;

        for d in self.docs.values_mut() {
            d.close_after_save = false;
        }
    }

    pub fn prompt_open(&mut self, folder: bool) {
        let mut value = self.base_dir().to_string_lossy().into_owned();

        if !value.ends_with(std::path::MAIN_SEPARATOR) {
            value.push(std::path::MAIN_SEPARATOR);
        }

        let len = value.chars().count();

        let (title, accept) = if folder {
            ("Open Folder", Accept::OpenFolder)
        } else {
            ("Open File", Accept::OpenFile)
        };

        self.quick_input = Some(QuickInput::text(title.into(), &value, (len, len), accept));
    }

    // --- Groups ---

    /// `workbench.action.splitEditor*`: the active document in a new group beside this one.
    pub fn split(&mut self, dir: Direction) {
        let Some(doc) = self.active_doc() else {
            return;
        };

        if self.docs.get(&doc).is_none_or(|d| d.loading) {
            return;
        }

        let id = self.next_group;

        self.next_group += 1;

        self.layout.split(self.active_group, id, dir);

        self.groups.push(Group::new(id));

        self.active_group = id;

        self.maximized = false;

        self.show_doc(doc, false);

        self.focus = Focus::Editor;
    }

    pub fn focus_group(&mut self, id: GroupId) {
        if self.group_index(id).is_some() {
            self.active_group = id;

            self.focus = Focus::Editor;

            if self.maximized {
                self.maximized = false;
            }
        }
    }

    /// `workbench.action.focus{First..Eighth}EditorGroup`: the next one after the last opens a
    /// split, as in VS Code.
    pub fn focus_nth_group(&mut self, n: usize) {
        let order = self.layout.groups();

        if let Some(&id) = order.get(n) {
            self.focus_group(id);
        } else if n == order.len() {
            if let Some(&last) = order.last() {
                self.active_group = last;
            }

            self.split(Direction::Right);
        }
    }

    pub fn focus_direction(&mut self, dir: Direction) {
        if let Some(id) = self.layout.neighbor(self.active_group, dir) {
            self.focus_group(id);
        }
    }

    /// `workbench.action.focusNextGroup` (`by` 1) and `focusPreviousGroup` (-1), wrapping.
    pub fn focus_group_by(&mut self, by: isize) {
        let order = self.layout.groups();

        if let Some(i) = order.iter().position(|&g| g == self.active_group) {
            let next = (i as isize + by).rem_euclid(order.len() as isize) as usize;

            self.focus_group(order[next]);
        }
    }

    /// Moves the active tab to another group, creating one to the right for `None`.
    pub fn move_tab_to_group(&mut self, target: Option<GroupId>) {
        let Some(tab) = self.active_group().and_then(Group::active_tab).cloned() else {
            return;
        };

        let target = match target {
            Some(id) if id == self.active_group => return,
            Some(id) => id,
            None => {
                let id = self.next_group;

                self.next_group += 1;

                self.layout.split(self.active_group, id, Direction::Right);

                self.groups.push(Group::new(id));

                id
            }
        };

        let source = self.active_group;

        let now = self.tick();

        if let Some(group) = self.active_group_mut() {
            let i = group.active;

            group.remove(i, now);
        }

        let Some(ti) = self.group_index(target) else {
            return;
        };

        let group = &mut self.groups[ti];

        match group.find(tab.doc) {
            Some(i) => {
                group.activate(i, now);

                self.drop_view(tab.doc, tab.view);
            }
            None => {
                let mut tab = tab;

                tab.preview = false;

                group.open(tab, now);
            }
        }

        self.active_group = target;

        if self
            .group_index(source)
            .is_some_and(|i| self.groups[i].tabs.is_empty())
        {
            self.remove_group(source);

            self.active_group = target;
        }
    }

    /// Next (`by` 1) or previous editor across groups, as `Ctrl+PageDown` does in VS Code.
    pub fn next_editor(&mut self, by: isize) {
        let order = self.layout.groups();

        let tabs: Vec<(GroupId, usize)> = order
            .iter()
            .filter_map(|&g| self.group_index(g))
            .flat_map(|gi| (0..self.groups[gi].tabs.len()).map(move |t| (gi, t)))
            .map(|(gi, t)| (self.groups[gi].id, t))
            .collect();

        let Some(group) = self.active_group() else {
            return;
        };

        let current = (group.id, group.active);

        let Some(i) = tabs.iter().position(|&t| t == current) else {
            return;
        };

        let (g, t) = tabs[(i as isize + by).rem_euclid(tabs.len() as isize) as usize];

        self.active_group = g;

        self.activate_tab(t);
    }

    pub fn activate_tab(&mut self, index: usize) {
        let now = self.tick();

        self.focus = Focus::Editor;

        if let Some(group) = self.active_group_mut() {
            group.activate(index, now);
        }
    }

    /// Tabs of the active group, by index.
    pub fn group_tabs(&self) -> Vec<(DocId, u64)> {
        self.active_group()
            .map(|g| g.tabs.iter().map(|t| (t.doc, t.view)).collect())
            .unwrap_or_default()
    }

    /// All tabs in all groups.
    pub fn all_tabs(&self) -> Vec<(DocId, u64)> {
        self.groups
            .iter()
            .flat_map(|g| g.tabs.iter().map(|t| (t.doc, t.view)))
            .collect()
    }

    /// `workbench.action.closeGroup`.
    pub fn close_group(&mut self) {
        let tabs = self.group_tabs();

        if tabs.is_empty() {
            self.remove_group(self.active_group);
        } else {
            self.close_tabs(tabs);
        }
    }

    pub fn reopen_closed(&mut self) {
        if let Some(path) = self.recently_closed.pop() {
            self.open_file(path, false, true);
        }
    }

    // --- Explorer ---

    pub fn show_explorer(&mut self, focus: bool) {
        self.sidebar_visible = true;

        self.side_view = SideView::Explorer;

        if focus {
            self.focus = Focus::Explorer;
        }
    }

    pub fn toggle_sidebar(&mut self) {
        self.sidebar_visible = !self.sidebar_visible;

        if !self.sidebar_visible {
            self.focus = Focus::Editor;
        }
    }

    pub(crate) fn explorer_focused(&self) -> bool {
        self.focus == Focus::Explorer
            && self.sidebar_visible
            && self.side_view == SideView::Explorer
    }

    pub fn explorer_expand(&mut self) {
        if let Some(dir) = self.explorer.expand() {
            self.job(Job::List(dir, self.excludes.clone()));
        }
    }

    /// Opens the selected file, or toggles the selected folder.
    pub fn explorer_open(&mut self, preview: bool, focus: bool) {
        let Some(row) = self.explorer.selected() else {
            return;
        };

        if !row.is_dir {
            self.open_file(row.path, preview, focus);

            if !focus {
                self.focus = Focus::Explorer;
            }
        } else if row.expanded {
            self.explorer.collapse();
        } else {
            self.explorer_expand();
        }
    }

    /// `explorer.openToSide`: opens the selected file in the group to the right.
    pub fn explorer_open_to_side(&mut self) {
        let Some(row) = self.explorer.selected().filter(|r| !r.is_dir) else {
            return;
        };

        match self.layout.neighbor(self.active_group, Direction::Right) {
            Some(id) => self.active_group = id,
            None => {
                let id = self.next_group;

                self.next_group += 1;

                self.layout.split(self.active_group, id, Direction::Right);

                self.groups.push(Group::new(id));

                self.active_group = id;
            }
        }

        self.open_file(row.path, false, true);
    }

    pub fn prompt_new(&mut self, folder: bool) {
        let Some(dir) = self.explorer.target_dir() else {
            return;
        };

        let (title, accept) = if folder {
            ("New Folder", Accept::NewFolder(dir.clone()))
        } else {
            ("New File", Accept::NewFile(dir.clone()))
        };

        self.quick_input = Some(QuickInput::text(
            format!("{title} in {}", dir.display()),
            "",
            (0, 0),
            accept,
        ));
    }

    pub fn prompt_rename(&mut self) {
        let Some(row) = self.explorer.selected() else {
            return;
        };

        // Select the name without its extension, as VS Code does.
        let len = row.name.chars().count();

        let stem = match row.name.rfind('.') {
            Some(i) if i > 0 && !row.is_dir => row.name[..i].chars().count(),
            _ => len,
        };

        self.quick_input = Some(QuickInput::text(
            format!("Rename {}", row.name),
            &row.name,
            (0, stem),
            Accept::Rename(row.path),
        ));
    }

    pub fn prompt_delete(&mut self, to_trash: bool) {
        let Some(row) = self.explorer.selected() else {
            return;
        };

        let kind = if row.is_dir { "folder" } else { "file" };

        self.quick_input = Some(if to_trash {
            QuickInput::pick(
                format!(
                    "Are you sure you want to delete the {kind} '{}'? You can restore it from the trash.",
                    row.name
                ),
                vec!["Move to Trash", CANCEL],
                Accept::Trash(row.path),
            )
        } else {
            QuickInput::pick(
                format!(
                    "Are you sure you want to permanently delete the {kind} '{}'? This cannot be undone.",
                    row.name
                ),
                vec!["Delete", CANCEL],
                Accept::Delete(row.path),
            )
        });
    }

    pub(crate) fn fs_done(&mut self, op: FsOp, result: io::Result<()>) {
        if let Err(e) = result {
            self.status = format!("Cannot do that: {e}");

            return;
        }

        let parent = |p: &Path| p.parent().map(Path::to_path_buf);

        let mut relist = Vec::new();

        match &op {
            FsOp::NewFile(path) => {
                relist.extend(parent(path));

                self.open_file(path.clone(), false, true);
            }
            FsOp::NewFolder(path) | FsOp::Trash(path) | FsOp::Delete(path) => {
                relist.extend(parent(path));
            }
            FsOp::Rename(from, to) => {
                relist.extend(parent(from));

                relist.extend(parent(to));

                // Open documents follow their files.
                for d in self.docs.values_mut() {
                    if let Some(rest) = d.path.as_ref().and_then(|p| p.strip_prefix(from).ok()) {
                        let moved = if rest.as_os_str().is_empty() {
                            to.clone()
                        } else {
                            to.join(rest)
                        };

                        let language = language::detect_in(&moved, d.editor.text());

                        d.editor.set_language(language);

                        d.path = Some(moved);
                    }
                }
            }
        }

        relist.dedup();

        for dir in relist {
            self.job(Job::List(dir, self.excludes.clone()));
        }

        if let FsOp::Rename(_, to) | FsOp::NewFolder(to) = &op {
            self.explorer.select_path(to);
        }
    }
}

impl App {
    /// `workbench.action.selectTheme`: lists the user's theme files, then offers them with the
    /// built-in themes.
    pub fn select_theme(&mut self) {
        match &self.config_dir {
            Some(dir) => self.job(Job::ListThemes(dir.join("themes"))),
            None => self.themes_listed(Vec::new()),
        }
    }

    pub(crate) fn themes_listed(&mut self, files: Vec<(String, PathBuf)>) {
        let mut choices: Vec<ThemeChoice> =
            Theme::builtin_names().map(ThemeChoice::Builtin).collect();

        let mut names: Vec<String> = Theme::builtin_names().map(String::from).collect();

        for (name, path) in files {
            names.push(name);

            choices.push(ThemeChoice::File(path));
        }

        let mut q = QuickInput::pick(
            "Select Color Theme".into(),
            names.iter().map(String::as_str).collect(),
            Accept::Theme(choices),
        );

        q.selected = names
            .iter()
            .position(|n| *n == self.theme.name)
            .unwrap_or(0);

        self.quick_input = Some(q);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_relative_to_base() {
        let base = std::env::temp_dir();

        assert_eq!(resolve(Some(&base), "a/b.txt"), base.join("a/b.txt"));

        assert_eq!(
            resolve(Some(&base), &base.join("x").to_string_lossy()),
            base.join("x")
        );
    }
}

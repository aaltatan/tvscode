//! An editor group: its tabs, which one is active, preview and pinned tabs, and recent use.

use crate::layout::GroupId;

pub type DocId = u64;

#[derive(Clone, Debug, PartialEq)]
pub struct Tab {
    pub doc: DocId,
    /// The document's view shown in this tab.
    pub view: u64,
    /// A preview tab is replaced by the next preview opened in its group, as in VS Code.
    pub preview: bool,
    /// Pinned tabs stay at the front of the group.
    pub pinned: bool,
    /// When the tab was last active, for most-recently-used order.
    used: u64,
}

impl Tab {
    pub fn new(doc: DocId, view: u64, preview: bool) -> Self {
        Self {
            doc,
            view,
            preview,
            pinned: false,
            used: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Group {
    pub id: GroupId,
    pub tabs: Vec<Tab>,
    pub active: usize,
}

impl Group {
    pub fn new(id: GroupId) -> Self {
        Self {
            id,
            tabs: Vec::new(),
            active: 0,
        }
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    pub fn find(&self, doc: DocId) -> Option<usize> {
        self.tabs.iter().position(|t| t.doc == doc)
    }

    /// Opens a tab to the right of the active one and activates it. A preview tab takes the
    /// place of the group's current preview tab. Returns the tab it replaced, if any.
    pub fn open(&mut self, tab: Tab, now: u64) -> Option<Tab> {
        if tab.preview
            && let Some(i) = self.tabs.iter().position(|t| t.preview)
        {
            let old = std::mem::replace(&mut self.tabs[i], tab);

            self.activate(i, now);

            return Some(old);
        }

        let at = if self.tabs.is_empty() {
            0
        } else {
            (self.active + 1).max(self.pinned_count())
        };

        self.tabs.insert(at, tab);

        self.activate(at, now);

        None
    }

    pub fn activate(&mut self, index: usize, now: u64) {
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.used = now;

            self.active = index;
        }
    }

    /// Removes a tab. The most recently used of the others becomes active, as in VS Code.
    pub fn remove(&mut self, index: usize, now: u64) -> Option<Tab> {
        if index >= self.tabs.len() {
            return None;
        }

        let tab = self.tabs.remove(index);

        if let Some(&next) = self.mru().first() {
            self.activate(next, now);
        } else {
            self.active = 0;
        }

        Some(tab)
    }

    /// Tab indices, most recently used first.
    pub fn mru(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.tabs.len()).collect();

        order.sort_by_key(|&i| std::cmp::Reverse(self.tabs[i].used));

        order
    }

    fn pinned_count(&self) -> usize {
        self.tabs.iter().take_while(|t| t.pinned).count()
    }

    /// Moves the active tab by `by` places, staying within the pinned or unpinned tabs.
    pub fn move_active(&mut self, by: isize) {
        let pinned = self.pinned_count();

        let Some(tab) = self.active_tab() else {
            return;
        };

        let (lo, hi) = if tab.pinned {
            (0, pinned)
        } else {
            (pinned, self.tabs.len())
        };

        let to = (self.active as isize + by).clamp(lo as isize, hi as isize - 1) as usize;

        let tab = self.tabs.remove(self.active);

        self.tabs.insert(to, tab);

        self.active = to;
    }

    /// `workbench.action.pinEditor` and `unpinEditor`: pinned tabs move to the end of the
    /// pinned ones; unpinned ones to the start of the rest.
    pub fn set_pinned(&mut self, pinned: bool) {
        let Some(tab) = self.active_tab() else {
            return;
        };

        if tab.pinned == pinned {
            return;
        }

        let mut tab = self.tabs.remove(self.active);

        tab.pinned = pinned;

        tab.preview = false;

        let at = self.pinned_count();

        self.tabs.insert(at, tab);

        self.active = at;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docs(group: &Group) -> Vec<DocId> {
        group.tabs.iter().map(|t| t.doc).collect()
    }

    #[test]
    fn open_inserts_right_of_active_and_previews_replace() {
        let mut g = Group::new(1);

        g.open(Tab::new(1, 0, false), 1);

        g.open(Tab::new(2, 0, false), 2);

        g.activate(0, 3);

        g.open(Tab::new(3, 0, true), 4);

        assert_eq!(docs(&g), [1, 3, 2]);

        let replaced = g.open(Tab::new(4, 0, true), 5);

        assert_eq!(replaced.map(|t| t.doc), Some(3));

        assert_eq!(docs(&g), [1, 4, 2]);

        assert_eq!(g.active, 1);
    }

    #[test]
    fn closing_activates_the_most_recent() {
        let mut g = Group::new(1);

        for doc in 1..=3 {
            g.open(Tab::new(doc, 0, false), doc);
        }

        g.activate(0, 10);

        g.activate(2, 11);

        g.remove(2, 12);

        assert_eq!(g.active_tab().map(|t| t.doc), Some(1));

        assert_eq!(g.mru(), [0, 1]);
    }

    #[test]
    fn pinned_tabs_stay_in_front() {
        let mut g = Group::new(1);

        for doc in 1..=3 {
            g.open(Tab::new(doc, 0, false), doc);
        }

        g.set_pinned(true);

        assert_eq!(docs(&g), [3, 1, 2]);

        // Unpinned tabs cannot move into the pinned area.
        g.activate(1, 5);

        g.move_active(-1);

        assert_eq!(docs(&g), [3, 1, 2]);

        g.move_active(1);

        assert_eq!(docs(&g), [3, 2, 1]);

        // New tabs open after the pinned ones.
        g.activate(0, 6);

        g.open(Tab::new(4, 0, false), 7);

        assert_eq!(docs(&g), [3, 4, 2, 1]);
    }
}

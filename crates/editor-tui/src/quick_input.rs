//! VS Code's quick-input box, for questions: a one-line text field or a list of choices.
//! The text field is an `Editor`, so every editing command works in it.

use std::path::PathBuf;

use editor_core::{Buffer, Editor, Range, Selection};

use crate::tabs::DocId;

/// What accepting the box does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Accept {
    SaveAs(DocId),
    /// Save As chose a file that exists: replace it?
    Replace(DocId, PathBuf),
    OpenFile,
    OpenFolder,
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
    /// Unsaved changes in a tab being closed.
    Close,
    /// Unsaved changes when quitting.
    Quit,
    Trash(PathBuf),
    Delete(PathBuf),
    /// Saving over a file that changed on disk.
    Overwrite(DocId),
    /// Replacing every Search view result.
    ReplaceInFiles,
    /// A colour theme: the built-in's name, or a theme file, by item.
    Theme(Vec<ThemeChoice>),
    /// The new name for the symbol at a position.
    RenameSymbol(DocId, usize),
    /// A code action, by item.
    CodeAction,
}

/// A colour theme the theme picker offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ThemeChoice {
    Builtin(&'static str),
    File(PathBuf),
}

pub struct QuickInput {
    pub title: String,
    /// The text field, or `None` for a list of choices.
    pub input: Option<Editor>,
    pub items: Vec<String>,
    pub selected: usize,
    pub accept: Accept,
}

impl QuickInput {
    /// A text field holding `value`, with chars `select` selected.
    pub fn text(title: String, value: &str, select: (usize, usize), accept: Accept) -> Self {
        let mut input = Editor::new(Buffer::from_text(value));

        input.set_selection(Selection::new(vec![Range::new(select.0, select.1)], 0));

        Self {
            title,
            input: Some(input),
            items: Vec::new(),
            selected: 0,
            accept,
        }
    }

    pub fn pick(title: String, items: Vec<&str>, accept: Accept) -> Self {
        Self {
            title,
            input: None,
            items: items.into_iter().map(String::from).collect(),
            selected: 0,
            accept,
        }
    }

    /// The text field's value on one line.
    pub fn value(&self) -> String {
        self.input
            .as_ref()
            .map(|e| e.text().to_string().replace(['\r', '\n'], ""))
            .unwrap_or_default()
    }

    pub fn choice(&self) -> Option<&str> {
        self.items.get(self.selected).map(String::as_str)
    }

    /// `quickInput.next` and `previous`, wrapping like VS Code.
    pub fn move_by(&mut self, by: isize) {
        let n = self.items.len() as isize;

        if n > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(n) as usize;
        }
    }
}

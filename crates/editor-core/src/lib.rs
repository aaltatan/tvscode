//! Editor model with no terminal dependency: buffer, selections, history,
//! commands, keybinding resolver, context keys, syntax and search.

pub mod buffer;
pub mod change;
pub mod command;
pub mod context;
pub mod editor;
pub mod jsonc;
pub mod keybinding;
pub mod keys;
pub mod language;
pub mod lsp;
pub mod search;
pub mod selection;
pub mod settings;
pub mod snippet;
pub mod syntax;
pub mod text;
pub mod theme;
pub mod view;
pub mod when;
pub mod words;

#[cfg(test)]
mod markers;

pub use buffer::{Buffer, LineEnding};
pub use change::{Assoc, Change, ChangeSet};
pub use command::Registry;
pub use context::ContextKeys;
pub use editor::{ClipboardData, Editor, SearchRequest, SearchResult};
pub use keybinding::{Keymap, Resolution, Rule};
pub use keys::KeyCombo;
pub use ropey::Rope;
pub use selection::{Range, Selection};
pub use view::Viewport;
pub use when::When;

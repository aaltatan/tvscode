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
pub mod selection;
pub mod text;
pub mod view;
pub mod when;

#[cfg(test)]
mod markers;

pub use buffer::{Buffer, LineEnding};
pub use change::{Assoc, Change, ChangeSet};
pub use command::Registry;
pub use context::ContextKeys;
pub use editor::{Command, Editor};
pub use keybinding::{Keymap, Resolution, Rule};
pub use keys::KeyCombo;
pub use selection::{Range, Selection};
pub use view::Viewport;
pub use when::When;

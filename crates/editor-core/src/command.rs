//! The command registry. Every user action is a command with a VS Code command ID.

use std::collections::HashMap;

use serde_json::Value;

use crate::editor::{Command, Editor};

/// Runs a command on the context `C` with optional JSON arguments. An error is shown to the user.
pub type Handler<C> = Box<dyn Fn(&mut C, Option<&Value>) -> Result<(), String>>;

pub struct Registry<C> {
    handlers: HashMap<&'static str, Handler<C>>,
}

impl<C> Default for Registry<C> {
    fn default() -> Self {
        Self {
            handlers: HashMap::new(),
        }
    }
}

impl<C> Registry<C> {
    pub fn register(
        &mut self,
        id: &'static str,
        handler: impl Fn(&mut C, Option<&Value>) -> Result<(), String> + 'static,
    ) {
        self.handlers.insert(id, Box::new(handler));
    }

    pub fn contains(&self, id: &str) -> bool {
        self.handlers.contains_key(id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.handlers.keys().copied()
    }

    /// `None` when no command has this ID.
    pub fn run(&self, ctx: &mut C, id: &str, args: Option<&Value>) -> Option<Result<(), String>> {
        self.handlers.get(id).map(|handler| handler(ctx, args))
    }
}

/// Registers the editor commands, reaching the editor inside `C` through `editor`.
pub fn register_editor_commands<C: 'static>(
    registry: &mut Registry<C>,
    editor: fn(&mut C) -> &mut Editor,
) {
    let simple: [(&'static str, Command); 18] = [
        ("cursorLeft", Command::CursorLeft { select: false }),
        ("cursorLeftSelect", Command::CursorLeft { select: true }),
        ("cursorRight", Command::CursorRight { select: false }),
        ("cursorRightSelect", Command::CursorRight { select: true }),
        ("cursorUp", Command::CursorUp { select: false }),
        ("cursorUpSelect", Command::CursorUp { select: true }),
        ("cursorDown", Command::CursorDown { select: false }),
        ("cursorDownSelect", Command::CursorDown { select: true }),
        ("cursorHome", Command::CursorHome { select: false }),
        ("cursorHomeSelect", Command::CursorHome { select: true }),
        ("cursorEnd", Command::CursorEnd { select: false }),
        ("cursorEndSelect", Command::CursorEnd { select: true }),
        ("cursorPageUp", Command::CursorPageUp { select: false }),
        ("cursorPageUpSelect", Command::CursorPageUp { select: true }),
        ("cursorPageDown", Command::CursorPageDown { select: false }),
        (
            "cursorPageDownSelect",
            Command::CursorPageDown { select: true },
        ),
        ("deleteLeft", Command::DeleteLeft),
        ("deleteRight", Command::DeleteRight),
    ];

    for (id, command) in simple {
        registry.register(id, move |ctx, _| editor(ctx).execute(&command));
    }

    registry.register("type", move |ctx, args| {
        let text = args
            .and_then(|a| a.get("text"))
            .and_then(Value::as_str)
            .ok_or("type needs a {\"text\": ...} argument")?;

        editor(ctx).execute(&Command::Type(text.to_string()))
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::buffer::Buffer;

    #[test]
    fn runs_editor_commands_by_id() {
        let mut registry = Registry::<Editor>::default();

        register_editor_commands(&mut registry, |e| e);

        let mut editor = Editor::new(Buffer::from_text("ab"));

        let args = json!({"text": "x"});

        assert_eq!(registry.run(&mut editor, "type", Some(&args)), Some(Ok(())));

        assert_eq!(registry.run(&mut editor, "cursorLeft", None), Some(Ok(())));

        assert_eq!(registry.run(&mut editor, "deleteRight", None), Some(Ok(())));

        assert_eq!(editor.text().to_string(), "ab");

        assert!(
            registry
                .run(&mut editor, "type", None)
                .is_some_and(|r| r.is_err())
        );

        assert_eq!(registry.run(&mut editor, "nope", None), None);
    }
}

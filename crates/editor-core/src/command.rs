//! The command registry. Every user action is a command with a VS Code command ID.

use std::collections::HashMap;

use serde_json::Value;

use crate::editor::Editor;
use crate::editor::{CommentMode, title_case};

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

type EditorFn = fn(&mut Editor, Option<&Value>) -> Result<(), String>;

/// Editor commands by VS Code command ID.
#[allow(clippy::unit_arg)]
pub const EDITOR_COMMANDS: &[(&str, EditorFn)] = &[
    ("cursorLeft", |e, _| ok(e.cursor_left(false))),
    ("cursorLeftSelect", |e, _| ok(e.cursor_left(true))),
    ("cursorRight", |e, _| ok(e.cursor_right(false))),
    ("cursorRightSelect", |e, _| ok(e.cursor_right(true))),
    ("cursorUp", |e, _| ok(e.cursor_up(false))),
    ("cursorUpSelect", |e, _| ok(e.cursor_up(true))),
    ("cursorDown", |e, _| ok(e.cursor_down(false))),
    ("cursorDownSelect", |e, _| ok(e.cursor_down(true))),
    ("cursorHome", |e, _| ok(e.cursor_home(false))),
    ("cursorHomeSelect", |e, _| ok(e.cursor_home(true))),
    ("cursorEnd", |e, _| ok(e.cursor_end(false))),
    ("cursorEndSelect", |e, _| ok(e.cursor_end(true))),
    ("cursorPageUp", |e, _| ok(e.cursor_page_up(false))),
    ("cursorPageUpSelect", |e, _| ok(e.cursor_page_up(true))),
    ("cursorPageDown", |e, _| ok(e.cursor_page_down(false))),
    ("cursorPageDownSelect", |e, _| ok(e.cursor_page_down(true))),
    ("cursorTop", |e, _| ok(e.cursor_top(false))),
    ("cursorTopSelect", |e, _| ok(e.cursor_top(true))),
    ("cursorBottom", |e, _| ok(e.cursor_bottom(false))),
    ("cursorBottomSelect", |e, _| ok(e.cursor_bottom(true))),
    ("cursorWordLeft", |e, _| ok(e.cursor_word_left(false))),
    ("cursorWordLeftSelect", |e, _| ok(e.cursor_word_left(true))),
    ("cursorWordEndRight", |e, _| {
        ok(e.cursor_word_end_right(false))
    }),
    ("cursorWordEndRightSelect", |e, _| {
        ok(e.cursor_word_end_right(true))
    }),
    ("cursorColumnSelectLeft", |e, _| ok(e.column_select(0, -1))),
    ("cursorColumnSelectRight", |e, _| ok(e.column_select(0, 1))),
    ("cursorColumnSelectUp", |e, _| ok(e.column_select(-1, 0))),
    ("cursorColumnSelectDown", |e, _| ok(e.column_select(1, 0))),
    ("cursorColumnSelectPageUp", |e, _| {
        ok(e.column_select_page(false))
    }),
    ("cursorColumnSelectPageDown", |e, _| {
        ok(e.column_select_page(true))
    }),
    // Mouse gestures, with a `{"position": {"lineNumber", "column"}}` argument (1-based).
    ("_moveTo", |e, a| ok(e.move_to(at(e, a)?))),
    ("_moveToSelect", |e, a| ok(e.move_to_select(at(e, a)?))),
    ("_createCursor", |e, a| ok(e.create_cursor(at(e, a)?))),
    ("_wordSelect", |e, a| ok(e.word_select(at(e, a)?))),
    ("_wordSelectDrag", |e, a| {
        ok(e.unit_select_drag(at(e, a)?, false))
    }),
    ("_lineSelect", |e, a| ok(e.line_select(at(e, a)?))),
    ("_lineSelectDrag", |e, a| {
        ok(e.unit_select_drag(at(e, a)?, true))
    }),
    ("editorScroll", editor_scroll),
    ("scrollLineUp", |e, _| ok(e.scroll_rows(-1))),
    ("scrollLineDown", |e, _| ok(e.scroll_rows(1))),
    ("scrollPageUp", |e, _| ok(e.scroll_pages(-1))),
    ("scrollPageDown", |e, _| ok(e.scroll_pages(1))),
    ("cursorUndo", |e, _| ok(e.cursor_undo())),
    ("cursorRedo", |e, _| ok(e.cursor_redo())),
    ("undo", |e, _| e.undo()),
    ("redo", |e, _| e.redo()),
    ("type", |e, args| {
        let text = args
            .and_then(|a| a.get("text"))
            .and_then(Value::as_str)
            .ok_or("type needs a {\"text\": ...} argument")?;

        e.type_text(text)
    }),
    ("deleteLeft", |e, _| e.delete_left()),
    ("deleteRight", |e, _| e.delete_right()),
    ("deleteWordLeft", |e, _| e.delete_word_left()),
    ("deleteWordRight", |e, _| e.delete_word_right()),
    ("tab", |e, _| e.tab()),
    ("outdent", |e, _| e.outdent_lines()),
    ("editor.action.indentLines", |e, _| e.indent_lines()),
    ("jumpToNextSnippetPlaceholder", |e, _| e.jump_snippet(true)),
    ("jumpToPrevSnippetPlaceholder", |e, _| e.jump_snippet(false)),
    ("leaveSnippet", |e, _| ok(e.leave_snippet())),
    ("editor.action.insertSnippet", |e, args| {
        let source = args.and_then(|a| a["snippet"].as_str()).unwrap_or_default();

        let snippet = crate::snippet::Snippet::parse(source);

        e.insert_snippet(&snippet, (0, 0), &|_| None, Vec::new())
    }),
    ("editor.action.outdentLines", |e, _| e.outdent_lines()),
    ("editor.action.commentLine", |e, _| {
        e.line_comment(CommentMode::Toggle)
    }),
    ("editor.action.addCommentLine", |e, _| {
        e.line_comment(CommentMode::Add)
    }),
    ("editor.action.removeCommentLine", |e, _| {
        e.line_comment(CommentMode::Remove)
    }),
    ("editor.action.blockComment", |e, _| e.block_comment()),
    ("editor.action.moveLinesUpAction", |e, _| {
        e.move_lines(false)
    }),
    ("editor.action.moveLinesDownAction", |e, _| {
        e.move_lines(true)
    }),
    ("editor.action.copyLinesUpAction", |e, _| {
        e.copy_lines(false)
    }),
    ("editor.action.copyLinesDownAction", |e, _| {
        e.copy_lines(true)
    }),
    ("editor.action.deleteLines", |e, _| e.delete_lines()),
    ("editor.action.insertLineBefore", |e, _| {
        e.insert_line(false)
    }),
    ("editor.action.insertLineAfter", |e, _| e.insert_line(true)),
    ("editor.action.joinLines", |e, _| e.join_lines()),
    ("editor.action.trimTrailingWhitespace", |e, _| {
        e.trim_trailing_whitespace()
    }),
    ("editor.action.sortLinesAscending", |e, _| {
        e.sort_lines(false)
    }),
    ("editor.action.sortLinesDescending", |e, _| {
        e.sort_lines(true)
    }),
    ("editor.action.transformToUppercase", |e, _| {
        e.transform_case(|s| s.to_uppercase())
    }),
    ("editor.action.transformToLowercase", |e, _| {
        e.transform_case(|s| s.to_lowercase())
    }),
    ("editor.action.transformToTitlecase", |e, _| {
        e.transform_case(title_case)
    }),
    ("editor.action.insertCursorAbove", |e, _| {
        ok(e.insert_cursor(false))
    }),
    ("editor.action.insertCursorBelow", |e, _| {
        ok(e.insert_cursor(true))
    }),
    (
        "editor.action.insertCursorAtEndOfEachLineSelected",
        |e, _| ok(e.cursors_at_line_ends()),
    ),
    ("editor.action.addSelectionToNextFindMatch", |e, _| {
        ok(e.add_next_match())
    }),
    ("editor.action.moveSelectionToNextFindMatch", |e, _| {
        ok(e.move_to_next_match())
    }),
    ("editor.action.selectHighlights", |e, _| {
        ok(e.select_all_matches())
    }),
    ("expandLineSelection", |e, _| ok(e.select_line())),
    ("editor.action.smartSelect.expand", |e, _| {
        ok(e.expand_selection())
    }),
    ("editor.action.smartSelect.shrink", |e, _| {
        ok(e.shrink_selection())
    }),
    (
        "editor.action.jumpToBracket",
        |e, _| ok(e.jump_to_bracket()),
    ),
    ("editor.fold", |e, _| ok(e.fold())),
    ("editor.unfold", |e, _| ok(e.unfold())),
    ("editor.toggleFold", |e, _| ok(e.toggle_fold())),
    (
        "editor.foldRecursively",
        |e, _| ok(e.fold_recursively(true)),
    ),
    ("editor.unfoldRecursively", |e, _| {
        ok(e.fold_recursively(false))
    }),
    ("editor.foldAll", |e, _| ok(e.fold_all())),
    ("editor.unfoldAll", |e, _| ok(e.unfold_all())),
    ("editor.foldLevel1", |e, _| ok(e.fold_level(1))),
    ("editor.foldLevel2", |e, _| ok(e.fold_level(2))),
    ("editor.foldLevel3", |e, _| ok(e.fold_level(3))),
    ("editor.foldLevel4", |e, _| ok(e.fold_level(4))),
    ("editor.foldLevel5", |e, _| ok(e.fold_level(5))),
    ("editor.foldLevel6", |e, _| ok(e.fold_level(6))),
    ("editor.foldLevel7", |e, _| ok(e.fold_level(7))),
    ("removeSecondaryCursors", |e, _| {
        ok(e.remove_secondary_cursors())
    }),
    ("cancelSelection", |e, _| ok(e.cancel_selection())),
];

/// The `position` argument of a mouse command.
fn at(e: &Editor, args: Option<&Value>) -> Result<usize, String> {
    let position = args.and_then(|a| a.get("position"));

    let get = |key| {
        position
            .and_then(|p| p.get(key))
            .and_then(Value::as_u64)
            .map(|n| n as usize)
    };

    match (get("lineNumber"), get("column")) {
        (Some(line), Some(column)) => Ok(e.position(line, column)),
        _ => Err("needs a {\"position\": {\"lineNumber\", \"column\"}} argument".into()),
    }
}

/// `editorScroll` with VS Code's `{"to": "up"|"down", "by": "line"|"page", "value": n}`.
fn editor_scroll(e: &mut Editor, args: Option<&Value>) -> Result<(), String> {
    let get = |key| args.and_then(|a| a.get(key));

    let value = get("value").and_then(Value::as_i64).unwrap_or(1) as isize;

    let value = match get("to").and_then(Value::as_str) {
        Some("up") => -value,
        Some("down") => value,
        _ => return Err("editorScroll needs \"to\": \"up\" or \"down\"".into()),
    };

    match get("by").and_then(Value::as_str) {
        Some("page" | "halfPage") => e.scroll_pages(value),
        _ => e.scroll_rows(value),
    }

    Ok(())
}

fn ok(_: ()) -> Result<(), String> {
    Ok(())
}

/// Registers the editor commands, reaching the editor inside `C` through `editor`.
pub fn register_editor_commands<C: 'static>(
    registry: &mut Registry<C>,
    editor: fn(&mut C) -> Option<&mut Editor>,
) {
    for &(id, run) in EDITOR_COMMANDS {
        // With no editor focused, editor commands do nothing, as in VS Code.
        registry.register(id, move |ctx, args| {
            editor(ctx).map_or(Ok(()), |e| run(e, args))
        });
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::buffer::Buffer;

    #[test]
    fn runs_editor_commands_by_id() {
        let mut registry = Registry::<Editor>::default();

        register_editor_commands(&mut registry, |e: &mut Editor| Some(e));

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

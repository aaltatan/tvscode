//! Editing commands as before-and-after tables, run by VS Code command ID.
//!
//! Notation (see `markers`): `|` is a cursor or selection head, `[` before it a forward
//! anchor, `]` after it a backward anchor. A step `type:x` types `x`.

use serde_json::json;

use super::*;
use crate::command::EDITOR_COMMANDS;
use crate::language::{self, Language};
use crate::markers;

fn editor_from(lang: Language, before: &str) -> Editor {
    let (text, selection) = markers::parse(before);

    let mut editor = Editor::new(Buffer::from_text(&text));

    editor.set_selection(selection);

    editor.set_language(lang);

    editor.view.height = 3;

    if let Some(request) = editor.syntax_request() {
        editor.apply_syntax(request.run(&|_| {}));
    }

    editor
}

fn step(editor: &mut Editor, step: &str) {
    if let Some(text) = step.strip_prefix("type:") {
        editor.type_text(&text.replace('␣', " ")).unwrap();
    } else {
        let run = EDITOR_COMMANDS
            .iter()
            .find(|(id, _)| *id == step)
            .unwrap_or_else(|| panic!("unknown command {step}"))
            .1;

        run(editor, Some(&json!({}))).unwrap();
    }

    editor.run_search_now();

    // Parse here, as the app does on a background thread between commands.
    if let Some(request) = editor.syntax_request() {
        editor.apply_syntax(request.run(&|_| {}));
    }
}

fn render(editor: &Editor) -> String {
    markers::render(&editor.text().to_string(), editor.selection())
}

fn run_in(lang: Language, before: &str, steps: &[&str]) -> String {
    let mut editor = editor_from(lang, before);

    for s in steps {
        step(&mut editor, s);
    }

    render(&editor)
}

/// Each case: text before, the steps (space separated), text after.
fn check_in(lang: Language, cases: &[(&str, &str, &str)]) {
    for (before, steps, after) in cases {
        let steps: Vec<&str> = steps.split(' ').collect();

        assert_eq!(run_in(lang, before, &steps), *after, "{before:?} {steps:?}");
    }
}

fn check(cases: &[(&str, &str, &str)]) {
    check_in(language::PLAINTEXT, cases);
}

fn rust() -> Language {
    language::by_id("rust")
}

#[test]
fn typing() {
    let eol = crate::buffer::LineEnding::platform().as_str();

    check(&[
        ("ab|c", "type:x", "abx|c"),
        ("a[bc|d", "type:x", "ax|d"),
        ("a|bc]d", "type:x", "ax|d"),
        ("a|b|c", "type:x", "ax|bx|c"),
        ("|", "type:漢", "漢|"),
        ("a\n|b", "type:\n", "a\n\n|b"),
        ("a\r\n|b", "type:\n", "a\r\n\r\n|b"),
        ("x|", "type:\n", &format!("x{eol}|")),
        // Plain text has no auto-closing pairs.
        ("|\n", "type:(", "(|\n"),
    ]);
}

#[test]
fn enter_keeps_and_adds_indentation() {
    check_in(
        rust(),
        &[
            ("  a|\n", "type:\n", "  a\n  |\n"),
            ("fn x() {|\n", "type:\n", "fn x() {\n    |\n"),
            ("{|}\n", "type:\n", "{\n    |\n}\n"),
            // Two-space indentation is detected from the text.
            ("  {|}\n", "type:\n", "  {\n    |\n  }\n"),
        ],
    );
}

#[test]
fn auto_closing_pairs() {
    check_in(
        rust(),
        &[
            ("|\n", "type:(", "(|)\n"),
            ("a|\n", "type:[", "a[|]\n"),
            ("|x\n", "type:(", "(|x\n"),
            ("|;\n", "type:{", "{|};\n"),
            ("|\n", "type:( type:)", "()|\n"),
            ("|\n", "type:( deleteLeft", "|\n"),
            // Only auto-inserted closers are typed over.
            ("|)\n", "type:)", ")|)\n"),
            ("|\n", "type:\"", "\"|\"\n"),
            ("ab|\n", "type:\"", "ab\"|\n"),
            ("[ab|\n", "type:(", "([ab|)\n"),
            ("a|b]\n", "type:\"", "a\"|b]\"\n"),
            // All cursors must qualify, otherwise it is plain typing.
            ("|\n|x\n", "type:(", "(|\n(|x\n"),
        ],
    );

    check_in(
        language::by_id("python"),
        &[("don|\n", "type:'", "don'|\n")],
    );
}

#[test]
fn deleting() {
    check(&[
        ("ab|c", "deleteLeft", "a|c"),
        ("|abc", "deleteLeft", "|abc"),
        ("a\r\n|b", "deleteLeft", "a|b"),
        ("e\u{301}|x", "deleteLeft", "|x"),
        ("a[bc|d", "deleteLeft", "a|d"),
        ("a|b|c", "deleteLeft", "|c"),
        ("ab|c", "deleteRight", "ab|"),
        ("abc|", "deleteRight", "abc|"),
        ("a|\r\nb", "deleteRight", "a|b"),
        ("|a|bc", "deleteRight", "|c"),
        ("foo bar|", "deleteWordLeft", "foo |"),
        ("foo   |", "deleteWordLeft", "foo|"),
        ("foo |", "deleteWordLeft", "|"),
        ("a\n|b", "deleteWordLeft", "a|b"),
        ("|foo bar", "deleteWordRight", "| bar"),
        ("|   foo", "deleteWordRight", "|foo"),
        ("| foo", "deleteWordRight", "|"),
        ("a|\nb", "deleteWordRight", "a|b"),
    ]);
}

#[test]
fn horizontal_movement() {
    check(&[
        ("ab|c", "cursorLeft", "a|bc"),
        ("|abc", "cursorLeft", "|abc"),
        ("a\r\n|b", "cursorLeft", "a|\r\nb"),
        ("a[bc|d", "cursorLeft", "a|bcd"),
        ("a[bc|d", "cursorRight", "abc|d"),
        ("ab|c", "cursorLeftSelect", "a|b]c"),
        ("a[b|c", "cursorRightSelect", "a[bc|"),
        ("a|\r\nb", "cursorRight", "a\r\n|b"),
        ("a|漢b", "cursorRight", "a漢|b"),
        ("|a|", "cursorLeft", "|a"),
    ]);
}

#[test]
fn word_movement() {
    check(&[
        ("foo.bar|", "cursorWordLeft", "foo.|bar"),
        ("foo.|bar", "cursorWordLeft", "|foo.bar"),
        ("foo bar|", "cursorWordLeft", "foo |bar"),
        ("a == |b", "cursorWordLeft", "a |== b"),
        ("ab\n|cd", "cursorWordLeft", "ab|\ncd"),
        ("|foo bar", "cursorWordEndRight", "foo| bar"),
        ("foo| bar", "cursorWordEndRight", "foo bar|"),
        ("a|.b", "cursorWordEndRight", "a.b|"),
        ("ab|\ncd", "cursorWordEndRight", "ab\n|cd"),
        ("foo bar|", "cursorWordLeftSelect", "foo |bar]"),
    ]);
}

#[test]
fn home_end_and_document() {
    check(&[
        ("  ab|c", "cursorHome", "  |abc"),
        ("  |abc", "cursorHome", "|  abc"),
        ("|  abc", "cursorHome", "  |abc"),
        ("  |", "cursorHome", "|  "),
        ("ab|c\r\nd", "cursorEnd", "abc|\r\nd"),
        ("a|bc", "cursorEndSelect", "a[bc|"),
        ("a\nb|c", "cursorTop", "|a\nbc"),
        ("a|\nb", "cursorBottomSelect", "a[\nb|"),
    ]);
}

#[test]
fn vertical_movement() {
    check(&[
        ("abc\na|bc", "cursorUp", "a|bc\nabc"),
        ("a|bc", "cursorUp", "|abc"),
        ("a|bc", "cursorDown", "abc|"),
        ("abc|\nx", "cursorDown", "abc\nx|"),
        ("x\n\tab|", "cursorUp", "x|\n\tab"),
        ("ab|\n漢字", "cursorDown", "ab\n漢|字"),
        ("a[b\nc|d", "cursorUp", "|ab\ncd"),
        ("xy\na[b\nc|d", "cursorUp", "x|y\nab\ncd"),
        ("a[b\nc|d\nef", "cursorDown", "ab\ncd\ne|f"),
        ("a|b\ncd", "cursorDownSelect", "a[b\nc|d"),
        ("abc|\nx\nabcd", "cursorDown cursorDown", "abc\nx\nabc|d"),
        (
            "a|bc\nx\nabcd",
            "cursorEnd cursorDown cursorDown",
            "abc\nx\nabcd|",
        ),
        // Height 3 pages by 2 lines.
        ("a|\nb\nc\nd", "cursorPageDown", "a\nb\nc|\nd"),
        ("a\nb\nc\nd|", "cursorPageUp", "a\nb|\nc\nd"),
        ("a|\nb", "cursorPageDown", "a\nb|"),
    ]);
}

#[test]
fn undo_and_redo() {
    check(&[
        ("|", "type:a type:b type:c undo", "|"),
        // A space after a word starts a new undo step; the next word joins it.
        ("|", "type:a type:␣ type:b undo", "a|"),
        // Two spaces split again.
        ("|", "type:a type:␣ type:␣ type:b undo", "a  |"),
        ("|", "type:a cursorLeft type:b undo", "|a"),
        ("a|", "deleteLeft deleteLeft undo", "a|"),
        ("ab|", "type:c deleteLeft undo", "abc|"),
        ("|", "type:a undo redo", "a|"),
        ("[ab|", "type:x undo", "[ab|"),
        ("a|b|", "type:x undo", "a|b|"),
        ("|", "type:a type:\n type:b undo", "a|"),
        ("|", "undo redo", "|"),
    ]);
}

#[test]
fn dirty_follows_undo_to_the_saved_state() {
    let mut editor = editor_from(language::PLAINTEXT, "|");

    assert!(!editor.is_dirty());

    step(&mut editor, "type:a");

    assert!(editor.is_dirty());

    step(&mut editor, "undo");

    assert!(!editor.is_dirty());

    step(&mut editor, "type:a");

    editor.push_undo_stop();

    editor.mark_saved(editor.version());

    step(&mut editor, "type:b");

    assert!(editor.is_dirty());

    step(&mut editor, "undo");

    assert!(!editor.is_dirty(), "back at the saved text");
}

#[test]
fn read_only_refuses_edits() {
    let path = std::env::temp_dir().join(format!("tvscode-ro-{}.txt", std::process::id()));

    std::fs::write(&path, b"\xFFx").unwrap();

    let mut editor = Editor::new(Buffer::load(&path).unwrap());

    assert!(editor.type_text("a").is_err());

    assert!(editor.delete_right().is_err());

    assert_eq!(editor.text().to_string(), "\u{FFFD}x");

    assert!(!editor.is_dirty());
}

#[test]
fn multi_cursor() {
    check(&[
        ("a|b\ncd", "editor.action.insertCursorBelow", "a|b\nc|d"),
        ("ab\nc|d", "editor.action.insertCursorAbove", "a|b\nc|d"),
        ("a|b", "editor.action.insertCursorAbove", "a|b"),
        (
            "[ab\ncd|\nef",
            "editor.action.insertCursorAtEndOfEachLineSelected",
            "ab|\ncd|\nef",
        ),
        ("a|b|c", "removeSecondaryCursors", "a|bc"),
        ("[ab| [c|", "cancelSelection", "ab| c|"),
        ("|abc", "cursorRight cursorRight cursorUndo", "a|bc"),
        ("|abc", "cursorRight cursorUndo cursorRedo", "a|bc"),
    ]);
}

#[test]
fn find_match_selection() {
    let add = "editor.action.addSelectionToNextFindMatch";

    let skip = "editor.action.moveSelectionToNextFindMatch";

    let all = "editor.action.selectHighlights";

    check(&[
        ("fo|o bar foo", add, "[foo| bar foo"),
        ("fo|o bar foo", &format!("{add} {add}"), "[foo| bar [foo|"),
        // Started from a cursor: whole word and case sensitive.
        (
            "fo|o food Foo foo",
            &format!("{add} {add}"),
            "[foo| food Foo [foo|",
        ),
        // Started from a selection: neither.
        ("[ab| xAB", add, "[ab| x[AB|"),
        // Wraps around to the start.
        ("foo [foo|", add, "[foo| [foo|"),
        (
            "fo|o foo foo",
            &format!("{add} {add} {skip}"),
            "[foo| foo [foo|",
        ),
        ("fo|o x foo xfoo", all, "[foo| x [foo| xfoo"),
        ("|  ", add, "|  "),
    ]);
}

#[test]
fn column_selection() {
    let right = "cursorColumnSelectRight";

    let down = "cursorColumnSelectDown";

    check(&[
        (
            "|abc\nde\nfghi",
            &format!("{right} {right} {down} {down}"),
            "[ab|c\n[de|\n[fg|hi",
        ),
        // Lines too short for the box are skipped.
        (
            "ab|cd\nx\nabcd",
            &format!("{right} {down} {down}"),
            "ab[c|d\nx\nab[c|d",
        ),
        // Leaving column mode and coming back starts a new box.
        ("|ab\ncd", &format!("{down} cursorRight {down}"), "ab\nc|d"),
    ]);
}

#[test]
fn line_operations() {
    check(&[
        ("a|\nb\nc", "editor.action.moveLinesDownAction", "b\na|\nc"),
        ("a\nb|\nc", "editor.action.moveLinesUpAction", "b|\na\nc"),
        ("a\nb|", "editor.action.moveLinesUpAction", "b|\na"),
        ("a\nb|", "editor.action.moveLinesDownAction", "a\nb|"),
        (
            "[a\nb|\nc",
            "editor.action.moveLinesDownAction",
            "c\n[a\nb|",
        ),
        ("a|\nb", "editor.action.copyLinesDownAction", "a\na|\nb"),
        ("a|\nb", "editor.action.copyLinesUpAction", "a|\na\nb"),
        (
            "a|\nb|",
            "editor.action.copyLinesDownAction",
            "a\na|\nb\nb|",
        ),
        ("a\nb|c\nd", "editor.action.deleteLines", "a\nd|"),
        ("a\nb|", "editor.action.deleteLines", "a|"),
        ("a|", "editor.action.deleteLines", "|"),
        ("  a|b\n", "editor.action.insertLineAfter", "  ab\n  |\n"),
        ("  a|b\n", "editor.action.insertLineBefore", "  |\n  ab\n"),
        ("a|\n  b\n", "editor.action.joinLines", "a| b\n"),
        ("[a\nb\nc|\n", "editor.action.joinLines", "[a b c|\n"),
        ("a|b\ncd", "expandLineSelection", "[ab\n|cd"),
        (
            "a|b\ncd",
            "expandLineSelection expandLineSelection",
            "[ab\ncd|",
        ),
    ]);
}

#[test]
fn indentation() {
    check(&[
        ("a|\n", "editor.action.indentLines", "    a|\n"),
        ("a|\n", "tab", "a   |\n"),
        ("[a\nb|\n", "tab", "[    a\n    b|\n"),
        ("[a\n\nb|\n", "tab", "[    a\n\n    b|\n"),
        // Outdents to the previous tab stop (4, detected from the first line).
        ("    x\n      a|\n", "outdent", "    x\n    a|\n"),
        ("  a|\n", "editor.action.outdentLines", "a|\n"),
        ("\ta|\n", "outdent", "a|\n"),
    ]);

    let mut editor = editor_from(language::PLAINTEXT, "\tx\na|\n");

    assert!(!editor.insert_spaces, "detected tabs");

    step(&mut editor, "tab");

    assert_eq!(render(&editor), "\tx\na\t|\n");
}

#[test]
fn comments() {
    check_in(
        rust(),
        &[
            ("  a|\n  b\n", "editor.action.commentLine", "  // a|\n  b\n"),
            ("  // a|\n", "editor.action.commentLine", "  a|\n"),
            (
                "[  a\n    b|\n",
                "editor.action.commentLine",
                "[  // a\n  //   b|\n",
            ),
            (
                "[a\n\nb|\n",
                "editor.action.commentLine",
                "[// a\n\n// b|\n",
            ),
            (
                "// a|\nb\n",
                "editor.action.addCommentLine",
                "// // a|\nb\n",
            ),
            ("// a|\n", "editor.action.removeCommentLine", "a|\n"),
            ("[ab|\n", "editor.action.blockComment", "/* [ab| */\n"),
            ("[/* ab */|\n", "editor.action.blockComment", "[ab|\n"),
        ],
    );

    check(&[("a|\n", "editor.action.commentLine", "a|\n")]);
}

#[test]
fn case_trim_and_sort() {
    check(&[
        ("[ab|", "editor.action.transformToUppercase", "[AB|"),
        ("fo|o bar", "editor.action.transformToUppercase", "FO|O bar"),
        ("[AB|", "editor.action.transformToLowercase", "[ab|"),
        (
            "[hello wORLD don't|",
            "editor.action.transformToTitlecase",
            "[Hello WORLD Don't|",
        ),
        (
            "a  \nb|\t\n",
            "editor.action.trimTrailingWhitespace",
            "a\nb|\n",
        ),
        ("c\nB\na|", "editor.action.sortLinesAscending", "a\nB\nc|"),
        (
            "[a\nc\nb|\nz",
            "editor.action.sortLinesDescending",
            "[c\nb\na|\nz",
        ),
    ]);
}

#[test]
fn expand_and_shrink_selection() {
    let expand = "editor.action.smartSelect.expand";

    let shrink = "editor.action.smartSelect.shrink";

    check(&[
        ("fo|o bar\n", expand, "[foo| bar\n"),
        ("fo|o bar\n", &format!("{expand} {expand}"), "[foo bar|\n"),
        (
            "fo|o bar\n",
            &format!("{expand} {expand} {expand}"),
            "[foo bar\n|",
        ),
        (
            "fo|o bar\n",
            &format!("{expand} {expand} {shrink}"),
            "[foo| bar\n",
        ),
    ]);
}

#[test]
fn clipboard() {
    let mut editor = editor_from(language::PLAINTEXT, "a|b\ncd\n");

    let line = editor.copy();

    assert_eq!(
        line,
        ClipboardData {
            text: "ab\n".into(),
            parts: None,
            whole_line: true
        }
    );

    // Whole lines paste above the cursor's line.
    let mut target = editor_from(language::PLAINTEXT, "x|y\n");

    target.paste(&line.text, Some(&line)).unwrap();

    assert_eq!(render(&target), "ab\nx|y\n");

    // Cut of an empty selection removes the line.
    editor.cut().unwrap();

    assert_eq!(render(&editor), "c|d\n");

    // One part per cursor when the counts match.
    let multi = editor_from(language::PLAINTEXT, "[a| [b|\n").copy();

    assert_eq!(multi.parts, Some(vec!["a".into(), "b".into()]));

    let mut target = editor_from(language::PLAINTEXT, "x| y|\n");

    target.paste(&multi.text, Some(&multi)).unwrap();

    assert_eq!(render(&target), "xa| yb|\n");

    // Plain text with one line per cursor is spread too.
    let mut target = editor_from(language::PLAINTEXT, "a|\nb|\n");

    target.paste("1\n2", None).unwrap();

    assert_eq!(render(&target), "a1|\nb2|\n");

    // Otherwise every cursor gets the whole text, with line endings converted.
    let mut target = editor_from(language::PLAINTEXT, "a|\r\nb|\r\n");

    target.paste("1\n2\n3", None).unwrap();

    assert_eq!(render(&target), "a1\r\n2\r\n3|\r\nb1\r\n2\r\n3|\r\n");

    // A paste is one undo step.
    target.undo().unwrap();

    assert_eq!(render(&target), "a|\r\nb|\r\n");
}

/// The keystroke budget's worst case: one character typed at 1,000 cursors.
#[test]
fn thousand_cursors() {
    let text = "line\n".repeat(1000);

    let mut editor = Editor::new(Buffer::from_text(&text));

    let ranges = (0..1000).map(|i| Range::cursor(i * 5 + 4)).collect();

    editor.set_selection(Selection::new(ranges, 0));

    editor.type_text("x").unwrap();

    assert_eq!(editor.text().to_string(), "linex\n".repeat(1000));

    editor.undo().unwrap();

    assert_eq!(editor.text().to_string(), text);

    assert_eq!(editor.selection().ranges().len(), 1000);
}

/// Two views of one buffer: each keeps its own cursors, and edits in one move the other's.
#[test]
fn views_share_the_buffer() {
    let mut editor = editor_from(language::PLAINTEXT, "ab|c");

    let first = editor.view_id();

    let second = editor.add_view();

    assert!(editor.activate_view(second));

    step(&mut editor, "cursorHome");

    assert!(editor.activate_view(first));

    assert_eq!(render(&editor), "ab|c");

    step(&mut editor, "type:xy");

    assert!(editor.activate_view(second));

    assert_eq!(render(&editor), "|abxyc");

    step(&mut editor, "type:>");

    assert!(editor.activate_view(first));

    assert_eq!(render(&editor), ">abxy|c");

    editor.remove_view(first);

    assert_eq!(editor.view_id(), second);

    assert_eq!(editor.view_count(), 1);

    assert!(!editor.activate_view(first));
}

/// A reload applies the disk's text as one undoable edit and counts as saved.
#[test]
fn reload_is_an_undoable_edit() {
    let mut editor = editor_from(language::PLAINTEXT, "one\ntw|o\n");

    let new = Buffer::from_text("one\nTWO\nthree\n");

    let change = crate::change::diff(editor.text(), new.text());

    assert!(editor.reload(new, change, editor.version()));

    assert_eq!(editor.text().to_string(), "one\nTWO\nthree\n");

    assert!(!editor.is_dirty());

    step(&mut editor, "undo");

    assert_eq!(render(&editor), "one\ntw|o\n");

    assert!(editor.is_dirty());

    // A reload computed for an older version is dropped.
    let stale = Buffer::from_text("x");

    assert!(!editor.reload(stale, None, editor.version() + 100));

    assert_eq!(editor.text().to_string(), "one\ntwo\n");
}

#[test]
fn syntax_aware_selection_and_brackets() {
    let expand = "editor.action.smartSelect.expand";

    let jump = "editor.action.jumpToBracket";

    check_in(
        rust(),
        &[
            // Word, then the call's arguments, then the call, ...
            (
                "fn a() { f(x|y, z); }\n",
                expand,
                "fn a() { f([xy|, z); }\n",
            ),
            (
                "fn a() { f(x|y, z); }\n",
                &format!("{expand} {expand}"),
                "fn a() { f[(xy, z)|; }\n",
            ),
            (
                "fn a() { f(x|y, z); }\n",
                &format!("{expand} {expand} {expand}"),
                "fn a() { [f(xy, z)|; }\n",
            ),
            // On a bracket, to its partner and back; inside, to the enclosing opening bracket.
            ("fn a() |{ x }\n", jump, "fn a() { x |}\n"),
            ("fn a() { x |}\n", jump, "fn a() |{ x }\n"),
            ("fn a() { x| }\n", jump, "fn a() |{ x }\n"),
        ],
    );
}

#[test]
fn folding_hides_lines_from_view_and_movement() {
    let text = "fn a() {\n    if x {\n        y();\n    }\n}\nfn b() {\n    z();\n}\n";

    // Cursor on line 2 (`y();`).
    let mut editor = editor_from(rust(), &text.replacen("y()", "|y()", 1));

    editor.view.height = 10;

    let visible = |e: &Editor| e.visible_lines(0, 20);

    // The innermost region, `if x { ... }`, folds; the cursor moves to its header line.
    step(&mut editor, "editor.fold");

    assert_eq!(visible(&editor), [0, 1, 3, 4, 5, 6, 7, 8]);

    assert_eq!(editor.cursor_position().0, 1);

    assert!(editor.is_folded(1));

    // Down skips the hidden line.
    step(&mut editor, "cursorDown");

    assert_eq!(editor.cursor_position().0, 3);

    step(&mut editor, "cursorUp");

    assert_eq!(editor.cursor_position().0, 1);

    step(&mut editor, "editor.unfold");

    assert_eq!(visible(&editor), (0..=8).collect::<Vec<_>>());

    // Level 1 folds both functions; typing above a fold moves it.
    step(&mut editor, "editor.foldAll");

    assert_eq!(visible(&editor), [0, 4, 5, 7, 8]);

    step(&mut editor, "cursorTop");

    step(&mut editor, "type:\n");

    assert_eq!(visible(&editor), [0, 1, 5, 6, 8, 9]);

    // A selection landing inside a fold opens it.
    editor.select(Selection::single(editor.text().line_to_char(3)));

    assert!(!editor.is_hidden(3));

    step(&mut editor, "editor.unfoldAll");

    // Regions holding a cursor stay open.
    step(&mut editor, "editor.foldLevel2");

    assert_eq!(visible(&editor), (0..=9).collect::<Vec<_>>());

    step(&mut editor, "cursorTop");

    step(&mut editor, "editor.foldLevel2");

    assert_eq!(
        visible(&editor),
        [0, 1, 2, 4, 5, 6, 7, 8, 9],
        "only `if x`, at level 2"
    );
}

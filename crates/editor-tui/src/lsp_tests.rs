//! Language server features against a fake server: the test reads what the app sends from the
//! server's channel and answers with `Msg::Lsp`, as the reader thread would.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use editor_core::Buffer;
use serde_json::{Value, json};

use crate::app::{App, Dispatcher, Effect, Job, Msg};
use crate::lsp::{Event, Outgoing, State};

struct Fake {
    rx: Receiver<Outgoing>,
    server: usize,
    generation: u64,
}

impl Fake {
    /// Everything sent since the last call.
    fn sent(&self) -> Vec<Value> {
        self.rx.try_iter().map(Outgoing::into_json).collect()
    }

    fn methods(&self) -> Vec<String> {
        self.sent()
            .iter()
            .map(|m| m["method"].as_str().unwrap_or("(response)").to_string())
            .collect()
    }

    fn send(&self, app: &mut App, msg: Value) {
        app.handle(Msg::Lsp {
            server: self.server,
            generation: self.generation,
            event: Event::Message(msg),
        });
    }

    /// Answers the last request sent with `method`, returning it.
    fn answer(&self, app: &mut App, method: &str, result: Value) -> Value {
        let request = self
            .sent()
            .into_iter()
            .rev()
            .find(|m| m["method"] == method)
            .unwrap_or_else(|| panic!("no {method} request"));

        self.send(
            app,
            json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }),
        );

        request
    }
}

fn path() -> PathBuf {
    std::env::temp_dir()
        .join("tvscode-lsp-test")
        .join("main.rs")
}

fn uri() -> String {
    editor_core::lsp::path_to_uri(&path())
}

/// The server process the app asked to start.
fn launched(app: &mut App) -> Fake {
    let launch = app
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::Job(Job::Server(l)) => Some(l),
            _ => None,
        })
        .expect("a server launch");

    Fake {
        rx: launch.rx,
        server: launch.server,
        generation: launch.generation,
    }
}

const CAPABILITIES: &str = r#"{
    "positionEncoding": "utf-8",
    "textDocumentSync": { "change": 2, "openClose": true, "save": {} },
    "completionProvider": { "triggerCharacters": ["."] },
    "signatureHelpProvider": { "triggerCharacters": ["("] },
    "hoverProvider": true,
    "definitionProvider": true,
    "referencesProvider": true,
    "renameProvider": true,
    "documentFormattingProvider": true,
    "workspaceSymbolProvider": true
}"#;

/// A Rust file open in a ready server.
fn ready(text: &str) -> (App, Dispatcher, Fake) {
    let mut app = App::with_buffer(path(), Buffer::from_text(text));

    // Loading started a server whose launch `with_buffer` dropped; start over.
    app.lsp = Default::default();

    app.after_change();

    let fake = launched(&mut app);

    let capabilities: Value = serde_json::from_str(CAPABILITIES).unwrap_or_default();

    let init = fake.answer(
        &mut app,
        "initialize",
        json!({ "capabilities": capabilities }),
    );

    assert_eq!(
        init["params"]["capabilities"]["general"]["positionEncodings"][0],
        "utf-8"
    );

    (app, Dispatcher::with_defaults(), fake)
}

fn text(app: &App) -> String {
    app.active_editor()
        .map(|e| e.text().to_string())
        .unwrap_or_default()
}

fn head(app: &App) -> usize {
    app.active_editor()
        .map_or(0, |e| e.selection().primary().head)
}

#[test]
fn opens_and_syncs_documents() {
    let (mut app, d, fake) = ready("fn main() {}\n");

    let sent = fake.sent();

    assert_eq!(sent[0]["method"], "initialized");

    assert_eq!(sent[1]["method"], "textDocument/didOpen");

    assert_eq!(sent[1]["params"]["textDocument"]["languageId"], "rust");

    assert_eq!(sent[1]["params"]["textDocument"]["text"], "fn main() {}\n");

    assert_eq!(app.lsp.servers[0].state, State::Ready);

    d.run(&mut app, "cursorEnd", None);

    d.run(&mut app, "type", Some(&json!({ "text": "é" })));

    let change = fake
        .sent()
        .into_iter()
        .find(|m| m["method"] == "textDocument/didChange")
        .unwrap_or_default();

    assert_eq!(change["params"]["textDocument"]["version"], 2);

    // UTF-8 positions, as the server chose.
    assert_eq!(
        change["params"]["contentChanges"][0],
        json!({
            "range": { "start": { "line": 0, "character": 12 }, "end": { "line": 0, "character": 12 } },
            "text": "é",
        })
    );
}

#[test]
fn diagnostics_show_and_navigate() {
    let (mut app, d, fake) = ready("let a = 1;\nlet b = 2;\n");

    fake.send(
        &mut app,
        json!({ "jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
            "uri": uri(),
            "diagnostics": [
                { "range": { "start": { "line": 1, "character": 4 }, "end": { "line": 1, "character": 5 } },
                  "severity": 2, "message": "unused b", "source": "rustc" },
                { "range": { "start": { "line": 0, "character": 4 }, "end": { "line": 0, "character": 5 } },
                  "severity": 1, "message": "bad a" },
            ],
        } }),
    );

    assert_eq!(app.problem_counts(), (1, 1));

    let markers = app
        .active_editor()
        .map(|e| e.markers().to_vec())
        .unwrap_or_default();

    assert_eq!(
        markers.iter().map(|m| (m.start, m.end)).collect::<Vec<_>>(),
        [(4, 5), (15, 16)]
    );

    // Errors first in the Problems view.
    let rows = app.problem_rows();

    assert!(matches!(&rows[1], crate::locations::Row::Item { label, .. } if label == "bad a"));

    // F8 goes to the next problem and shows its message.
    d.run(&mut app, "editor.action.marker.nextInFiles", None);

    assert_eq!(head(&app), 4);

    assert_eq!(
        app.assist.popup.as_ref().map(|p| p.lines[0].clone()),
        Some("bad a".to_string())
    );

    d.run(&mut app, "editor.action.marker.nextInFiles", None);

    assert_eq!(head(&app), 15);

    // Moving the cursor closes the message; edits move the markers.
    d.run(&mut app, "cursorTop", None);

    assert!(app.assist.popup.is_none());

    d.run(&mut app, "type", Some(&json!({ "text": "//" })));

    let first = app.active_editor().map(|e| e.markers()[0].start);

    assert_eq!(first, Some(6));
}

#[test]
fn completion_inserts_snippets() {
    let (mut app, d, fake) = ready("\n");

    fake.sent();

    // Typing a word asks for completions.
    d.run(&mut app, "type", Some(&json!({ "text": "pr" })));

    fake.answer(
        &mut app,
        "textDocument/completion",
        json!({ "isIncomplete": false, "items": [
            { "label": "print", "kind": 3 },
            { "label": "println!", "kind": 3, "insertTextFormat": 2, "insertText": "println!(\"${1:fmt}\")$0",
              "sortText": "0" },
            { "label": "other" },
        ] }),
    );

    let shown = |app: &App| {
        app.assist.suggest.as_ref().map_or(Vec::new(), |s| {
            s.shown
                .iter()
                .map(|&i| s.items[i].label.clone())
                .collect::<Vec<_>>()
        })
    };

    assert_eq!(shown(&app), ["println!", "print"]);

    // Typing more filters without asking again.
    d.run(&mut app, "type", Some(&json!({ "text": "i" })));

    assert_eq!(shown(&app), ["println!", "print"]);

    assert!(
        !fake
            .methods()
            .contains(&"textDocument/completion".to_string())
    );

    d.run(&mut app, "acceptSelectedSuggestion", None);

    assert_eq!(text(&app), "println!(\"fmt\")\n");

    // The placeholder is selected; Tab goes on to the end.
    let selected = app.active_editor().map(|e| {
        let r = e.selection().primary();

        (r.start(), r.end())
    });

    assert_eq!(selected, Some((10, 13)));

    assert!(app.context().get("inSnippetMode") == Some(&json!(true)));

    d.run(&mut app, "jumpToNextSnippetPlaceholder", None);

    assert_eq!(head(&app), 15);

    assert!(app.assist.suggest.is_none());
}

#[test]
fn trigger_characters_and_stale_answers() {
    let (mut app, d, fake) = ready("x\n");

    d.run(&mut app, "cursorEnd", None);

    fake.sent();

    d.run(&mut app, "type", Some(&json!({ "text": "." })));

    let request = fake
        .sent()
        .into_iter()
        .find(|m| m["method"] == "textDocument/completion")
        .unwrap_or_default();

    assert_eq!(request["params"]["context"]["triggerCharacter"], ".");

    // The cursor moved before the answer: it is dropped.
    d.run(&mut app, "cursorHome", None);

    fake.send(
        &mut app,
        json!({ "jsonrpc": "2.0", "id": request["id"], "result": [{ "label": "len" }] }),
    );

    assert!(app.assist.suggest.is_none());

    // Hover answers for an older text are dropped too.
    d.run(&mut app, "editor.action.showHover", None);

    d.run(&mut app, "type", Some(&json!({ "text": "y" })));

    fake.answer(
        &mut app,
        "textDocument/hover",
        json!({ "contents": "docs" }),
    );

    assert!(app.assist.popup.is_none());
}

#[test]
fn definition_rename_and_format() {
    let (mut app, d, fake) = ready("fn a() {}\nfn b() { a(); }\n");

    // Go to definition in the same file.
    d.run(&mut app, "cursorDown", None);

    d.run(&mut app, "editor.action.revealDefinition", None);

    fake.answer(
        &mut app,
        "textDocument/definition",
        json!([{ "uri": uri(), "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 4 } } }]),
    );

    assert_eq!(head(&app), 3);

    // Rename asks for a name, then applies the server's edit.
    d.run(&mut app, "editor.action.rename", None);

    assert!(app.quick_input.is_some());

    if let Some(q) = &mut app.quick_input
        && let Some(input) = &mut q.input
    {
        let _ = input.type_text("z");
    }

    d.run(&mut app, "quickInput.accept", None);

    let request = fake.answer(
        &mut app,
        "textDocument/rename",
        json!({ "changes": { uri(): [
            { "range": { "start": { "line": 0, "character": 3 }, "end": { "line": 0, "character": 4 } }, "newText": "z" },
            { "range": { "start": { "line": 1, "character": 9 }, "end": { "line": 1, "character": 10 } }, "newText": "z" },
        ] } }),
    );

    assert_eq!(request["params"]["newName"], "z");

    assert_eq!(text(&app), "fn z() {}\nfn b() { z(); }\n");

    // One undo step.
    d.run(&mut app, "undo", None);

    assert_eq!(text(&app), "fn a() {}\nfn b() { a(); }\n");

    d.run(&mut app, "editor.action.formatDocument", None);

    fake.answer(
        &mut app,
        "textDocument/formatting",
        json!([{ "range": { "start": { "line": 1, "character": 8 }, "end": { "line": 1, "character": 9 } }, "newText": "\n    " }]),
    );

    assert_eq!(text(&app), "fn a() {}\nfn b() {\n    a(); }\n");
}

#[test]
fn crashed_servers_restart_a_few_times() {
    let (mut app, _d, mut fake) = ready("x\n");

    for crash in 1..=5 {
        app.handle(Msg::Lsp {
            server: fake.server,
            generation: fake.generation,
            event: Event::Exited(Ok(())),
        });

        if crash < 5 {
            assert_eq!(app.lsp.servers[0].state, State::Starting, "crash {crash}");

            assert!(app.status.contains("restarting"), "{}", app.status);

            fake = launched(&mut app);

            assert_eq!(fake.generation, crash + 1);

            // Messages from the old process are ignored.
            app.handle(Msg::Lsp {
                server: fake.server,
                generation: crash,
                event: Event::Exited(Ok(())),
            });

            assert_eq!(app.lsp.servers[0].state, State::Starting);

            fake.answer(&mut app, "initialize", json!({ "capabilities": {} }));

            assert_eq!(app.lsp.servers[0].state, State::Ready);
        }
    }

    assert_eq!(app.lsp.servers[0].state, State::Stopped);

    assert!(
        app.status.contains("will not be restarted"),
        "{}",
        app.status
    );
}

#[test]
fn missing_servers_are_quietly_unused() {
    let mut app = App::with_buffer(path(), Buffer::from_text("x"));

    app.lsp = Default::default();

    app.after_change();

    let fake = launched(&mut app);

    app.handle(Msg::Lsp {
        server: fake.server,
        generation: fake.generation,
        event: Event::Exited(Err("rust-analyzer not found".into())),
    });

    assert_eq!(app.lsp.servers[0].state, State::Stopped);

    assert_eq!(app.status, "");

    // No second attempt for the same document.
    app.after_change();

    assert!(
        !app.take_effects()
            .iter()
            .any(|e| matches!(e, Effect::Job(Job::Server(_))))
    );
}

#[test]
fn server_requests_are_answered() {
    let (mut app, _d, fake) = ready("x\n");

    fake.sent();

    fake.send(
        &mut app,
        json!({ "jsonrpc": "2.0", "id": 7, "method": "workspace/configuration",
                "params": { "items": [{ "section": "rust-analyzer" }] } }),
    );

    fake.send(
        &mut app,
        json!({ "jsonrpc": "2.0", "id": 8, "method": "unknown/thing" }),
    );

    let replies = fake.sent();

    assert_eq!(
        replies[0],
        json!({ "jsonrpc": "2.0", "id": 7, "result": [null] })
    );

    assert_eq!(replies[1]["error"]["code"], -32601);
}

#[test]
fn references_and_workspace_symbols() {
    let (mut app, d, fake) = ready("fn a() {}\na();\n");

    let other = path().with_file_name("other.rs");

    let range = |line: u32, start: u32| json!({ "start": { "line": line, "character": start }, "end": { "line": line, "character": start + 1 } });

    d.run(&mut app, "references-view.findReferences", None);

    fake.answer(
        &mut app,
        "textDocument/references",
        json!([
            { "uri": uri(), "range": range(0, 3) },
            { "uri": editor_core::lsp::path_to_uri(&other), "range": range(4, 2) },
            { "uri": uri(), "range": range(1, 0) },
        ]),
    );

    assert_eq!(app.side_view, crate::app::SideView::References);

    // Lines of the file that is not open are read off the UI thread.
    let read = app.take_effects().into_iter().find_map(|e| match e {
        Effect::Job(Job::ReadLines { generation, wanted }) => Some((generation, wanted)),
        _ => None,
    });

    let (generation, wanted) = read.unwrap_or_default();

    assert_eq!(wanted, vec![(other.clone(), vec![4])]);

    app.handle(Msg::LinesRead {
        generation,
        lines: vec![(other.clone(), 4, "  a(1);".into())],
    });

    let labels: Vec<String> = app
        .reference_rows()
        .iter()
        .map(|r| match r {
            crate::locations::Row::File { count, .. } => format!("file {count}"),
            crate::locations::Row::Item {
                label, highlight, ..
            } => format!("{label} {highlight:?}"),
        })
        .collect();

    assert_eq!(
        labels,
        [
            "file 2",
            "fn a() {} Some((3, 4))",
            "a(); Some((0, 1))",
            "file 1",
            "a(1); Some((0, 1))"
        ]
    );

    // Enter on the second result goes there.
    d.run(&mut app, "list.focusDown", None);

    d.run(&mut app, "list.select", None);

    assert_eq!(head(&app), 10);

    // `#` in quick open asks the server.
    d.run(&mut app, "workbench.action.showAllSymbols", None);

    if let Some(p) = &mut app.picker {
        let _ = p.input.type_text("ma");
    }

    d.run(&mut app, "cursorEnd", None);

    let request = fake.answer(
        &mut app,
        "workspace/symbol",
        json!([{ "name": "main", "kind": 12, "location": { "uri": uri(), "range": range(1, 0) } }]),
    );

    assert_eq!(request["params"]["query"], "ma");

    let rows = app
        .picker
        .as_mut()
        .map(|p| p.rows(0, 5))
        .unwrap_or_default();

    assert_eq!(rows.len(), 1);

    assert_eq!(rows[0].entry.label, "main");
}

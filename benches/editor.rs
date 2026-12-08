//! Benchmarks for the performance budget in README.md.
//! Large-file benches use `target/testfiles` from the `gen_test_files` example and skip when it is missing.

#![allow(clippy::unwrap_used)]

use std::hint::black_box;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use editor_core::{Buffer, Range, Selection};
use editor_tui::app::{App, Dispatcher, Effect, Job, Msg};
use editor_tui::explorer::{self, Child, Explorer};
use editor_tui::grid::Screen;
use editor_tui::picker::{Picker, Sources};
use editor_tui::render;

const LINE: &str = "    let value = compute(index, &mut state); // some typical source text\n";

fn test_file(name: &str) -> Option<PathBuf> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/testfiles")
        .join(name);

    if path.exists() {
        Some(path)
    } else {
        eprintln!(
            "skipped: {} missing, run the gen_test_files example",
            path.display()
        );

        None
    }
}

fn app_with(text: &str) -> App {
    App::with_buffer(PathBuf::from("bench.txt"), Buffer::from_text(text))
}

fn startup(c: &mut Criterion) {
    let text = LINE.repeat(1024 / LINE.len());

    c.bench_function("startup/keymap", |b| {
        b.iter(|| black_box(Dispatcher::with_defaults()))
    });

    // Parse the keymap, then build and paint the first frame.
    c.bench_function("startup/first_paint", |b| {
        b.iter(|| {
            let dispatcher = Dispatcher::with_defaults();

            let mut app = app_with(&text);

            let mut screen = Screen::new(200, 60);

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

            black_box((screen, dispatcher))
        })
    });
}

fn edit_latency(c: &mut Criterion) {
    let text = LINE.repeat(10 * 1024 * 1024 / LINE.len());

    let mut app = app_with(&text);

    let editor = app.active_editor_mut().unwrap();

    let middle = editor.text().line_to_char(editor.text().len_lines() / 2) + 10;

    editor.set_selection(Selection::new(vec![Range::cursor(middle)], 0));

    let mut screen = Screen::new(200, 60);

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    // Alternate typing and backspace so the line does not grow across iterations.
    let keys = [
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    ];

    let mut i = 0;

    let mut dispatcher = Dispatcher::with_defaults();

    // Keystroke to frame written: handle the key, render, diff and write.
    c.bench_function("edit/keystroke_10mb", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });

    // The same keystroke with a cursor on each of 1,000 lines.
    let mut app = app_with(&LINE.repeat(1000));

    let editor = app.active_editor_mut().unwrap();

    let cursors = (0..1000)
        .map(|line| Range::cursor(editor.text().line_to_char(line) + 10))
        .collect();

    editor.set_selection(Selection::new(cursors, 0));

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    c.bench_function("edit/keystroke_1000_cursors", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });
}

/// Typing in a 10 MB file open in a language server that has stopped reading: every keystroke
/// sends an edit and asks for completions, which must not slow typing down.
fn stuck_server(c: &mut Criterion) {
    let text = LINE.repeat(10 * 1024 * 1024 / LINE.len());

    let mut app = App::with_buffer(PathBuf::from("bench.rs"), Buffer::from_text(&text));

    // `with_buffer` dropped the launch of the server it started; start over.
    app.lsp = Default::default();

    // Any message brings the servers up to date.
    app.handle(Msg::Tick);

    let launch = app
        .take_effects()
        .into_iter()
        .find_map(|e| match e {
            Effect::Job(Job::Server(l)) => Some(l),
            _ => None,
        })
        .unwrap();

    // The server reads `initialize` and answers, then reads nothing more.
    let init = launch.rx.recv().unwrap().into_json();

    let capabilities = serde_json::json!({
        "textDocumentSync": 2,
        "completionProvider": { "triggerCharacters": ["."] },
    });

    app.handle(Msg::Lsp {
        server: launch.server,
        generation: launch.generation,
        event: editor_tui::lsp::Event::Message(serde_json::json!({
            "jsonrpc": "2.0", "id": init["id"], "result": { "capabilities": capabilities },
        })),
    });

    let editor = app.active_editor_mut().unwrap();

    let middle = editor.text().line_to_char(editor.text().len_lines() / 2) + 10;

    editor.set_selection(Selection::new(vec![Range::cursor(middle)], 0));

    let mut screen = Screen::new(200, 60);

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    let keys = [
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    ];

    let mut i = 0;

    let mut dispatcher = Dispatcher::with_defaults();

    c.bench_function("edit/keystroke_10mb_stuck_server", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });

    // Keep the channel open, as a live but stuck process would.
    drop(launch.rx);
}

/// One 10 MB line, like minified code, with the cursor near its end.
fn long_line(c: &mut Criterion) {
    let text = "{\"key\": [1, 2, 3], \"name\": \"value\"}, ".repeat(10 * 1024 * 1024 / 40);

    let mut app = app_with(&text);

    let editor = app.active_editor_mut().unwrap();

    let near_end = editor.text().len_chars() - 100;

    editor.set_selection(Selection::new(vec![Range::cursor(near_end)], 0));

    let mut screen = Screen::new(200, 60);

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    let keys = [
        KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    ];

    let mut i = 0;

    let mut dispatcher = Dispatcher::with_defaults();

    c.bench_function("edit/keystroke_10mb_line", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });

    // The same line as parsed, highlighted JSON: highlights stay near the cursor, so an edit
    // maps a bounded number of spans.
    let mut app = App::with_buffer(
        PathBuf::from("a.json"),
        Buffer::from_text(&format!("[{text}]")),
    );

    app.active_editor_mut()
        .unwrap()
        .set_selection(Selection::new(vec![Range::cursor(near_end)], 0));

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    parse_now(&mut app);

    assert!(!app.active_editor().unwrap().syntax().spans().is_empty());

    c.bench_function("edit/keystroke_json_10mb_line_highlighted", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

            app.request_syntax();

            black_box(app.take_effects().len());
        })
    });
}

fn large_file(c: &mut Criterion) {
    let Some(path) = test_file("1gb.txt") else {
        return;
    };

    let mut group = c.benchmark_group("open");

    group
        .sample_size(10)
        .measurement_time(Duration::from_secs(20));

    group.bench_function("large_file_1gb", |b| {
        b.iter(|| black_box(Buffer::load(&path).unwrap()))
    });

    group.finish();

    // Scrolling: page down through the loaded file, one frame each.
    let mut app = app_with("");

    app.active_editor_mut()
        .unwrap()
        .replace_buffer(Buffer::load(&path).unwrap());

    let mut screen = Screen::new(200, 60);

    let page_down = KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE);

    let mut dispatcher = Dispatcher::with_defaults();

    c.bench_function("scroll/page_down_1gb", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, page_down);

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });
}

fn folders(c: &mut Criterion) {
    // A large listing arriving: the explorer rebuilds its rows on the UI thread.
    let children: Vec<Child> = (0..100_000)
        .map(|i| Child {
            name: format!("file{i}.txt"),
            is_dir: false,
            ignored: false,
        })
        .collect();

    let root = PathBuf::from("root");

    c.bench_function("explorer/listing_100k_entries", |b| {
        b.iter(|| {
            let mut explorer = Explorer::new(Some(root.clone()));

            explorer.listed(root.clone(), Ok(children.clone()));

            black_box(explorer)
        })
    });

    let Some(folder) = test_file("folder_100k") else {
        return;
    };

    // Opening the folder only queues the listing and scan, so the first frame does not wait.
    c.bench_function("startup/first_paint_folder_100k", |b| {
        b.iter(|| {
            let mut app = App::new();

            app.open_folder(folder.clone());

            let mut screen = Screen::new(200, 60);

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

            black_box((app.take_effects().len(), screen))
        })
    });

    let mut group = c.benchmark_group("background");

    group.sample_size(10);

    group.bench_function("scan_folder_100k", |b| {
        let excludes = editor_tui::config::excludes(
            &folder,
            &editor_core::settings::Settings::default().files_exclude(),
        );

        b.iter(|| black_box(explorer::scan(&folder, &excludes).len()))
    });

    group.finish();
}

fn navigation(c: &mut Criterion) {
    // Quick open on a 100,000 file project: open it and type a query, until the first
    // results are ready to draw. Matching runs on nucleo's threads.
    let files: Arc<Vec<PathBuf>> = Arc::new(
        (0..100_000)
            .map(|i| PathBuf::from(format!("src/module{}/part{}/file{i}.rs", i % 97, i % 13)))
            .collect(),
    );

    let mut group = c.benchmark_group("quick_open");

    group.sample_size(20);

    group.bench_function("first_results_100k", |b| {
        b.iter(|| {
            let sources = Sources {
                files: Arc::clone(&files),
                root: None,
                recent_files: Vec::new(),
                commands: Vec::new(),
                recent_commands: Vec::new(),
                cursor: None,
            };

            let mut picker = Picker::new("", sources, Arc::new(|| {}));

            picker.input.type_text("file42").unwrap();

            picker.refresh();

            while picker.is_empty() && picker.busy() {
                picker.tick(1);
            }

            black_box(picker.rows(0, 15).len())
        })
    });

    group.finish();

    // Typing into the find widget with a 1 GB file open: the UI thread only starts a search
    // (a rope snapshot) and draws; the search itself runs on another thread.
    let Some(path) = test_file("1gb.txt") else {
        return;
    };

    let mut app = app_with("");

    app.active_editor_mut()
        .unwrap()
        .replace_buffer(Buffer::load(&path).unwrap());

    let mut dispatcher = Dispatcher::with_defaults();

    dispatcher.run(&mut app, "actions.find", None);

    let mut screen = Screen::new(200, 60);

    let keys = [
        KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    ];

    let mut n = 0;

    // Typing and deleting in turn keeps the query a realistic length.
    c.bench_function("find/keystroke_1gb", |b| {
        b.iter(|| {
            n += 1;

            dispatcher.handle_key(&mut app, keys[n % 2]);

            // Started searches are dropped here; each keystroke cancels the previous one.
            black_box(app.take_effects().len());

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
        })
    });
}

/// A Rust file of about `bytes`.
fn rust_source(bytes: usize) -> String {
    let unit = "/// Doc comment.\npub fn compute(index: usize, state: &mut Vec<u32>) -> Option<u32> {\n    if index > 10 {\n        let value = state.get(index).copied()?;\n        return Some(value * 2 + \"text\".len() as u32);\n    }\n    None\n}\n\n";

    unit.repeat(bytes / unit.len() + 1)
}

/// Runs the queued syntax jobs here, so the app holds a parsed tree.
fn parse_now(app: &mut App) {
    for _ in 0..4 {
        for effect in app.take_effects() {
            if let Effect::Job(job) = effect {
                let msg = job.run(&|m| app_msgs_ignored(m));

                app.handle(msg);
            }
        }

        app.request_syntax();
    }
}

fn app_msgs_ignored(_: editor_tui::app::Msg) {}

fn syntax(c: &mut Criterion) {
    let source = rust_source(2 * 1024 * 1024);

    // Startup with a Rust file: no grammar loads before the first frame.
    c.bench_function("startup/first_paint_rust", |b| {
        b.iter(|| {
            let mut app =
                App::with_buffer(PathBuf::from("a.rs"), Buffer::from_text(&source[..4096]));

            let mut screen = Screen::new(200, 60);

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

            black_box((app.take_effects().len(), screen))
        })
    });

    // A keystroke in a parsed and highlighted 2 MB Rust file. The parse it asks for runs on
    // another thread, so the UI thread only maps spans, snapshots the text and draws.
    let mut app = App::with_buffer(PathBuf::from("a.rs"), Buffer::from_text(&source));

    let mut screen = Screen::new(200, 60);

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    parse_now(&mut app);

    assert!(
        app.active_editor().unwrap().syntax().tree().is_some(),
        "the file is parsed before measuring"
    );

    let mut dispatcher = Dispatcher::with_defaults();

    let keys = [
        KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
    ];

    let mut n = 0;

    c.bench_function("edit/keystroke_rust_highlighted_2mb", |b| {
        b.iter(|| {
            n += 1;

            dispatcher.handle_key(&mut app, keys[n % 2]);

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

            app.request_syntax();

            // The background parse is dropped here; the request is what the UI thread pays.
            black_box(app.take_effects().len());
        })
    });

    // For reference: a full parse and highlight on the background thread.
    let mut group = c.benchmark_group("background");

    group.sample_size(10);

    group.bench_function("parse_rust_2mb", |b| {
        b.iter(|| {
            let mut app = App::with_buffer(PathBuf::from("a.rs"), Buffer::from_text(&source));

            parse_now(&mut app);

            black_box(app.active_editor().unwrap().syntax().spans().len())
        })
    });

    group.finish();
}

criterion_group!(
    benches,
    startup,
    edit_latency,
    stuck_server,
    long_line,
    large_file,
    folders,
    navigation,
    syntax
);
criterion_main!(benches);

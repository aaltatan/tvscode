//! Benchmarks for the performance budget in README.md.
//! Large-file benches use `target/testfiles` from the `gen_test_files` example and skip when it is missing.

#![allow(clippy::unwrap_used)]

use std::hint::black_box;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use criterion::{Criterion, criterion_group, criterion_main};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use editor_core::{Buffer, Range, Selection};
use editor_tui::app::{App, Dispatcher};
use editor_tui::grid::Screen;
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
    let mut app = App::new(Some(PathBuf::from("bench.txt")));

    app.loaded(Ok(Buffer::from_text(text)));

    app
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

    let middle = app
        .editor
        .text()
        .line_to_char(app.editor.text().len_lines() / 2)
        + 10;

    app.editor
        .set_selection(Selection::new(vec![Range::cursor(middle)], 0));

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

    let cursors = (0..1000)
        .map(|line| Range::cursor(app.editor.text().line_to_char(line) + 10))
        .collect();

    app.editor.set_selection(Selection::new(cursors, 0));

    render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();

    c.bench_function("edit/keystroke_1000_cursors", |b| {
        b.iter(|| {
            dispatcher.handle_key(&mut app, keys[i % 2]);

            i += 1;

            render::draw(&mut app, &mut screen, &mut io::sink()).unwrap();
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
    let mut app = App::new(Some(path.clone()));

    app.loaded(Buffer::load(&path));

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

criterion_group!(benches, startup, edit_latency, large_file);
criterion_main!(benches);

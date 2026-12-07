//! Benchmarks for the performance budget in README.md.
//! Placeholders until the code they measure exists; each keeps its name so results stay comparable.

#![allow(clippy::unwrap_used)]

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};

fn startup(c: &mut Criterion) {
    // Phase 0: first paint is a blank frame.
    c.bench_function("startup/first_paint", |b| {
        b.iter(|| {
            let mut out = Vec::with_capacity(64);

            editor_tui::draw_blank_frame(&mut out).unwrap();

            black_box(out)
        })
    });
}

fn edit_latency(c: &mut Criterion) {
    // shortcut: no buffer yet; Phase 1 replaces this with an insert in the middle of a 10 MB rope.
    c.bench_function("edit/keystroke_10mb", |b| b.iter(|| black_box(0)));
}

fn large_file_open(c: &mut Criterion) {
    // shortcut: no loader yet; Phase 1 replaces this with opening the generated 1 GB file.
    c.bench_function("open/large_file_1gb", |b| b.iter(|| black_box(0)));
}

criterion_group!(benches, startup, edit_latency, large_file_open);
criterion_main!(benches);

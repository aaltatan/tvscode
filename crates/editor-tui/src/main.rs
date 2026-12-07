use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{self, Sender};
use std::{env, io, thread};

use crossterm::event::{self, Event};
use crossterm::terminal;
use editor_core::Buffer;
use editor_tui::TerminalGuard;
use editor_tui::app::{App, Dispatcher, Msg, SaveJob};
use editor_tui::grid::Screen;
use editor_tui::input::Keyboard;
use editor_tui::render;

fn main() -> ExitCode {
    let arg = env::args_os().nth(1);

    if arg.as_deref() == Some("--check-keys".as_ref()) {
        return check_keys();
    }

    let result = TerminalGuard::enter().and_then(|guard| {
        let result = run(arg.map(PathBuf::from), guard.keyboard);

        drop(guard);

        result
    });

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tvscode: {e}");

            ExitCode::FAILURE
        }
    }
}

/// Prints which default keybindings this terminal cannot deliver.
fn check_keys() -> ExitCode {
    let keyboard = match terminal::enable_raw_mode() {
        Ok(()) => {
            let keyboard = Keyboard::detect();

            let _ = terminal::disable_raw_mode();

            keyboard
        }
        Err(e) => {
            eprintln!("tvscode: {e}");

            return ExitCode::FAILURE;
        }
    };

    let dispatcher = Dispatcher::with_defaults();

    println!("Keyboard: {}", keyboard.label());

    let mut count = 0;

    for binding in dispatcher.keymap().bindings() {
        let Some(keys) = &binding.keys else {
            continue;
        };

        if keys.iter().all(|k| keyboard.can_send(k)) {
            continue;
        }

        count += 1;

        let keys: Vec<String> = keys.iter().map(ToString::to_string).collect();

        println!("  {:<24} {}", keys.join(" "), binding.command);
    }

    println!(
        "{count} of {} default bindings cannot be delivered by this terminal.",
        dispatcher.keymap().bindings().len()
    );

    ExitCode::SUCCESS
}

fn run(path: Option<PathBuf>, keyboard: Keyboard) -> io::Result<()> {
    let (tx, rx) = mpsc::channel();

    spawn_input(tx.clone());

    if let Some(path) = path.clone() {
        let tx = tx.clone();

        thread::spawn(move || tx.send(Msg::Loaded(Buffer::load(&path))));
    }

    let mut app = App::new(path);

    let mut dispatcher = Dispatcher::with_defaults();

    let unavailable = dispatcher.unavailable(keyboard);

    if keyboard == Keyboard::Legacy && unavailable > 0 {
        app.notice = Some(format!(
            "{unavailable} shortcuts unavailable in this terminal (tvscode --check-keys)"
        ));
    }

    let (width, height) = terminal::size()?;

    let mut screen = Screen::new(width, height);

    let mut stdout = io::stdout();

    loop {
        render::draw(&mut app, &mut screen, &mut stdout)?;

        // Block until something happens, then take everything already queued before redrawing.
        let Ok(first) = rx.recv() else {
            return Ok(());
        };

        for msg in std::iter::once(first).chain(rx.try_iter()) {
            match msg {
                Msg::Input(Err(e)) => return Err(e),
                Msg::Input(Ok(Event::Key(key))) => dispatcher.handle_key(&mut app, key),
                Msg::Input(Ok(Event::Resize(width, height))) => screen.resize(width, height),
                Msg::Input(Ok(_)) => {}
                Msg::Loaded(result) => app.loaded(result),
                Msg::Saved { version, result } => app.saved(version, result),
            }

            if let Some(job) = app.take_save_job() {
                spawn_save(job, tx.clone());
            }

            if app.quit {
                return Ok(());
            }
        }
    }
}

fn spawn_input(tx: Sender<Msg>) {
    thread::spawn(move || {
        loop {
            let event = event::read();

            let failed = event.is_err();

            if tx.send(Msg::Input(event)).is_err() || failed {
                return;
            }
        }
    });
}

fn spawn_save(job: SaveJob, tx: Sender<Msg>) {
    thread::spawn(move || tx.send(job.run()));
}

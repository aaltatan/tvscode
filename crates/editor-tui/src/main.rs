use std::collections::VecDeque;
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};
use std::{env, io, thread};

use crossterm::event::{self, Event, MouseEventKind};
use crossterm::terminal;
use editor_tui::TerminalGuard;
use editor_tui::app::{App, Dispatcher, Effect, Msg};
use editor_tui::clipboard::{Clipboard, osc52};
use editor_tui::grid::Screen;
use editor_tui::input::Keyboard;
use editor_tui::render;
use editor_tui::state;
use editor_tui::watch;

fn main() -> ExitCode {
    let arg = env::args_os().nth(1);

    if arg.as_deref() == Some("--check-keys".as_ref()) {
        return check_keys();
    }

    if matches!(
        arg.as_deref().and_then(|a| a.to_str()),
        Some("--version" | "-V")
    ) {
        println!("tvscode {}", env!("CARGO_PKG_VERSION"));

        return ExitCode::SUCCESS;
    }

    let result = TerminalGuard::enter().and_then(|guard| {
        // Absolute, as VS Code keeps paths: language servers and sessions need them.
        let path = arg.map(|a| std::path::absolute(&a).unwrap_or_else(|_| PathBuf::from(a)));

        let result = run(path, guard.keyboard);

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

    let mut app = App::new();

    app.state_file = state::state_file();

    app.config_dir = state::config_dir();

    // Indentation, wrapping and the theme show in the first frame.
    app.load_settings_now();

    let tick_tx = tx.clone();

    // The quick-open matcher calls this from its threads when it has new results.
    app.waker = Arc::new(move || {
        let _ = tick_tx.send(Msg::Tick);
    });

    // Like `code`: a folder opens in the explorer, a file in an editor, nothing an untitled file.
    // The folder's last session (or, without one, the last session outside a folder) comes back
    // first.
    match path {
        Some(path) if path.is_dir() => {
            app.open_folder(path);

            app.restore_session_now();
        }
        Some(path) => {
            app.load_recent();

            app.restore_session_now();

            app.open_file(path, false, true);
        }
        None => {
            app.load_recent();

            if !app.restore_session_now() {
                app.new_untitled();
            }
        }
    }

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

    let clipboard_tx = tx.clone();

    let clipboard = Clipboard::spawn(move |text| {
        let _ = clipboard_tx.send(Msg::ClipboardText(text));
    });

    let watch_tx = tx.clone();

    let watcher = watch::spawn(Duration::from_secs(1), move |changes| {
        let _ = watch_tx.send(Msg::Changed(changes));
    });

    // Key and paste events that arrived while a search or clipboard read was running.
    let mut waiting: VecDeque<Event> = VecDeque::new();

    loop {
        render::draw(&mut app, &mut screen, &mut stdout)?;

        // Drawing may have scrolled past the highlighted lines.
        app.request_syntax();

        start_effects(&mut app, &tx, &clipboard, &watcher, &mut stdout)?;

        // Block until something happens or a timer is due, then take everything already queued
        // before redrawing.
        let first = match app.deadline() {
            Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => {
                    app.timer();

                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            },
            None => match rx.recv() {
                Ok(msg) => msg,
                Err(_) => return Ok(()),
            },
        };

        for msg in std::iter::once(first).chain(rx.try_iter()) {
            match msg {
                Msg::Input(Err(e)) => return Err(e),
                Msg::Input(Ok(event @ (Event::Key(_) | Event::Paste(_) | Event::Mouse(_)))) => {
                    waiting.push_back(event);
                }
                Msg::Input(Ok(Event::Resize(width, height))) => screen.resize(width, height),
                Msg::Input(Ok(Event::FocusLost)) => app.window_blurred(),
                Msg::Keybindings { rules, errors } => {
                    dispatcher.set_user_rules(&mut app, rules, &errors);
                }
                Msg::Input(Ok(_)) => {}
                msg => app.handle(msg),
            }

            start_effects(&mut app, &tx, &clipboard, &watcher, &mut stdout)?;

            while !app.busy() {
                let Some(event) = waiting.pop_front() else {
                    break;
                };

                match event {
                    Event::Key(key) => dispatcher.handle_key(&mut app, key),
                    Event::Paste(text) => app.paste(&text),
                    Event::Mouse(mouse) => dispatcher.handle_mouse(&mut app, mouse),
                    _ => {}
                }

                start_effects(&mut app, &tx, &clipboard, &watcher, &mut stdout)?;
            }

            if app.quit {
                return Ok(());
            }
        }
    }
}

fn start_effects(
    app: &mut App,
    tx: &Sender<Msg>,
    clipboard: &Clipboard,
    watcher: &Sender<Vec<PathBuf>>,
    stdout: &mut io::Stdout,
) -> io::Result<()> {
    for effect in app.take_effects() {
        match effect {
            Effect::Job(job) => {
                let tx = tx.clone();

                thread::spawn(move || {
                    let partial = |msg| {
                        let _ = tx.send(msg);
                    };

                    let msg = job.run(&partial);

                    let _ = tx.send(msg);
                });
            }
            Effect::Watch(paths) => {
                let _ = watcher.send(paths);
            }
            Effect::Copy(text) => {
                if let Some(osc) = osc52(&text) {
                    stdout.write_all(osc.as_bytes())?;

                    stdout.flush()?;
                }

                clipboard.set(text);
            }
            Effect::ReadClipboard => clipboard.get(),
        }
    }

    Ok(())
}

fn spawn_input(tx: Sender<Msg>) {
    thread::spawn(move || {
        loop {
            let event = event::read();

            // Pointer motion without a button changes nothing; skipping it keeps the loop idle.
            if let Ok(Event::Mouse(m)) = &event
                && m.kind == MouseEventKind::Moved
            {
                continue;
            }

            let failed = event.is_err();

            if tx.send(Msg::Input(event)).is_err() || failed {
                return;
            }
        }
    });
}

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use chrono::{Local, NaiveDate};
use notify_debouncer_mini::notify::RecursiveMode;
use notify_debouncer_mini::{new_debouncer, DebounceEventResult};
use ratatui::crossterm::event::{
    self as term, DisableBracketedPaste, EnableBracketedPaste, Event as TermEvent, KeyEvent,
};
use ratatui::crossterm::execute;

use todos::app::{App, Opener};
use todos::cli;
use todos::store::Store;
use todos::ui;

struct SublimeOpener;

impl Opener for SublimeOpener {
    fn open(&self, path: &Path) -> Result<(), String> {
        let output = Command::new("open")
            .args(["-a", "Sublime Text"])
            .arg(path)
            .output()
            .map_err(|e| format!("Can't open Sublime Text: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Can't open Sublime Text: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
}

enum Event {
    Key(KeyEvent),
    Paste(String),
    Fs,
    Redraw,
}

fn root_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("TODOS_DIR") {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".TODOS"))
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn main() -> ExitCode {
    let Some(root) = root_dir() else {
        eprintln!("todos: HOME variable not set");
        return ExitCode::FAILURE;
    };
    let store = Store::new(root.clone());
    if let Err(e) = store.init() {
        eprintln!("todos: can't create {}: {e}", root.display());
        return ExitCode::FAILURE;
    }
    // With arguments: non-interactive commands (`todos ai …`), no UI.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let code = cli::run(
            &store,
            &args,
            today(),
            &mut std::io::stdin().lock(),
            &mut std::io::stdout().lock(),
            &mut std::io::stderr().lock(),
        );
        return ExitCode::from(code);
    }
    match run(store, &root) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("todos: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(store: Store, root: &Path) -> Result<(), Box<dyn Error>> {
    let (tx, rx) = mpsc::channel();
    let mut app = App::new(store, Box::new(SublimeOpener), today);

    // The watcher is not essential: if it fails to start, the app still works without auto-reload.
    let fs_tx = tx.clone();
    let _debouncer = match new_debouncer(
        Duration::from_millis(200),
        move |res: DebounceEventResult| {
            if res.is_ok() {
                let _ = fs_tx.send(Event::Fs);
            }
        },
    ) {
        Ok(mut debouncer) => match debouncer.watcher().watch(root, RecursiveMode::Recursive) {
            Ok(()) => Some(debouncer),
            Err(e) => {
                app.status = Some(format!("Auto-reload not available: {e}"));
                None
            }
        },
        Err(e) => {
            app.status = Some(format!("Auto-reload not available: {e}"));
            None
        }
    };

    // Raw mode + alternate screen + panic hook that restores the terminal.
    let mut terminal = ratatui::try_init()?;
    // Pasted text arrives as a single event, not as keys (a "\n" would be an Enter).
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);

    thread::spawn(move || loop {
        let event = match term::read() {
            Ok(TermEvent::Key(key)) => Event::Key(key),
            Ok(TermEvent::Paste(text)) => Event::Paste(text),
            Ok(TermEvent::Resize(..)) => Event::Redraw,
            Ok(_) => continue,
            Err(_) => break,
        };
        if tx.send(event).is_err() {
            break;
        }
    });

    let result = (|| -> Result<(), Box<dyn Error>> {
        while !app.should_quit {
            terminal.draw(|frame| ui::render(frame, &app))?;
            match rx.recv()? {
                Event::Key(key) => app.handle_key(key),
                Event::Paste(text) => app.handle_paste(&text),
                Event::Fs => app.reload(),
                Event::Redraw => {}
            }
        }
        Ok(())
    })();
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    result
}

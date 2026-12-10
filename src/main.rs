use std::error::Error;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};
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

use todos::agent;
use todos::app::{App, Launcher, Opener};
use todos::store::Store;
use todos::task::Status;
use todos::ui;

struct SublimeOpener;

impl Opener for SublimeOpener {
    fn open(&self, path: &Path) -> Result<(), String> {
        let output = Command::new("open")
            .args(["-a", "Sublime Text"])
            .arg(path)
            .output()
            .map_err(|e| format!("Impossibile aprire Sublime Text: {e}"))?;
        if output.status.success() {
            Ok(())
        } else {
            Err(format!(
                "Impossibile aprire Sublime Text: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))
        }
    }
}

/// Lancia `todos agent-run <task>` staccato dalla TUI: continua anche se la TUI si chiude.
struct AgentLauncher(agent::Paths);

impl Launcher for AgentLauncher {
    fn launch(&self, task: &Path) -> Result<(), String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("Impossibile avviare l'agente: {e}"))?;
        let mut child = Command::new(exe)
            .arg("agent-run")
            .arg(task)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            // Gruppo di processi proprio: non riceve Ctrl-C né la chiusura del terminale.
            .process_group(0)
            .spawn()
            .map_err(|e| format!("Impossibile avviare l'agente: {e}"))?;
        // Raccoglie l'uscita, così non restano processi zombie finché la TUI è aperta.
        thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }

    fn is_running(&self, task: &Path) -> bool {
        agent::is_running(task, &self.0)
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

/// Worktree e log degli agenti: `$XDG_CACHE_HOME/todos`, `~/.cache/todos` o, senza HOME,
/// la cartella temporanea.
fn cache_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("todos");
    }
    std::env::var_os("HOME").map_or_else(
        || std::env::temp_dir().join("todos"),
        |home| PathBuf::from(home).join(".cache/todos"),
    )
}

fn agent_paths(root: &Path) -> agent::Paths {
    agent::Paths {
        root: root.to_path_buf(),
        cache: cache_dir(),
    }
}

/// `todos agent-run <file del task>`: esecuzione senza TUI, lanciata dal tasto `X`.
fn agent_run(store: &Store, root: &Path, task: &Path) -> ExitCode {
    let paths = agent_paths(root);
    match agent::run(store, &paths, task, &agent::ProcessRunner, today()) {
        Ok(Status::Review) => ExitCode::SUCCESS,
        Ok(_) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("todos agent-run: {e}");
            ExitCode::FAILURE
        }
    }
}

fn main() -> ExitCode {
    let Some(root) = root_dir() else {
        eprintln!("todos: variabile HOME non impostata");
        return ExitCode::FAILURE;
    };
    let store = Store::new(root.clone());
    if let Err(e) = store.init() {
        eprintln!("todos: impossibile creare {}: {e}", root.display());
        return ExitCode::FAILURE;
    }
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    if args.get(1).is_some_and(|a| a == "agent-run") {
        let Some(task) = args.get(2) else {
            eprintln!("uso: todos agent-run <file del task>");
            return ExitCode::FAILURE;
        };
        return agent_run(&store, &root, Path::new(task));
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
    let mut app = App::new(
        store,
        Box::new(SublimeOpener),
        Box::new(AgentLauncher(agent_paths(root))),
        today,
    );

    // Il watcher non è essenziale: se non parte, l'app funziona lo stesso senza ricarica automatica.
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
                app.status = Some(format!("Ricarica automatica non disponibile: {e}"));
                None
            }
        },
        Err(e) => {
            app.status = Some(format!("Ricarica automatica non disponibile: {e}"));
            None
        }
    };

    // Raw mode + alternate screen + panic hook che ripristina il terminale.
    let mut terminal = ratatui::try_init()?;
    // Il testo incollato arriva come un unico evento, non come tasti (un "\n" sarebbe un Invio).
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

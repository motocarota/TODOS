//! Fixture condivise dai test.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Launcher, Opener};
use crate::store::Store;

pub fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 10).unwrap()
}

pub fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Deleter per i test: cancella davvero invece di riempire il Cestino.
pub fn remove_delete(path: &Path) -> Result<(), String> {
    let result = if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    };
    result.map_err(|e| e.to_string())
}

pub fn test_store(root: &Path) -> Store {
    Store::with_deleter(root.to_path_buf(), remove_delete)
}

/// Un `~/.TODOS` finto:
///   General/a.md      "comprare le crocchette", aperto, created 2026-01-01, tags [gatto]
///   General/b.md      "comprare un gatto", completato, created 2026-01-02
///   General/rotto.md  YAML non valido
///   Spesa/latte.md    senza frontmatter
pub fn fixture_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("General/a.md"),
        "---\ntitle: comprare le crocchette\ncreated: 2026-01-01\ncompleted:\ntags: [gatto]\n---\n",
    );
    write(
        &root.join("General/b.md"),
        "---\ntitle: comprare un gatto\ncreated: 2026-01-02\ncompleted: 2026-01-03\ntags: [gatto]\n---\n",
    );
    write(
        &root.join("General/rotto.md"),
        "---\ntitle: [non chiuso\n---\n",
    );
    write(&root.join("Spesa/latte.md"), "latte intero\n");
    dir
}

/// Registra i path aperti invece di lanciare Sublime.
#[derive(Clone, Default)]
pub struct RecordingOpener(pub Rc<RefCell<Vec<PathBuf>>>);

impl Opener for RecordingOpener {
    fn open(&self, path: &Path) -> Result<(), String> {
        self.0.borrow_mut().push(path.to_path_buf());
        Ok(())
    }
}

pub struct FailingOpener;

impl Opener for FailingOpener {
    fn open(&self, _: &Path) -> Result<(), String> {
        Err("Impossibile aprire Sublime Text".into())
    }
}

/// Registra i task passati all'agente invece di lanciare processi.
/// Un task lanciato risulta in esecuzione da lì in poi.
#[derive(Clone, Default)]
pub struct RecordingLauncher(pub Rc<RefCell<Vec<PathBuf>>>);

impl Launcher for RecordingLauncher {
    fn launch(&self, task: &Path) -> Result<(), String> {
        self.0.borrow_mut().push(task.to_path_buf());
        Ok(())
    }

    /// Un task lanciato resta "in esecuzione", come un agente vero che tiene il lock.
    fn is_running(&self, task: &Path) -> bool {
        self.0.borrow().iter().any(|t| t == task)
    }
}

pub fn app_with(root: &Path, opener: impl Opener + 'static) -> App {
    app_with_launcher(root, opener, RecordingLauncher::default())
}

pub fn app_with_launcher(
    root: &Path,
    opener: impl Opener + 'static,
    launcher: impl Launcher + 'static,
) -> App {
    App::new(
        test_store(root),
        Box::new(opener),
        Box::new(launcher),
        today,
    )
}

pub fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

pub fn press(app: &mut App, codes: &[KeyCode]) {
    for code in codes {
        app.handle_key(key(*code));
    }
}

pub fn type_text(app: &mut App, text: &str) {
    for ch in text.chars() {
        app.handle_key(key(KeyCode::Char(ch)));
    }
}

/// Rende `project` un progetto configurato per gli agenti, con un repo git finto in
/// `<root>/.repo` (nascosto, quindi non è un progetto). Restituisce il path del repo.
pub fn configure_project(project: &Path) -> PathBuf {
    let repo = project.parent().unwrap().join(".repo");
    fs::create_dir_all(repo.join(".git")).unwrap();
    write(
        &project.join(".project.yml"),
        &format!("repo: '{}'\n", repo.display()),
    );
    repo
}

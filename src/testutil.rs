//! Fixtures shared by the tests.

use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::app::{App, Opener};
use crate::store::Store;

pub fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, 10).unwrap()
}

pub fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// Deleter for tests: actually deletes instead of filling up the Trash.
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

/// A fake `~/.TODOS`:
///   General/a.md       "buy cat food", open, created 2026-01-01, tags [cat]
///   General/b.md       "buy a cat", completed, created 2026-01-02
///   General/broken.md  invalid YAML
///   Shopping/milk.md   no frontmatter
pub fn fixture_root() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        &root.join("General/a.md"),
        "---\ntitle: buy cat food\ncreated: 2026-01-01\ncompleted:\ntags: [cat]\n---\n",
    );
    write(
        &root.join("General/b.md"),
        "---\ntitle: buy a cat\ncreated: 2026-01-02\ncompleted: 2026-01-03\ntags: [cat]\n---\n",
    );
    write(
        &root.join("General/broken.md"),
        "---\ntitle: [unclosed\n---\n",
    );
    write(&root.join("Shopping/milk.md"), "whole milk\n");
    dir
}

/// Records the opened paths instead of launching Sublime.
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
        Err("Can't open Sublime Text".into())
    }
}

pub fn app_with(root: &Path, opener: impl Opener + 'static) -> App {
    App::new(test_store(root), Box::new(opener), today)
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

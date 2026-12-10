//! Il filesystem visto come dati: progetti = cartelle, task = file `.md`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate};

use crate::task::{self, Parsed};

pub const DEFAULT_PROJECT: &str = "General";

/// Come eliminare un file o una cartella. In produzione: Cestino di macOS.
pub type Deleter = fn(&Path) -> Result<(), String>;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{0}")]
    InvalidName(String),
    #[error("esiste già: {0}")]
    AlreadyExists(String),
    #[error(transparent)]
    Edit(#[from] task::EditError),
    #[error("Cestino: {0}")]
    Trash(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectSummary {
    pub name: String,
    pub path: PathBuf,
    pub open: usize,
    pub total: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskEntry {
    pub path: PathBuf,
    pub title: String,
    pub created: NaiveDate,
    pub completed: bool,
    pub tags: Vec<String>,
    /// Frontmatter illeggibile: mostrato con ⚠, spunta disabilitata.
    pub invalid: bool,
}

pub struct Store {
    root: PathBuf,
    deleter: Deleter,
}

impl Store {
    pub fn new(root: PathBuf) -> Self {
        Self::with_deleter(root, trash_delete)
    }

    pub fn with_deleter(root: PathBuf, deleter: Deleter) -> Self {
        Self { root, deleter }
    }

    /// Crea la radice e il progetto `General` se mancano.
    pub fn init(&self) -> Result<(), StoreError> {
        let general = self.root.join(DEFAULT_PROJECT);
        fs::create_dir_all(&general).map_err(io_err(&general))
    }

    /// Progetti con conteggi: `General` per primo, poi in ordine alfabetico senza distinzione di maiuscole.
    pub fn projects(&self) -> Result<Vec<ProjectSummary>, StoreError> {
        let mut out = Vec::new();
        for path in visible_entries(&self.root)? {
            if !path.is_dir() {
                continue;
            }
            let tasks = self.tasks(&path)?;
            out.push(ProjectSummary {
                name: file_name(&path),
                open: tasks.iter().filter(|t| !t.completed).count(),
                total: tasks.len(),
                path,
            });
        }
        out.sort_by_key(|p| (p.name != DEFAULT_PROJECT, p.name.to_lowercase()));
        Ok(out)
    }

    /// Task di un progetto: prima gli aperti, poi i completati; dentro ciascun gruppo per `created`, poi per path.
    pub fn tasks(&self, project: &Path) -> Result<Vec<TaskEntry>, StoreError> {
        let mut out: Vec<TaskEntry> = visible_entries(project)?
            .into_iter()
            .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
            .map(|p| load_task(&p))
            .collect();
        out.sort_by(|a, b| (a.completed, a.created, &a.path).cmp(&(b.completed, b.created, &b.path)));
        Ok(out)
    }
}

fn trash_delete(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> StoreError + '_ {
    move |source| StoreError::Io { path: path.to_path_buf(), source }
}

/// Voci di una cartella, esclusi i nomi che iniziano con `.`.
fn visible_entries(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).map_err(io_err(dir))? {
        let entry = entry.map_err(io_err(dir))?;
        if !entry.file_name().to_string_lossy().starts_with('.') {
            out.push(entry.path());
        }
    }
    Ok(out)
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn file_stem(path: &Path) -> String {
    path.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Data di creazione del file (fallback: modifica, poi oggi).
fn file_date(meta: Option<&fs::Metadata>) -> NaiveDate {
    meta.and_then(|m| m.created().or_else(|_| m.modified()).ok())
        .map(|t| DateTime::<Local>::from(t).date_naive())
        .unwrap_or_else(|| Local::now().date_naive())
}

/// Non fallisce mai: un file illeggibile diventa un task `invalid`.
fn load_task(path: &Path) -> TaskEntry {
    let meta = fs::metadata(path).ok();
    let date = file_date(meta.as_ref());
    let parsed = fs::read(path)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .map_or(Parsed::Invalid, |text| task::parse_meta(&text));
    let path = path.to_path_buf();
    match parsed {
        Parsed::Valid(m) => TaskEntry {
            title: m.title.unwrap_or_else(|| file_stem(&path)),
            created: m.created.unwrap_or(date),
            completed: m.completed,
            tags: m.tags,
            invalid: false,
            path,
        },
        Parsed::Invalid => TaskEntry {
            title: file_stem(&path),
            created: date,
            completed: false,
            tags: Vec::new(),
            invalid: true,
            path,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture_root, test_store, write};
    use chrono::Local;

    fn titles(tasks: &[TaskEntry]) -> Vec<&str> {
        tasks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn init_creates_general_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("TODOS");
        let store = test_store(&root);
        store.init().unwrap();
        store.init().unwrap();
        assert!(root.join("General").is_dir());
    }

    #[test]
    fn projects_are_sorted_counted_and_filtered() {
        let dir = fixture_root();
        let root = dir.path();
        fs::create_dir(root.join("alfa")).unwrap();
        fs::create_dir(root.join(".nascosto")).unwrap();
        write(&root.join("note.txt"), "non è un progetto");
        let projects = test_store(root).projects().unwrap();
        let summary: Vec<(&str, usize, usize)> =
            projects.iter().map(|p| (p.name.as_str(), p.open, p.total)).collect();
        assert_eq!(summary, vec![("General", 2, 3), ("alfa", 0, 0), ("Spesa", 1, 1)]);
        assert_eq!(projects[0].path, root.join("General"));
    }

    #[test]
    fn tasks_are_ordered_open_first_then_by_created() {
        let dir = fixture_root();
        let tasks = test_store(dir.path()).tasks(&dir.path().join("General")).unwrap();
        assert_eq!(titles(&tasks), vec!["comprare le crocchette", "rotto", "comprare un gatto"]);
        assert_eq!(tasks[0].tags, vec!["gatto".to_string()]);
        assert!(tasks[1].invalid && !tasks[1].completed);
        assert!(tasks[2].completed);
    }

    #[test]
    fn task_without_frontmatter_uses_file_defaults() {
        let dir = fixture_root();
        let tasks = test_store(dir.path()).tasks(&dir.path().join("Spesa")).unwrap();
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(t.title, "latte");
        assert_eq!(t.created, Local::now().date_naive());
        assert!(!t.completed && !t.invalid && t.tags.is_empty());
    }

    #[test]
    fn only_visible_md_files_are_tasks() {
        let dir = fixture_root();
        let general = dir.path().join("General");
        write(&general.join("readme.txt"), "x");
        write(&general.join(".segreto.md"), "x");
        write(&general.join("sub/annidato.md"), "x");
        write(&general.join(".a.md.tmp"), "x");
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert_eq!(tasks.len(), 3);
    }

    #[test]
    fn non_utf8_file_is_invalid_not_an_error() {
        let dir = fixture_root();
        let general = dir.path().join("General");
        fs::write(general.join("binario.md"), [0xff, 0xfe, 0x00]).unwrap();
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert!(tasks.iter().any(|t| t.title == "binario" && t.invalid));
    }
}

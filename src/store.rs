//! Il filesystem visto come dati: progetti = cartelle, task = file `.md`.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate};

use crate::config::{self, ProjectConfig};
use crate::task::{self, ListField, Parsed, Priority, Status};

pub const DEFAULT_PROJECT: &str = "General";

/// Sottocartella di un progetto che contiene le note.
pub const NOTES_DIR: &str = "NOTES";

/// Valore di `assigned:` che affida un task agli agenti AI (maiuscole indifferenti).
pub const AI_ASSIGNEE: &str = "AI";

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
    #[error("{0}")]
    Config(String),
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
    /// Assegnatari (`assigned:`), mostrati come `@nome`.
    pub assigned: Vec<String>,
    pub priority: Priority,
    /// Frontmatter illeggibile: mostrato con ⚠, spunta disabilitata.
    pub invalid: bool,
    /// Task richiesti (`depends_on`): file esistenti nella stessa cartella del progetto.
    pub depends_on: Vec<PathBuf>,
    /// Nota (file in `NOTES/`): niente spunta, priorità né requisiti.
    pub note: bool,
    /// Stato di lavorazione AI (`status:`); `None` per note e task illeggibili.
    pub status: Option<Status>,
}

/// Gruppo di un task nel pannello, nell'ordine di visualizzazione.
/// Le note hanno un gruppo a parte, gestito dall'interfaccia.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    High,
    Medium,
    Low,
    /// `status: working`.
    AiWorking,
    /// `status: review` o `failed`: tocca all'umano.
    Review,
    Completed,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
            Self::AiWorking => "IN LAVORAZIONE",
            Self::Review => "DA TESTARE",
            Self::Completed => "COMPLETATI",
        }
    }
}

impl TaskEntry {
    /// È assegnato ad `AI` (maiuscole indifferenti).
    pub fn is_ai(&self) -> bool {
        self.assigned
            .iter()
            .any(|a| a.eq_ignore_ascii_case(AI_ASSIGNEE))
    }

    /// `completed` vince su `status`, che vince sulla priorità. L'assegnazione ad AI non sposta il task.
    pub fn group(&self) -> Group {
        if self.completed {
            return Group::Completed;
        }
        match self.status {
            Some(Status::Working) => Group::AiWorking,
            Some(Status::Review | Status::Failed) => Group::Review,
            None => match self.priority {
                Priority::High => Group::High,
                Priority::Medium => Group::Medium,
                Priority::Low => Group::Low,
            },
        }
    }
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

    /// Task di un progetto per gruppo (vedi `Group`), poi per priorità, `created` e path;
    /// tra i completati la priorità non conta.
    pub fn tasks(&self, project: &Path) -> Result<Vec<TaskEntry>, StoreError> {
        let mut out: Vec<TaskEntry> = md_files(project)?.iter().map(|p| load_task(p)).collect();
        out.sort_by_key(|t| {
            let group = t.group();
            // Tra i completati la priorità non conta.
            let rank = if group == Group::Completed {
                Priority::Medium
            } else {
                t.priority
            };
            (group, rank, t.created, t.path.clone())
        });
        Ok(out)
    }

    /// Note di un progetto (`<progetto>/NOTES/*.md`), in ordine alfabetico di titolo senza
    /// distinzione di maiuscole, poi per path. Se la cartella `NOTES` non esiste non ci sono note.
    pub fn notes(&self, project: &Path) -> Result<Vec<TaskEntry>, StoreError> {
        let dir = project.join(NOTES_DIR);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out: Vec<TaskEntry> = md_files(&dir)?.iter().map(|p| load_note(p)).collect();
        out.sort_by_key(|n| (n.title.to_lowercase(), n.path.clone()));
        Ok(out)
    }

    /// Crea `<root>/<nome>`. Rifiuta nomi vuoti, con `/`, che iniziano con `.` o già esistenti.
    pub fn create_project(&self, name: &str) -> Result<PathBuf, StoreError> {
        let name = name.trim();
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(StoreError::InvalidName(format!(
                "Nome progetto non valido: {name:?}"
            )));
        }
        let path = self.root.join(name);
        if path.exists() {
            return Err(StoreError::AlreadyExists(name.to_string()));
        }
        fs::create_dir(&path).map_err(io_err(&path))?;
        Ok(path)
    }

    /// Crea `<progetto>/<slug>.md` (o `-2`, `-3`, … se esiste già) con il frontmatter iniziale.
    /// Con `parent`, il nuovo task è un sottotask: `depends_on` contiene il nome del file genitore.
    pub fn create_task(
        &self,
        project: &Path,
        title: &str,
        today: NaiveDate,
        parent: Option<&Path>,
    ) -> Result<PathBuf, StoreError> {
        let title = title.trim();
        let slug = task::slugify(title)
            .ok_or_else(|| StoreError::InvalidName(format!("Titolo non valido: {title:?}")))?;
        let parent_name = parent.map(file_name);
        let content = task::render_new(title, today, parent_name.as_deref());
        create_unique(project, &slug, &content)
    }

    /// Crea `<progetto>/NOTES/<slug>.md` (creando `NOTES` se manca), con gli stessi nomi di
    /// `create_task` e un frontmatter senza `completed:`.
    pub fn create_note(
        &self,
        project: &Path,
        title: &str,
        today: NaiveDate,
    ) -> Result<PathBuf, StoreError> {
        let title = title.trim();
        let slug = task::slugify(title)
            .ok_or_else(|| StoreError::InvalidName(format!("Titolo non valido: {title:?}")))?;
        let dir = project.join(NOTES_DIR);
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        create_unique(&dir, &slug, &task::render_note(title, today))
    }

    /// Spunta (`done = true`, `completed: <today>`) o toglie la spunta, con scrittura atomica.
    pub fn set_completed(
        &self,
        path: &Path,
        done: bool,
        today: NaiveDate,
    ) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = task::set_completed(
            &content,
            done.then_some(today),
            &file_stem(path),
            file_date(meta.as_ref()),
        )?;
        write_atomic(path, &updated)
    }

    /// Imposta la priorità modificando solo la riga `priority:`, con scrittura atomica.
    pub fn set_priority(&self, path: &Path, priority: Priority) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = task::set_priority(
            &content,
            priority,
            &file_stem(path),
            file_date(meta.as_ref()),
        )?;
        write_atomic(path, &updated)
    }

    /// Cambia il titolo modificando solo la riga `title:`, con scrittura atomica.
    /// Il nome del file resta lo stesso, così i `depends_on` che lo citano restano validi.
    pub fn set_title(&self, path: &Path, title: &str) -> Result<(), StoreError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::InvalidName(
                "Il titolo non può essere vuoto".into(),
            ));
        }
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = task::set_title(&content, title, &file_stem(path), file_date(meta.as_ref()))?;
        write_atomic(path, &updated)
    }

    /// Aggiunge `value` alla lista `field` se manca, altrimenti lo toglie (con qualunque
    /// maiuscola), riscrivendo la riga del campo.
    pub fn toggle_in_list(
        &self,
        path: &Path,
        field: ListField,
        value: &str,
    ) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            let Parsed::Valid(meta) = task::parse_meta(content) else {
                return Err(task::EditError::InvalidFrontmatter);
            };
            let current = field.of(&meta);
            let had = current.iter().any(|t| t.eq_ignore_ascii_case(value));
            let mut items: Vec<String> = current
                .iter()
                .filter(|t| !t.eq_ignore_ascii_case(value))
                .cloned()
                .collect();
            if !had {
                items.push(value.to_string());
            }
            task::set_list(content, field, &items, title, created)
        })
    }

    /// Imposta o svuota `status:`, con scrittura atomica.
    pub fn set_status(&self, path: &Path, status: Option<Status>) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_status(content, status, title, created)
        })
    }

    /// Imposta `ai_branch:`, con scrittura atomica.
    pub fn set_ai_branch(&self, path: &Path, branch: &str) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_ai_branch(content, branch, title, created)
        })
    }

    /// Legge il file, applica `f(contenuto, titolo di fallback, data di fallback)` e riscrive.
    fn edit(
        &self,
        path: &Path,
        f: impl FnOnce(&str, &str, NaiveDate) -> Result<String, task::EditError>,
    ) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = f(&content, &file_stem(path), file_date(meta.as_ref()))?;
        write_atomic(path, &updated)
    }

    /// Configurazione AI del progetto (`.project.yml`). Errore leggibile se manca, non è valida
    /// o se `repo` non è un repository git.
    pub fn project_config(&self, project: &Path) -> Result<ProjectConfig, StoreError> {
        let path = project.join(config::CONFIG_FILE);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(StoreError::Config(format!(
                    "Manca {} nel progetto: crealo con `repo: <percorso del repository>`",
                    config::CONFIG_FILE
                )))
            }
            Err(e) => return Err(io_err(&path)(e)),
        };
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let cfg = config::parse(&text, home.as_deref()).map_err(StoreError::Config)?;
        if !cfg.repo.join(".git").exists() {
            return Err(StoreError::Config(format!(
                "{}: {} non è un repository git",
                config::CONFIG_FILE,
                cfg.repo.display()
            )));
        }
        Ok(cfg)
    }

    /// Un singolo task letto dal disco (mai un errore: un file illeggibile è `invalid`).
    pub fn task(&self, path: &Path) -> TaskEntry {
        load_task(path)
    }

    /// Aggiunge in fondo al corpo del task la sezione `## Report AI (<data>)` con `report`.
    /// Il frontmatter non cambia.
    pub fn append_report(
        &self,
        path: &Path,
        today: NaiveDate,
        report: &str,
    ) -> Result<(), StoreError> {
        let mut content = fs::read_to_string(path).map_err(io_err(path))?;
        if !content.is_empty() && !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(&format!(
            "\n## Report AI ({})\n\n{}\n",
            today.format("%Y-%m-%d"),
            report.trim()
        ));
        write_atomic(path, &content)
    }

    /// Contenuto grezzo del file, per l'anteprima. I byte non UTF-8 diventano `�`.
    pub fn read_task(&self, path: &Path) -> Result<String, StoreError> {
        let bytes = fs::read(path).map_err(io_err(path))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Sposta nel Cestino (in produzione) un task o un intero progetto.
    pub fn delete(&self, path: &Path) -> Result<(), StoreError> {
        (self.deleter)(path).map_err(StoreError::Trash)
    }
}

/// Scrive `content` in `<dir>/<slug>.md`, o `-2`, `-3`, … se il nome è già preso.
fn create_unique(dir: &Path, slug: &str, content: &str) -> Result<PathBuf, StoreError> {
    let mut n: u32 = 1;
    loop {
        let name = if n == 1 {
            format!("{slug}.md")
        } else {
            format!("{slug}-{n}.md")
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(content.as_bytes()).map_err(io_err(&path))?;
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(io_err(&path)(e)),
        }
    }
}

fn trash_delete(path: &Path) -> Result<(), String> {
    trash::delete(path).map_err(|e| e.to_string())
}

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> StoreError + '_ {
    move |source| StoreError::Io {
        path: path.to_path_buf(),
        source,
    }
}

/// Scrive in `.<nome>.tmp` (nascosto, quindi ignorato dall'elenco) e poi fa `rename` sopra l'originale.
/// Segue i symlink (scrive accanto al file reale, il link resta) e conserva i permessi.
fn write_atomic(path: &Path, contents: &str) -> Result<(), StoreError> {
    let target = fs::canonicalize(path).map_err(io_err(path))?;
    let tmp = target.with_file_name(format!(".{}.tmp", file_name(&target)));
    fs::write(&tmp, contents).map_err(io_err(&tmp))?;
    if let Ok(meta) = fs::metadata(&target) {
        fs::set_permissions(&tmp, meta.permissions()).map_err(io_err(&tmp))?;
    }
    fs::rename(&tmp, &target).map_err(io_err(&target))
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

/// File `.md` visibili direttamente dentro `dir` (le sottocartelle non contano).
fn md_files(dir: &Path) -> Result<Vec<PathBuf>, StoreError> {
    Ok(visible_entries(dir)?
        .into_iter()
        .filter(|p| p.is_file() && p.extension().is_some_and(|e| e == "md"))
        .collect())
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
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
            assigned: m.assigned,
            priority: m.priority,
            invalid: false,
            depends_on: resolve_deps(&path, &m.depends_on),
            note: false,
            status: m.status,
            path,
        },
        Parsed::Invalid => TaskEntry {
            title: file_stem(&path),
            created: date,
            completed: false,
            tags: Vec::new(),
            assigned: Vec::new(),
            priority: Priority::Medium,
            invalid: true,
            depends_on: Vec::new(),
            note: false,
            status: None,
            path,
        },
    }
}

/// Una nota si legge come un task, ma `completed`, `priority` e `depends_on` non contano.
fn load_note(path: &Path) -> TaskEntry {
    TaskEntry {
        completed: false,
        priority: Priority::Medium,
        depends_on: Vec::new(),
        note: true,
        status: None,
        ..load_task(path)
    }
}

/// Risolve i nomi di `depends_on` nella cartella del task: `.md` facoltativo, niente
/// percorsi (solo stesso progetto), scartati i file che non esistono e i doppioni.
fn resolve_deps(task: &Path, names: &[String]) -> Vec<PathBuf> {
    let Some(project) = task.parent() else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for name in names {
        if name.contains(['/', '\\']) || name.starts_with('.') {
            continue;
        }
        let file = if name.ends_with(".md") {
            name.clone()
        } else {
            format!("{name}.md")
        };
        let path = project.join(file);
        if path != task && path.is_file() && !out.contains(&path) {
            out.push(path);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{fixture_root, test_store, today, write};
    use chrono::Local;

    fn titles(tasks: &[TaskEntry]) -> Vec<&str> {
        tasks.iter().map(|t| t.title.as_str()).collect()
    }

    #[test]
    fn read_task_returns_raw_content_with_frontmatter() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = store.read_task(&dir.path().join("General/a.md")).unwrap();
        assert!(a.starts_with("---\ntitle: comprare le crocchette\n"), "{a}");
        assert!(store
            .read_task(&dir.path().join("General/nope.md"))
            .is_err());
    }

    #[test]
    fn depends_on_resolves_to_existing_files_in_same_project() {
        let dir = fixture_root();
        let root = dir.path();
        write(
            &root.join("General/c.md"),
            "---\ntitle: accarezzare\ndepends on: [a.md, b, manca.md, ../Spesa/latte.md, '']\n---\n",
        );
        let tasks = test_store(root).tasks(&root.join("General")).unwrap();
        let c = tasks.iter().find(|t| t.title == "accarezzare").unwrap();
        assert_eq!(
            c.depends_on,
            vec![root.join("General/a.md"), root.join("General/b.md")]
        );
        assert!(tasks
            .iter()
            .filter(|t| t.title != "accarezzare")
            .all(|t| t.depends_on.is_empty()));
    }

    #[test]
    fn read_task_tolerates_invalid_utf8() {
        let dir = fixture_root();
        let path = dir.path().join("General/bin.md");
        std::fs::write(&path, b"ok \xff fine").unwrap();
        let text = test_store(dir.path()).read_task(&path).unwrap();
        assert_eq!(text, "ok \u{FFFD} fine");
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
        let summary: Vec<(&str, usize, usize)> = projects
            .iter()
            .map(|p| (p.name.as_str(), p.open, p.total))
            .collect();
        assert_eq!(
            summary,
            vec![("General", 2, 3), ("alfa", 0, 0), ("Spesa", 1, 1)]
        );
        assert_eq!(projects[0].path, root.join("General"));
    }

    #[test]
    fn tasks_are_ordered_open_first_then_by_created() {
        let dir = fixture_root();
        let tasks = test_store(dir.path())
            .tasks(&dir.path().join("General"))
            .unwrap();
        assert_eq!(
            titles(&tasks),
            vec!["comprare le crocchette", "rotto", "comprare un gatto"]
        );
        assert_eq!(tasks[0].tags, vec!["gatto".to_string()]);
        assert!(tasks[1].invalid && !tasks[1].completed);
        assert!(tasks[2].completed);
    }

    #[test]
    fn task_without_frontmatter_uses_file_defaults() {
        let dir = fixture_root();
        let tasks = test_store(dir.path())
            .tasks(&dir.path().join("Spesa"))
            .unwrap();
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

    #[test]
    fn create_project_trims_and_validates() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let path = store.create_project("  DNNR ").unwrap();
        assert_eq!(path, dir.path().join("DNNR"));
        assert!(path.is_dir());
        for bad in ["", "   ", "a/b", ".nascosto"] {
            assert!(
                matches!(store.create_project(bad), Err(StoreError::InvalidName(_))),
                "{bad:?}"
            );
        }
        assert!(matches!(
            store.create_project("DNNR"),
            Err(StoreError::AlreadyExists(_))
        ));
    }

    #[test]
    fn create_subtask_depends_on_parent() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let general = dir.path().join("General");
        let parent = general.join("b.md");
        let child = store
            .create_task(&general, "Sfamare gatto", today(), Some(&parent))
            .unwrap();
        let text = std::fs::read_to_string(&child).unwrap();
        assert!(text.contains("depends_on: ['b.md']\n"), "{text}");
        let tasks = store.tasks(&general).unwrap();
        let entry = tasks.iter().find(|t| t.path == child).unwrap();
        assert_eq!(entry.depends_on, vec![parent]);
    }

    #[test]
    fn create_task_uses_slug_and_avoids_collisions() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let general = dir.path().join("General");
        let first = store
            .create_task(&general, " Torta Margherita ", today(), None)
            .unwrap();
        let second = store
            .create_task(&general, "torta margherita!", today(), None)
            .unwrap();
        let third = store
            .create_task(&general, "Torta margherita", today(), None)
            .unwrap();
        assert_eq!(first, general.join("torta-margherita.md"));
        assert_eq!(second, general.join("torta-margherita-2.md"));
        assert_eq!(third, general.join("torta-margherita-3.md"));
        let task = store
            .tasks(&general)
            .unwrap()
            .into_iter()
            .find(|t| t.path == first)
            .unwrap();
        assert_eq!(task.title, "Torta Margherita");
        assert_eq!(task.created, today());
        assert!(!task.completed);
        assert!(matches!(
            store.create_task(&general, " !! ", today(), None),
            Err(StoreError::InvalidName(_))
        ));
    }

    #[test]
    fn set_completed_round_trips_on_disk() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        store.set_completed(&a, true, today()).unwrap();
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("completed: 2026-12-10\n"));
        store.set_completed(&a, false, today()).unwrap();
        assert!(fs::read_to_string(&a).unwrap().contains("completed:\ntags"));
        let leftovers: Vec<_> = fs::read_dir(dir.path().join("General"))
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn set_completed_adds_frontmatter_and_keeps_body() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let latte = dir.path().join("Spesa/latte.md");
        store.set_completed(&latte, true, today()).unwrap();
        let content = fs::read_to_string(&latte).unwrap();
        assert!(content.starts_with("---\ntitle: latte\ncreated: "));
        assert!(content.contains("completed: 2026-12-10\n"));
        assert!(content.ends_with("---\nlatte intero\n"));
    }

    #[test]
    fn set_completed_refuses_invalid_yaml_and_leaves_file_alone() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let rotto = dir.path().join("General/rotto.md");
        let before = fs::read_to_string(&rotto).unwrap();
        let err = store.set_completed(&rotto, true, today()).unwrap_err();
        assert!(matches!(
            err,
            StoreError::Edit(task::EditError::InvalidFrontmatter)
        ));
        assert_eq!(fs::read_to_string(&rotto).unwrap(), before);
    }

    #[test]
    fn delete_uses_the_deleter() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        store.delete(&dir.path().join("General/a.md")).unwrap();
        store.delete(&dir.path().join("Spesa")).unwrap();
        assert!(!dir.path().join("General/a.md").exists());
        assert!(!dir.path().join("Spesa").exists());
    }

    #[test]
    fn set_completed_writes_through_symlink() {
        let dir = fixture_root();
        let elsewhere = tempfile::tempdir().unwrap();
        let real = elsewhere.path().join("vero.md");
        write(&real, "---\ntitle: vero\ncompleted:\n---\n");
        let link = dir.path().join("General/link.md");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        test_store(dir.path())
            .set_completed(&link, true, today())
            .unwrap();
        assert!(fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(fs::read_to_string(&real)
            .unwrap()
            .contains("completed: 2026-12-10"));
    }

    #[test]
    fn set_completed_keeps_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        fs::set_permissions(&a, fs::Permissions::from_mode(0o600)).unwrap();
        test_store(dir.path())
            .set_completed(&a, true, today())
            .unwrap();
        assert_eq!(
            fs::metadata(&a).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn open_tasks_are_ordered_by_priority_then_created() {
        let dir = fixture_root();
        let general = dir.path().join("General");
        write(
            &general.join("basso.md"),
            "---\ntitle: basso\ncreated: 2025-01-01\npriority: low\n---\n",
        );
        write(
            &general.join("alto.md"),
            "---\ntitle: alto\ncreated: 2026-06-01\npriority: HIGH\n---\n",
        );
        write(
            &general.join("fatto-alto.md"),
            "---\ntitle: fatto alto\ncreated: 2025-01-01\ncompleted: x\npriority: high\n---\n",
        );
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert_eq!(
            titles(&tasks),
            vec![
                "alto",
                "comprare le crocchette",
                "rotto",
                "basso",
                "fatto alto",
                "comprare un gatto"
            ]
        );
        assert_eq!(tasks[0].priority, task::Priority::High);
        assert_eq!(tasks[1].priority, task::Priority::Medium);
        assert_eq!(tasks[3].priority, task::Priority::Low);
    }

    #[test]
    fn set_title_trims_validates_and_keeps_file_name() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        store.set_title(&a, "  sfamare il gatto  ").unwrap();
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("title: sfamare il gatto\n"));
        assert!(matches!(
            store.set_title(&a, "   "),
            Err(StoreError::InvalidName(_))
        ));
        let rotto = dir.path().join("General/rotto.md");
        assert!(matches!(
            store.set_title(&rotto, "x"),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn notes_are_read_from_notes_folder_and_not_counted_as_tasks() {
        let dir = fixture_root();
        let root = dir.path();
        let general = root.join("General");
        write(
            &general.join("NOTES/zeta.md"),
            "---\ntitle: Zeta\ncompleted: 2026-01-01\npriority: high\ntags: [gatto]\n---\n",
        );
        write(&general.join("NOTES/alfa.md"), "solo testo\n");
        write(&general.join("NOTES/.nascosta.md"), "x");
        write(&general.join("NOTES/altro.txt"), "x");
        let store = test_store(root);
        let notes = store.notes(&general).unwrap();
        assert_eq!(titles(&notes), vec!["alfa", "Zeta"]);
        assert!(notes.iter().all(|n| n.note && !n.completed));
        assert_eq!(notes[1].priority, Priority::Medium);
        assert_eq!(notes[1].tags, vec!["gatto".to_string()]);
        assert!(store.tasks(&general).unwrap().iter().all(|t| !t.note));
        assert_eq!(store.projects().unwrap()[0].total, 3);
        assert!(store.notes(&root.join("Spesa")).unwrap().is_empty());
    }

    #[test]
    fn create_note_makes_notes_folder_and_avoids_collisions() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let spesa = dir.path().join("Spesa");
        let first = store
            .create_note(&spesa, " Razze di gatti ", today())
            .unwrap();
        let second = store
            .create_note(&spesa, "razze di gatti", today())
            .unwrap();
        assert_eq!(first, spesa.join("NOTES/razze-di-gatti.md"));
        assert_eq!(second, spesa.join("NOTES/razze-di-gatti-2.md"));
        assert_eq!(
            fs::read_to_string(&first).unwrap(),
            "---\ntitle: Razze di gatti\ncreated: 2026-12-10\ntags: []\n---\n"
        );
        assert_eq!(store.notes(&spesa).unwrap().len(), 2);
        assert!(matches!(
            store.create_note(&spesa, " !! ", today()),
            Err(StoreError::InvalidName(_))
        ));
    }

    #[test]
    fn set_priority_writes_only_that_line() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        let before = fs::read_to_string(&a).unwrap();
        store.set_priority(&a, task::Priority::High).unwrap();
        let after = fs::read_to_string(&a).unwrap();
        assert_eq!(
            after,
            before.replace("tags: [gatto]\n", "tags: [gatto]\npriority: high\n")
        );
        let rotto = dir.path().join("General/rotto.md");
        assert!(matches!(
            store.set_priority(&rotto, task::Priority::High),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn ai_groups_sit_between_low_and_completed() {
        let dir = fixture_root();
        let root = dir.path();
        let g = root.join("General");
        write(
            &g.join("basso.md"),
            "---\ntitle: basso\npriority: low\n---\n",
        );
        write(
            &g.join("coda.md"),
            "---\ntitle: coda\nassigned: [ai]\npriority: high\n---\n",
        );
        write(
            &g.join("lavoro.md"),
            "---\ntitle: lavoro\ntags: [AI]\nstatus: working\n---\n",
        );
        write(
            &g.join("testare.md"),
            "---\ntitle: testare\ntags: [AI]\nstatus: review\n---\n",
        );
        write(
            &g.join("fallito.md"),
            "---\ntitle: fallito\ncreated: 2026-01-01\ntags: [AI]\nstatus: failed\n---\n",
        );
        write(
            &g.join("approvato.md"),
            "---\ntitle: approvato\ncreated: 2025-01-01\ncompleted: 2026-12-10\nstatus: review\n---\n",
        );
        let tasks = test_store(root).tasks(&g).unwrap();
        assert_eq!(
            titles(&tasks),
            vec![
                "coda",
                "comprare le crocchette",
                "rotto",
                "basso",
                "lavoro",
                "fallito",
                "testare",
                "approvato",
                "comprare un gatto",
            ]
        );
        let groups: Vec<Group> = tasks.iter().map(TaskEntry::group).collect();
        assert_eq!(
            groups,
            vec![
                Group::High,
                Group::Medium,
                Group::Medium,
                Group::Low,
                Group::AiWorking,
                Group::Review,
                Group::Review,
                Group::Completed,
                Group::Completed,
            ]
        );
        assert_eq!(tasks[4].status, Some(Status::Working));
        assert!(
            tasks[0].is_ai() && !tasks[1].is_ai(),
            "l'assegnazione ad AI non sposta il task"
        );
    }

    #[test]
    fn toggle_in_list_adds_and_removes_ai_case_insensitively() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let store = test_store(dir.path());
        store
            .toggle_in_list(&a, ListField::Assigned, AI_ASSIGNEE)
            .unwrap();
        let content = fs::read_to_string(&a).unwrap();
        assert!(
            content.contains("tags: [gatto]\nassigned: [AI]\n"),
            "{content}"
        );
        fs::write(
            &a,
            "---\ntitle: x\ntags: [AI]\nassigned: [ai, pippo]\n---\n",
        )
        .unwrap();
        store
            .toggle_in_list(&a, ListField::Assigned, AI_ASSIGNEE)
            .unwrap();
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: x\ntags: [AI]\nassigned: [pippo]\n---\n"
        );
        let rotto = dir.path().join("General/rotto.md");
        assert!(matches!(
            store.toggle_in_list(&rotto, ListField::Assigned, AI_ASSIGNEE),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn set_status_and_ai_branch_write_their_lines() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let store = test_store(dir.path());
        store.set_status(&a, Some(Status::Working)).unwrap();
        store.set_ai_branch(&a, "ai/a").unwrap();
        let content = fs::read_to_string(&a).unwrap();
        assert!(
            content.ends_with("status: working\nai_branch: ai/a\n---\n"),
            "{content}"
        );
        let tasks = store.tasks(&dir.path().join("General")).unwrap();
        assert_eq!(
            tasks.iter().find(|t| t.path == a).unwrap().status,
            Some(Status::Working)
        );
    }

    #[test]
    fn project_config_requires_file_and_git_repo() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let general = dir.path().join("General");
        let err = store.project_config(&general).unwrap_err().to_string();
        assert!(err.contains(".project.yml"), "{err}");
        let repo = crate::testutil::configure_project(&general);
        assert_eq!(store.project_config(&general).unwrap().repo, repo);
        fs::remove_dir(repo.join(".git")).unwrap();
        let err = store.project_config(&general).unwrap_err().to_string();
        assert!(err.contains("non è un repository git"), "{err}");
        assert_eq!(
            store.projects().unwrap().len(),
            2,
            ".repo e .project.yml sono nascosti"
        );
    }

    #[test]
    fn append_report_adds_dated_section_after_body() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        store.append_report(&a, today(), "Fatto.\n\n").unwrap();
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: comprare le crocchette\ncreated: 2026-01-01\ncompleted:\ntags: [gatto]\n---\n\n## Report AI (2026-12-10)\n\nFatto.\n"
        );
        let latte = dir.path().join("Spesa/latte.md");
        fs::write(&latte, "senza a capo").unwrap();
        store.append_report(&latte, today(), "ok").unwrap();
        assert_eq!(
            fs::read_to_string(&latte).unwrap(),
            "senza a capo\n\n## Report AI (2026-12-10)\n\nok\n"
        );
    }
}

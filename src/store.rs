//! The filesystem seen as data: projects = folders, tasks = `.md` files.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, Local, NaiveDate};

use crate::task::{self, ListField, Parsed, Priority, Status};

pub const DEFAULT_PROJECT: &str = "General";

/// Subfolder of a project that holds the notes.
pub const NOTES_DIR: &str = "NOTES";

/// Value of `assigned:` that hands a task over to AI agents (case-insensitive).
pub const AI_ASSIGNEE: &str = "AI";

/// How to delete a file or a folder. In production: the macOS Trash.
pub type Deleter = fn(&Path) -> Result<(), String>;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("{}: {source}", path.display())]
    Io { path: PathBuf, source: io::Error },
    #[error("{0}")]
    InvalidName(String),
    #[error("already exists: {0}")]
    AlreadyExists(String),
    #[error(transparent)]
    Edit(#[from] task::EditError),
    #[error("Trash: {0}")]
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
    /// Assignees (`assigned:`), shown as `@name`.
    pub assigned: Vec<String>,
    pub priority: Priority,
    /// Unreadable frontmatter: shown with ⚠, checkbox disabled.
    pub invalid: bool,
    /// Required tasks (`depends_on`): existing files in the same project folder.
    pub depends_on: Vec<PathBuf>,
    /// Note (file in `NOTES/`): no checkbox, priority or requirements.
    pub note: bool,
    /// AI work status (`status:`); `None` for notes and unreadable tasks.
    pub status: Option<Status>,
}

/// Group of a task in the panel, in display order.
/// Notes have a separate group, handled by the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    High,
    Medium,
    Low,
    Completed,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Medium => "MEDIUM",
            Self::Low => "LOW",
            Self::Completed => "COMPLETED",
        }
    }
}

impl TaskEntry {
    /// `completed` wins over priority. Neither the assignment nor `status` moves the task: the
    /// UI shows the status next to the assignees.
    pub fn group(&self) -> Group {
        if self.completed {
            return Group::Completed;
        }
        match self.priority {
            Priority::High => Group::High,
            Priority::Medium => Group::Medium,
            Priority::Low => Group::Low,
        }
    }
}

/// Task of the AI queue with the requirements that block it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiTask {
    pub entry: TaskEntry,
    /// Open requirements the agent won't do in this round: requirements that are not completed,
    /// not in `review` and outside the queue, or in the queue but blocked themselves.
    pub blocked_by: Vec<PathBuf>,
}

/// AI work queue of a project (see `Store::ai_queue`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AiQueue {
    pub tasks: Vec<AiTask>,
    /// Tasks with invalid YAML: unknown whether they are assigned to AI.
    pub invalid: Vec<PathBuf>,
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

    /// Creates the root and the `General` project if missing.
    pub fn init(&self) -> Result<(), StoreError> {
        let general = self.root.join(DEFAULT_PROJECT);
        fs::create_dir_all(&general).map_err(io_err(&general))
    }

    /// Projects with counts: `General` first, then in case-insensitive alphabetical order.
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

    /// Tasks of a project by group (see `Group`), then by priority, `created` and path;
    /// among completed tasks priority doesn't matter.
    pub fn tasks(&self, project: &Path) -> Result<Vec<TaskEntry>, StoreError> {
        let mut out: Vec<TaskEntry> = md_files(project)?.iter().map(|p| load_task(p)).collect();
        out.sort_by_key(|t| {
            let group = t.group();
            // Among completed tasks priority doesn't matter.
            let rank = if group == Group::Completed {
                Priority::Medium
            } else {
                t.priority
            };
            (group, rank, t.created, t.path.clone())
        });
        Ok(out)
    }

    /// Notes of a project (`<project>/NOTES/*.md`), in case-insensitive alphabetical order of
    /// title, then by path. If the `NOTES` folder doesn't exist there are no notes.
    pub fn notes(&self, project: &Path) -> Result<Vec<TaskEntry>, StoreError> {
        let dir = project.join(NOTES_DIR);
        if !dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut out: Vec<TaskEntry> = md_files(&dir)?.iter().map(|p| load_note(p)).collect();
        out.sort_by_key(|n| (n.title.to_lowercase(), n.path.clone()));
        Ok(out)
    }

    /// Creates `<root>/<name>`. Rejects names that are empty, contain `/`, start with `.` or already exist.
    pub fn create_project(&self, name: &str) -> Result<PathBuf, StoreError> {
        let name = name.trim();
        if name.is_empty() || name.contains('/') || name.starts_with('.') {
            return Err(StoreError::InvalidName(format!(
                "Invalid project name: {name:?}"
            )));
        }
        let path = self.root.join(name);
        if path.exists() {
            return Err(StoreError::AlreadyExists(name.to_string()));
        }
        fs::create_dir(&path).map_err(io_err(&path))?;
        Ok(path)
    }

    /// Creates `<project>/<slug>.md` (or `-2`, `-3`, … if it already exists) with the initial frontmatter.
    /// With `parent`, the new task is a subtask: `depends_on` holds the parent's file name.
    pub fn create_task(
        &self,
        project: &Path,
        title: &str,
        today: NaiveDate,
        parent: Option<&Path>,
    ) -> Result<PathBuf, StoreError> {
        let title = title.trim();
        let slug = task::slugify(title)
            .ok_or_else(|| StoreError::InvalidName(format!("Invalid title: {title:?}")))?;
        let parent_name = parent.map(file_name);
        let content = task::render_new(title, today, parent_name.as_deref());
        create_unique(project, &slug, &content)
    }

    /// Like `create_task`, but the task is marked `author: AI` and gets `body`.
    pub fn create_ai_task(
        &self,
        project: &Path,
        title: &str,
        today: NaiveDate,
        parent: Option<&Path>,
        body: &str,
    ) -> Result<PathBuf, StoreError> {
        let title = title.trim();
        let slug = task::slugify(title)
            .ok_or_else(|| StoreError::InvalidName(format!("Invalid title: {title:?}")))?;
        let parent_name = parent.map(file_name);
        let content = task::render_ai_task(title, today, parent_name.as_deref(), body);
        create_unique(project, &slug, &content)
    }

    /// Creates `<project>/NOTES/<slug>.md` (creating `NOTES` if missing), with the same naming as
    /// `create_task` and a frontmatter without `completed:`.
    pub fn create_note(
        &self,
        project: &Path,
        title: &str,
        today: NaiveDate,
    ) -> Result<PathBuf, StoreError> {
        let title = title.trim();
        let slug = task::slugify(title)
            .ok_or_else(|| StoreError::InvalidName(format!("Invalid title: {title:?}")))?;
        let dir = project.join(NOTES_DIR);
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        create_unique(&dir, &slug, &task::render_note(title, today))
    }

    /// Checks (`done = true`, `completed: <today>`) or unchecks, with an atomic write.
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

    /// Sets the priority by editing only the `priority:` line, with an atomic write.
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

    /// Changes the title by editing only the `title:` line, with an atomic write.
    /// The file name stays the same, so the `depends_on` entries that reference it stay valid.
    pub fn set_title(&self, path: &Path, title: &str) -> Result<(), StoreError> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::InvalidName("The title can't be empty".into()));
        }
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        let meta = fs::metadata(path).ok();
        let updated = task::set_title(&content, title, &file_stem(path), file_date(meta.as_ref()))?;
        write_atomic(path, &updated)
    }

    /// Adds `value` to the `field` list if missing, otherwise removes it (in any letter case),
    /// rewriting the field's line.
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

    /// Rewrites the `field` list with `items` (a single-line list), with an atomic write.
    pub fn set_list(
        &self,
        path: &Path,
        field: ListField,
        items: &[String],
    ) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_list(content, field, items, title, created)
        })
    }

    /// Replaces the task body (everything after the frontmatter) with `body`, with an atomic
    /// write. The frontmatter is left byte for byte.
    pub fn replace_body(&self, path: &Path, body: &str) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        write_atomic(path, &task::replace_body(&content, body))
    }

    /// Sets or clears `status:` by editing only that line, with an atomic write.
    pub fn set_status(&self, path: &Path, status: Option<Status>) -> Result<(), StoreError> {
        self.edit(path, |content, title, created| {
            task::set_status(content, status, title, created)
        })
    }

    /// Appends `## AI Report (<today>)` and `text` to the end of the task body.
    pub fn append_report(
        &self,
        path: &Path,
        today: NaiveDate,
        text: &str,
    ) -> Result<(), StoreError> {
        let content = fs::read_to_string(path).map_err(io_err(path))?;
        write_atomic(path, &task::append_report(&content, today, text))
    }

    /// Folder of the project with that name: the exact name first, then case-insensitively.
    pub fn find_project(&self, name: &str) -> Result<Option<PathBuf>, StoreError> {
        let name = name.trim();
        let dirs: Vec<PathBuf> = visible_entries(&self.root)?
            .into_iter()
            .filter(|p| p.is_dir())
            .collect();
        let exact = dirs.iter().find(|p| file_name(p) == name);
        let loose = || {
            dirs.iter()
                .find(|p| file_name(p).to_lowercase() == name.to_lowercase())
        };
        Ok(exact.or_else(loose).cloned())
    }

    /// `path` if it's a task: a visible `.md` file directly inside a project folder of the root
    /// (so neither a note nor a file outside `~/.TODOS`).
    pub fn task_file(&self, path: &Path) -> Result<PathBuf, StoreError> {
        let not_task = || {
            StoreError::InvalidName(format!(
                "not a task of {}: {}",
                self.root.display(),
                path.display()
            ))
        };
        let file = fs::canonicalize(path).map_err(io_err(path))?;
        let root = fs::canonicalize(&self.root).map_err(io_err(&self.root))?;
        let project = file.parent().ok_or_else(not_task)?;
        let is_task = file.is_file()
            && file.extension().is_some_and(|e| e == "md")
            && !file_name(&file).starts_with('.')
            && !file_name(project).starts_with('.')
            && project.parent() == Some(root.as_path());
        if is_task {
            Ok(file)
        } else {
            Err(not_task())
        }
    }

    /// Open tasks of the project assigned to AI and not in `review`, with requirements before the
    /// tasks that depend on them; otherwise in the order of `tasks`.
    pub fn ai_queue(&self, project: &Path) -> Result<AiQueue, StoreError> {
        let all = self.tasks(project)?;
        let invalid = all
            .iter()
            .filter(|t| t.invalid)
            .map(|t| t.path.clone())
            .collect();
        let mut pending: Vec<&TaskEntry> = all
            .iter()
            .filter(|t| {
                !t.invalid
                    && !t.completed
                    && t.status != Some(Status::Review)
                    && t.assigned
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(AI_ASSIGNEE))
            })
            .collect();
        let queued: Vec<PathBuf> = pending.iter().map(|t| t.path.clone()).collect();
        let mut tasks: Vec<AiTask> = Vec::with_capacity(pending.len());
        while !pending.is_empty() {
            // The first task whose queued requirements have already been placed; with a cycle, the first one.
            let ready = pending
                .iter()
                .position(|t| {
                    t.depends_on.iter().all(|d| {
                        !queued.contains(d) || tasks.iter().any(|done| &done.entry.path == d)
                    })
                })
                .unwrap_or(0);
            let entry = pending.remove(ready);
            let blocked_by = entry
                .depends_on
                .iter()
                .filter(|d| match tasks.iter().find(|q| &q.entry.path == *d) {
                    Some(q) => !q.blocked_by.is_empty(),
                    None if queued.contains(d) => false,
                    None => all
                        .iter()
                        .find(|t| &t.path == *d)
                        .is_some_and(|t| !t.completed && t.status != Some(Status::Review)),
                })
                .cloned()
                .collect();
            tasks.push(AiTask {
                entry: entry.clone(),
                blocked_by,
            });
        }
        Ok(AiQueue { tasks, invalid })
    }

    /// Reads the file, applies `f(content, fallback title, fallback date)` and writes it back.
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

    /// Raw content of the file, for the preview. Non-UTF-8 bytes become `�`.
    pub fn read_task(&self, path: &Path) -> Result<String, StoreError> {
        let bytes = fs::read(path).map_err(io_err(path))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Moves a task or a whole project to the Trash (in production).
    pub fn delete(&self, path: &Path) -> Result<(), StoreError> {
        (self.deleter)(path).map_err(StoreError::Trash)
    }
}

/// Writes `content` to `<dir>/<slug>.md`, or `-2`, `-3`, … if the name is already taken.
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

/// Writes to `.<name>.tmp` (hidden, so ignored by the listing) and then `rename`s it over the original.
/// Follows symlinks (writes next to the real file, the link stays) and keeps permissions.
fn write_atomic(path: &Path, contents: &str) -> Result<(), StoreError> {
    let target = fs::canonicalize(path).map_err(io_err(path))?;
    let tmp = target.with_file_name(format!(".{}.tmp", file_name(&target)));
    fs::write(&tmp, contents).map_err(io_err(&tmp))?;
    if let Ok(meta) = fs::metadata(&target) {
        fs::set_permissions(&tmp, meta.permissions()).map_err(io_err(&tmp))?;
    }
    fs::rename(&tmp, &target).map_err(io_err(&target))
}

/// Entries of a folder, excluding names that start with `.`.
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

/// Visible `.md` files directly inside `dir` (subfolders don't count).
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

/// Creation date of the file (fallback: modification, then today).
fn file_date(meta: Option<&fs::Metadata>) -> NaiveDate {
    meta.and_then(|m| m.created().or_else(|_| m.modified()).ok())
        .map(|t| DateTime::<Local>::from(t).date_naive())
        .unwrap_or_else(|| Local::now().date_naive())
}

/// Never fails: an unreadable file becomes an `invalid` task.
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

/// A note is read like a task, but `completed`, `priority` and `depends_on` don't count.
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

/// Resolves the `depends_on` names in the task's folder: `.md` optional, no paths
/// (same project only), dropping files that don't exist and duplicates.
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
        assert!(a.starts_with("---\ntitle: buy cat food\n"), "{a}");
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
            "---\ntitle: pet the cat\ndepends on: [a.md, b, missing.md, ../Shopping/milk.md, '']\n---\n",
        );
        let tasks = test_store(root).tasks(&root.join("General")).unwrap();
        let c = tasks.iter().find(|t| t.title == "pet the cat").unwrap();
        assert_eq!(
            c.depends_on,
            vec![root.join("General/a.md"), root.join("General/b.md")]
        );
        assert!(tasks
            .iter()
            .filter(|t| t.title != "pet the cat")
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
        fs::create_dir(root.join("alpha")).unwrap();
        fs::create_dir(root.join(".hidden")).unwrap();
        write(&root.join("note.txt"), "not a project");
        let projects = test_store(root).projects().unwrap();
        let summary: Vec<(&str, usize, usize)> = projects
            .iter()
            .map(|p| (p.name.as_str(), p.open, p.total))
            .collect();
        assert_eq!(
            summary,
            vec![("General", 2, 3), ("alpha", 0, 0), ("Shopping", 1, 1)]
        );
        assert_eq!(projects[0].path, root.join("General"));
    }

    #[test]
    fn tasks_are_ordered_open_first_then_by_created() {
        let dir = fixture_root();
        let tasks = test_store(dir.path())
            .tasks(&dir.path().join("General"))
            .unwrap();
        assert_eq!(titles(&tasks), vec!["buy cat food", "broken", "buy a cat"]);
        assert_eq!(tasks[0].tags, vec!["cat".to_string()]);
        assert!(tasks[1].invalid && !tasks[1].completed);
        assert!(tasks[2].completed);
    }

    #[test]
    fn task_without_frontmatter_uses_file_defaults() {
        let dir = fixture_root();
        let tasks = test_store(dir.path())
            .tasks(&dir.path().join("Shopping"))
            .unwrap();
        assert_eq!(tasks.len(), 1);
        let t = &tasks[0];
        assert_eq!(t.title, "milk");
        assert_eq!(t.created, Local::now().date_naive());
        assert!(!t.completed && !t.invalid && t.tags.is_empty());
    }

    #[test]
    fn only_visible_md_files_are_tasks() {
        let dir = fixture_root();
        let general = dir.path().join("General");
        write(&general.join("readme.txt"), "x");
        write(&general.join(".secret.md"), "x");
        write(&general.join("sub/nested.md"), "x");
        write(&general.join(".a.md.tmp"), "x");
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert_eq!(tasks.len(), 3);
    }

    #[test]
    fn non_utf8_file_is_invalid_not_an_error() {
        let dir = fixture_root();
        let general = dir.path().join("General");
        fs::write(general.join("binary.md"), [0xff, 0xfe, 0x00]).unwrap();
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert!(tasks.iter().any(|t| t.title == "binary" && t.invalid));
    }

    #[test]
    fn create_project_trims_and_validates() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let path = store.create_project("  DNNR ").unwrap();
        assert_eq!(path, dir.path().join("DNNR"));
        assert!(path.is_dir());
        for bad in ["", "   ", "a/b", ".hidden"] {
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
            .create_task(&general, "Feed cat", today(), Some(&parent))
            .unwrap();
        let text = std::fs::read_to_string(&child).unwrap();
        assert!(text.contains("depends_on: ['b.md']\n"), "{text}");
        let tasks = store.tasks(&general).unwrap();
        let entry = tasks.iter().find(|t| t.path == child).unwrap();
        assert_eq!(entry.depends_on, vec![parent]);
    }

    #[test]
    fn create_ai_task_writes_author_and_body() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let general = dir.path().join("General");
        let path = store
            .create_ai_task(&general, " Buy cat food ", today(), None, "Body\n")
            .unwrap();
        // `buy-cat-food.md` is free: the fixture's `a.md` has that title but another name.
        assert_eq!(path, general.join("buy-cat-food.md"));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("\nauthor: AI\n---\n\nBody\n"), "{text}");
        let entry = store
            .tasks(&general)
            .unwrap()
            .into_iter()
            .find(|t| t.path == path)
            .unwrap();
        assert_eq!(entry.title, "Buy cat food");
        assert!(matches!(
            store.create_ai_task(&general, "!!", today(), None, ""),
            Err(StoreError::InvalidName(_))
        ));
        let parent = general.join("a.md");
        let child = store
            .create_ai_task(&general, "Child", today(), Some(&parent), "")
            .unwrap();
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
            .create_task(&general, " Sponge Cake ", today(), None)
            .unwrap();
        let second = store
            .create_task(&general, "sponge cake!", today(), None)
            .unwrap();
        let third = store
            .create_task(&general, "Sponge cake", today(), None)
            .unwrap();
        assert_eq!(first, general.join("sponge-cake.md"));
        assert_eq!(second, general.join("sponge-cake-2.md"));
        assert_eq!(third, general.join("sponge-cake-3.md"));
        let task = store
            .tasks(&general)
            .unwrap()
            .into_iter()
            .find(|t| t.path == first)
            .unwrap();
        assert_eq!(task.title, "Sponge Cake");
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
        let milk = dir.path().join("Shopping/milk.md");
        store.set_completed(&milk, true, today()).unwrap();
        let content = fs::read_to_string(&milk).unwrap();
        assert!(content.starts_with("---\ntitle: milk\ncreated: "));
        assert!(content.contains("completed: 2026-12-10\n"));
        assert!(content.ends_with("---\nwhole milk\n"));
    }

    #[test]
    fn set_completed_refuses_invalid_yaml_and_leaves_file_alone() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let broken = dir.path().join("General/broken.md");
        let before = fs::read_to_string(&broken).unwrap();
        let err = store.set_completed(&broken, true, today()).unwrap_err();
        assert!(matches!(
            err,
            StoreError::Edit(task::EditError::InvalidFrontmatter)
        ));
        assert_eq!(fs::read_to_string(&broken).unwrap(), before);
    }

    #[test]
    fn delete_uses_the_deleter() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        store.delete(&dir.path().join("General/a.md")).unwrap();
        store.delete(&dir.path().join("Shopping")).unwrap();
        assert!(!dir.path().join("General/a.md").exists());
        assert!(!dir.path().join("Shopping").exists());
    }

    #[test]
    fn set_completed_writes_through_symlink() {
        let dir = fixture_root();
        let elsewhere = tempfile::tempdir().unwrap();
        let real = elsewhere.path().join("real.md");
        write(&real, "---\ntitle: real\ncompleted:\n---\n");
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
            &general.join("low.md"),
            "---\ntitle: low\ncreated: 2025-01-01\npriority: low\n---\n",
        );
        write(
            &general.join("high.md"),
            "---\ntitle: high\ncreated: 2026-06-01\npriority: HIGH\n---\n",
        );
        write(
            &general.join("done-high.md"),
            "---\ntitle: done high\ncreated: 2025-01-01\ncompleted: x\npriority: high\n---\n",
        );
        let tasks = test_store(dir.path()).tasks(&general).unwrap();
        assert_eq!(
            titles(&tasks),
            vec![
                "high",
                "buy cat food",
                "broken",
                "low",
                "done high",
                "buy a cat"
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
        store.set_title(&a, "  feed the cat  ").unwrap();
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("title: feed the cat\n"));
        assert!(matches!(
            store.set_title(&a, "   "),
            Err(StoreError::InvalidName(_))
        ));
        let broken = dir.path().join("General/broken.md");
        assert!(matches!(
            store.set_title(&broken, "x"),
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
            "---\ntitle: Zeta\ncompleted: 2026-01-01\npriority: high\ntags: [cat]\n---\n",
        );
        write(&general.join("NOTES/alpha.md"), "just text\n");
        write(&general.join("NOTES/.hidden.md"), "x");
        write(&general.join("NOTES/other.txt"), "x");
        let store = test_store(root);
        let notes = store.notes(&general).unwrap();
        assert_eq!(titles(&notes), vec!["alpha", "Zeta"]);
        assert!(notes.iter().all(|n| n.note && !n.completed));
        assert_eq!(notes[1].priority, Priority::Medium);
        assert_eq!(notes[1].tags, vec!["cat".to_string()]);
        assert!(store.tasks(&general).unwrap().iter().all(|t| !t.note));
        assert_eq!(store.projects().unwrap()[0].total, 3);
        assert!(store.notes(&root.join("Shopping")).unwrap().is_empty());
    }

    #[test]
    fn create_note_makes_notes_folder_and_avoids_collisions() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let shopping = dir.path().join("Shopping");
        let first = store
            .create_note(&shopping, " Cat Breeds ", today())
            .unwrap();
        let second = store.create_note(&shopping, "cat breeds", today()).unwrap();
        assert_eq!(first, shopping.join("NOTES/cat-breeds.md"));
        assert_eq!(second, shopping.join("NOTES/cat-breeds-2.md"));
        assert_eq!(
            fs::read_to_string(&first).unwrap(),
            "---\ntitle: Cat Breeds\ncreated: 2026-12-10\ntags: []\n---\n"
        );
        assert_eq!(store.notes(&shopping).unwrap().len(), 2);
        assert!(matches!(
            store.create_note(&shopping, " !! ", today()),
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
            before.replace("tags: [cat]\n", "tags: [cat]\npriority: high\n")
        );
        let broken = dir.path().join("General/broken.md");
        assert!(matches!(
            store.set_priority(&broken, task::Priority::High),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn status_does_not_move_tasks_out_of_their_priority_group() {
        let dir = fixture_root();
        let root = dir.path();
        let g = root.join("General");
        write(&g.join("low.md"), "---\ntitle: low\npriority: low\n---\n");
        write(
            &g.join("queued.md"),
            "---\ntitle: queued\nassigned: [ai]\npriority: high\n---\n",
        );
        write(
            &g.join("work.md"),
            "---\ntitle: work\ntags: [AI]\nstatus: working\n---\n",
        );
        write(
            &g.join("to-test.md"),
            "---\ntitle: to test\ntags: [AI]\nstatus: review\n---\n",
        );
        write(
            &g.join("failed.md"),
            "---\ntitle: failed\ncreated: 2026-01-01\ntags: [AI]\nstatus: failed\n---\n",
        );
        write(
            &g.join("approved.md"),
            "---\ntitle: approved\ncreated: 2025-01-01\ncompleted: 2026-12-10\nstatus: review\n---\n",
        );
        let tasks = test_store(root).tasks(&g).unwrap();
        let groups: Vec<Group> = tasks.iter().map(TaskEntry::group).collect();
        assert_eq!(
            titles(&tasks),
            vec![
                "queued",
                "buy cat food",
                "failed",
                "broken",
                "to test",
                "work",
                "low",
                "approved",
                "buy a cat",
            ]
        );
        assert_eq!(
            groups,
            vec![
                Group::High,
                Group::Medium,
                Group::Medium,
                Group::Medium,
                Group::Medium,
                Group::Medium,
                Group::Low,
                Group::Completed,
                Group::Completed,
            ]
        );
        assert_eq!(tasks[5].status, Some(Status::Working));
        assert_eq!(
            tasks[0].assigned,
            vec!["ai".to_string()],
            "assigning to AI doesn't move the task"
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
            content.contains("tags: [cat]\nassigned: [AI]\n"),
            "{content}"
        );
        fs::write(
            &a,
            "---\ntitle: x\ntags: [AI]\nassigned: [ai, alice]\n---\n",
        )
        .unwrap();
        store
            .toggle_in_list(&a, ListField::Assigned, AI_ASSIGNEE)
            .unwrap();
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: x\ntags: [AI]\nassigned: [alice]\n---\n"
        );
        let broken = dir.path().join("General/broken.md");
        assert!(matches!(
            store.toggle_in_list(&broken, ListField::Assigned, AI_ASSIGNEE),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }
    fn ai_paths(queue: &AiQueue) -> Vec<String> {
        queue
            .tasks
            .iter()
            .map(|t| file_name(&t.entry.path))
            .collect()
    }

    #[test]
    fn ai_queue_selects_open_ai_tasks_with_requirements_first() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("P");
        // `after` depends on `before`: even though it's HIGH, it comes later.
        write(
            &p.join("after.md"),
            "---\npriority: high\nassigned: [AI]\ndepends_on: [before]\n---\n",
        );
        write(
            &p.join("before.md"),
            "---\npriority: low\nassigned: ai\n---\n",
        );
        write(&p.join("other.md"), "---\nassigned: [alice]\n---\n");
        write(
            &p.join("done.md"),
            "---\nassigned: [AI]\ncompleted: 2026-01-01\n---\n",
        );
        write(
            &p.join("to-review.md"),
            "---\nassigned: [AI]\nstatus: review\n---\n",
        );
        write(
            &p.join("failed.md"),
            "---\nassigned: [AI]\nstatus: failed\n---\n",
        );
        write(&p.join("tag.md"), "---\ntags: [AI]\n---\n");
        write(&p.join("broken.md"), "---\nassigned: [AI\n---\n");
        write(&p.join("NOTES/note.md"), "---\nassigned: [AI]\n---\n");
        let store = test_store(dir.path());
        let queue = store.ai_queue(&p).unwrap();
        // `failed` stays in its priority group (MEDIUM); `after` waits for `before`.
        assert_eq!(ai_paths(&queue), vec!["failed.md", "before.md", "after.md"]);
        assert!(queue.tasks.iter().all(|t| t.blocked_by.is_empty()));
        assert_eq!(queue.invalid, vec![p.join("broken.md")]);
    }

    #[test]
    fn ai_queue_blocks_on_open_requirements_outside_the_queue() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("P");
        write(&p.join("human.md"), "---\nassigned: [alice]\n---\n");
        write(&p.join("reviewed.md"), "---\nstatus: review\n---\n");
        write(
            &p.join("a.md"),
            "---\nassigned: [AI]\ndepends_on: [human, reviewed]\n---\n",
        );
        write(
            &p.join("b.md"),
            "---\nassigned: [AI]\ndepends_on: [a]\n---\n",
        );
        write(
            &p.join("c.md"),
            "---\nassigned: [AI]\ndepends_on: [reviewed]\n---\n",
        );
        let store = test_store(dir.path());
        let queue = store.ai_queue(&p).unwrap();
        assert_eq!(ai_paths(&queue), vec!["a.md", "b.md", "c.md"]);
        let blocked: Vec<Vec<PathBuf>> = queue.tasks.iter().map(|t| t.blocked_by.clone()).collect();
        assert_eq!(
            blocked,
            vec![vec![p.join("human.md")], vec![p.join("a.md")], vec![]]
        );
    }

    #[test]
    fn ai_queue_survives_dependency_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("P");
        write(
            &p.join("a.md"),
            "---\nassigned: [AI]\ndepends_on: [b]\n---\n",
        );
        write(
            &p.join("b.md"),
            "---\nassigned: [AI]\ndepends_on: [a]\n---\n",
        );
        let store = test_store(dir.path());
        assert_eq!(ai_paths(&store.ai_queue(&p).unwrap()), vec!["a.md", "b.md"]);
    }

    #[test]
    fn set_status_and_append_report_write_the_file() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        store.set_status(&a, Some(Status::Working)).unwrap();
        store.append_report(&a, today(), "done").unwrap();
        let content = fs::read_to_string(&a).unwrap();
        assert!(content.contains("\nstatus: working\n---\n"), "{content}");
        assert!(
            content.ends_with("---\n\n## AI Report (2026-12-10)\n\ndone\n"),
            "{content}"
        );
    }

    #[test]
    fn set_list_and_replace_body_write_the_file() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        let a = dir.path().join("General/a.md");
        store
            .set_list(&a, ListField::Tags, &["x".into(), "y z".into()])
            .unwrap();
        store.replace_body(&a, "new body").unwrap();
        assert_eq!(
            fs::read_to_string(&a).unwrap(),
            "---\ntitle: buy cat food\ncreated: 2026-01-01\ncompleted:\ntags: [x, 'y z']\n---\n\nnew body\n"
        );
        let broken = dir.path().join("General/broken.md");
        assert!(matches!(
            store.set_list(&broken, ListField::Tags, &[]),
            Err(StoreError::Edit(task::EditError::InvalidFrontmatter))
        ));
    }

    #[test]
    fn find_project_prefers_exact_name_then_ignores_case() {
        let dir = fixture_root();
        let store = test_store(dir.path());
        assert_eq!(
            store.find_project("shopping").unwrap(),
            Some(dir.path().join("Shopping"))
        );
        assert_eq!(
            store.find_project("General").unwrap(),
            Some(dir.path().join("General"))
        );
        assert_eq!(store.find_project("Nope").unwrap(), None);
    }

    #[test]
    fn task_file_accepts_only_tasks_inside_the_root() {
        let dir = fixture_root();
        let root = dir.path();
        write(&root.join("General/NOTES/n.md"), "note\n");
        write(&root.join("outside.md"), "x\n");
        let store = test_store(root);
        assert!(store.task_file(&root.join("General/a.md")).is_ok());
        assert!(store.task_file(&root.join("General/NOTES/n.md")).is_err());
        assert!(store.task_file(&root.join("outside.md")).is_err());
        assert!(store
            .task_file(&root.join("General/../General/a.md"))
            .is_ok());
        assert!(store.task_file(&root.join("General/missing.md")).is_err());
        let outside = tempfile::tempdir().unwrap();
        write(&outside.path().join("P/x.md"), "x\n");
        assert!(store.task_file(&outside.path().join("P/x.md")).is_err());
    }
}

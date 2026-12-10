//! TUI state and key handling. No terminal: testable with fake events.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::store::{ProjectSummary, Store, StoreError, TaskEntry, AI_ASSIGNEE};
use crate::task::ListField;
use crate::tree::{self, TaskRow};

const INVALID_YAML: &str = "⚠ invalid YAML: fix the file in Sublime before editing it from the app";
const NOTE_NOT_TASK: &str = "Notes can't be completed and have no priority or subtasks";

/// Opens a file in an external editor. In production: Sublime Text.
pub trait Opener {
    fn open(&self, path: &Path) -> Result<(), String>;
}

/// What `y` does in the confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Moves `target` to the Trash.
    Delete,
}

/// Panel that receives the keys. `l`/`→` moves forward (Projects → Tasks → Preview), `h`/`←` goes back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Projects,
    Tasks,
    Preview,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputKind {
    Project,
    Task,
    /// Subtask (`N`): the new task depends on the `parent` file, whose title is `title`.
    Subtask {
        parent: PathBuf,
        title: String,
    },
    /// Note (`A`): file in the project's `NOTES` subfolder.
    Note,
    /// Renames (`r`) the task in the `path` file: changes only `title:`, not the file name.
    Rename {
        path: PathBuf,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Input {
        kind: InputKind,
        buffer: String,
    },
    Confirm {
        target: PathBuf,
        prompt: String,
        action: ConfirmAction,
    },
}

pub struct App {
    store: Store,
    opener: Box<dyn Opener>,
    clock: fn() -> NaiveDate,
    pub focus: Focus,
    pub mode: Mode,
    pub projects: Vec<ProjectSummary>,
    pub project_sel: usize,
    /// Rows of the task panel: the visible tasks (already filtered if `hide_completed`) as a tree,
    /// with dependents nested under their requirements. A task may appear more than once.
    /// Notes (unless `hide_notes`) sit at level 0 between open and completed tasks.
    pub tasks: Vec<TaskRow>,
    pub task_sel: usize,
    /// Raw content of the selected task; `None` if there is no task.
    pub preview: Option<String>,
    /// First visible line of the preview. Resets to 0 when the selected task changes.
    pub preview_scroll: u16,
    preview_path: Option<PathBuf>,
    pub hide_completed: bool,
    pub hide_notes: bool,
    pub status: Option<String>,
    pub should_quit: bool,
}

impl App {
    pub fn new(store: Store, opener: Box<dyn Opener>, clock: fn() -> NaiveDate) -> Self {
        let mut app = Self {
            store,
            opener,
            clock,
            focus: Focus::Projects,
            mode: Mode::Normal,
            projects: Vec::new(),
            project_sel: 0,
            tasks: Vec::new(),
            task_sel: 0,
            preview: None,
            preview_scroll: 0,
            preview_path: None,
            hide_completed: false,
            hide_notes: false,
            status: None,
            should_quit: false,
        };
        app.reload();
        app
    }

    /// Reloads from disk keeping the same project and the same task (by path) selected.
    /// Doesn't touch `mode`.
    pub fn reload(&mut self) {
        let project = self.selected_project().map(|p| p.path.clone());
        let task = self.selected_task().map(|t| t.path.clone());
        self.reload_keeping(project, task);
    }

    pub fn selected_project(&self) -> Option<&ProjectSummary> {
        self.projects.get(self.project_sel)
    }

    pub fn selected_task(&self) -> Option<&TaskEntry> {
        self.tasks.get(self.task_sel).map(|r| &r.task)
    }

    /// Pasted text (bracketed paste): goes into the input field as text, never as keys.
    /// Newlines and tabs become spaces; outside input mode it is ignored.
    pub fn handle_paste(&mut self, text: &str) {
        if let Mode::Input { buffer, .. } = &mut self.mode {
            let cleaned = text
                .chars()
                .map(|c| if c.is_whitespace() { ' ' } else { c })
                .filter(|c| !c.is_control());
            buffer.extend(cleaned);
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind != KeyEventKind::Press {
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        self.status = None;
        match std::mem::replace(&mut self.mode, Mode::Normal) {
            Mode::Normal => self.handle_normal(key.code),
            Mode::Input { kind, buffer } => self.handle_input(kind, buffer, key.code),
            Mode::Confirm { target, action, .. } => self.handle_confirm(&target, action, key.code),
        }
    }

    fn handle_normal(&mut self, code: KeyCode) {
        use KeyCode::*;
        match (self.focus, code) {
            (_, Char('q')) => self.should_quit = true,
            (_, Char('c')) => {
                self.hide_completed = !self.hide_completed;
                self.reload();
            }
            (_, Char('a')) => {
                self.hide_notes = !self.hide_notes;
                self.reload();
            }
            (_, Char('A')) if self.selected_project().is_some() => {
                self.mode = Mode::Input {
                    kind: InputKind::Note,
                    buffer: String::new(),
                };
            }
            (focus, Char('n')) => {
                let kind = if focus == Focus::Projects {
                    InputKind::Project
                } else {
                    InputKind::Task
                };
                self.mode = Mode::Input {
                    kind,
                    buffer: String::new(),
                };
            }
            (Focus::Tasks | Focus::Preview, Char('N')) => {
                if self.selected_task().is_some_and(|t| t.note) {
                    self.status = Some(NOTE_NOT_TASK.into());
                } else if let Some(t) = self.selected_task() {
                    self.mode = Mode::Input {
                        kind: InputKind::Subtask {
                            parent: t.path.clone(),
                            title: t.title.clone(),
                        },
                        buffer: String::new(),
                    };
                }
            }
            (Focus::Tasks | Focus::Preview, Char('r')) => self.start_rename(),
            (_, Char('d')) => self.ask_delete(),

            (Focus::Projects, Up | Char('k')) => self.move_project(-1),
            (Focus::Projects, Down | Char('j')) => self.move_project(1),
            (Focus::Projects, Right | Char('l') | Enter) => self.focus = Focus::Tasks,

            (Focus::Tasks, Up | Char('k')) => self.move_task(-1),
            (Focus::Tasks, Down | Char('j')) => self.move_task(1),
            (Focus::Tasks, Right | Char('l')) if self.selected_task().is_some() => {
                self.focus = Focus::Preview
            }
            (Focus::Tasks, Left | Char('h') | Esc | Backspace) => self.focus = Focus::Projects,

            (Focus::Preview, Up | Char('k')) => {
                self.preview_scroll = self.preview_scroll.saturating_sub(1)
            }
            (Focus::Preview, Down | Char('j')) => {
                self.preview_scroll = self.preview_scroll.saturating_add(1).min(self.max_scroll())
            }
            (Focus::Preview, Left | Char('h') | Esc | Backspace) => self.focus = Focus::Tasks,

            (Focus::Tasks | Focus::Preview, Enter) => self.open_selected_task(),
            (Focus::Tasks | Focus::Preview, Char(' ')) => self.toggle_selected(),
            (Focus::Tasks | Focus::Preview, Char('p')) => self.cycle_priority(),
            (Focus::Tasks | Focus::Preview, Char('x')) => self.toggle_ai(),
            _ => {}
        }
    }

    fn handle_input(&mut self, kind: InputKind, mut buffer: String, code: KeyCode) {
        match code {
            KeyCode::Esc => {}
            KeyCode::Enter => self.submit(kind, buffer),
            KeyCode::Backspace => {
                buffer.pop();
                self.mode = Mode::Input { kind, buffer };
            }
            KeyCode::Char(c) => {
                buffer.push(c);
                self.mode = Mode::Input { kind, buffer };
            }
            _ => self.mode = Mode::Input { kind, buffer },
        }
    }

    /// Creates the project or the task. On error the input stays open with the typed text.
    fn submit(&mut self, kind: InputKind, buffer: String) {
        let result = match &kind {
            InputKind::Project => self.store.create_project(&buffer).map(|p| (Some(p), None)),
            InputKind::Task | InputKind::Subtask { .. } => {
                let Some(project) = self.selected_project().map(|p| p.path.clone()) else {
                    return;
                };
                let parent = match &kind {
                    InputKind::Subtask { parent, .. } => Some(parent.as_path()),
                    _ => None,
                };
                self.store
                    .create_task(&project, &buffer, (self.clock)(), parent)
                    .map(|t| (Some(project), Some(t)))
            }
            InputKind::Note => {
                let Some(project) = self.selected_project().map(|p| p.path.clone()) else {
                    return;
                };
                let created = self.store.create_note(&project, &buffer, (self.clock)());
                if created.is_ok() {
                    // The newly created note must be visible, even if notes were hidden.
                    self.hide_notes = false;
                }
                created.map(|n| (Some(project), Some(n)))
            }
            InputKind::Rename { path } => {
                let project = self.selected_project().map(|p| p.path.clone());
                self.store
                    .set_title(path, &buffer)
                    .map(|()| (project, Some(path.clone())))
            }
        };
        match result {
            Ok((project, task)) => self.reload_keeping(project, task),
            Err(e) => {
                self.status = Some(e.to_string());
                self.mode = Mode::Input { kind, buffer };
            }
        }
    }

    fn handle_confirm(&mut self, target: &Path, action: ConfirmAction, code: KeyCode) {
        if !matches!(code, KeyCode::Char('y' | 'Y')) {
            self.status = Some("Cancelled".into());
            return;
        }
        match action {
            ConfirmAction::Delete => match self.store.delete(target) {
                Ok(()) => {
                    self.status = Some("Moved to the Trash".into());
                    self.reload();
                }
                Err(e) => self.status = Some(e.to_string()),
            },
        }
    }

    /// Opens the input pre-filled with the current title.
    fn start_rename(&mut self) {
        let Some(t) = self.selected_task() else {
            return;
        };
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return;
        }
        self.mode = Mode::Input {
            kind: InputKind::Rename {
                path: t.path.clone(),
            },
            buffer: t.title.clone(),
        };
    }

    fn ask_delete(&mut self) {
        let request = match self.focus {
            Focus::Projects => self.selected_project().map(|p| {
                (
                    p.path.clone(),
                    format!("Move \"{}\" and {} task(s) to the Trash?", p.name, p.total),
                )
            }),
            Focus::Tasks | Focus::Preview => self.selected_task().map(|t| {
                (
                    t.path.clone(),
                    format!("Move \"{}\" to the Trash?", t.title),
                )
            }),
        };
        if let Some((target, prompt)) = request {
            self.mode = Mode::Confirm {
                target,
                prompt,
                action: ConfirmAction::Delete,
            };
        }
    }

    fn move_project(&mut self, delta: isize) {
        let next = step(self.project_sel, delta, self.projects.len());
        if next != self.project_sel {
            self.project_sel = next;
            self.load_tasks(None, 0);
        }
    }

    fn move_task(&mut self, delta: isize) {
        self.task_sel = step(self.task_sel, delta, self.tasks.len());
        self.load_preview();
    }

    fn open_selected_task(&mut self) {
        let Some(t) = self.selected_task() else {
            return;
        };
        if let Err(e) = self.opener.open(&t.path) {
            self.status = Some(e);
        }
    }

    /// From the task list the cursor stays on the same row, so several tasks can be checked in a row.
    /// From the preview it follows the task instead, because that very file is being read.
    fn toggle_selected(&mut self) {
        let Some(t) = self.selected_task() else {
            return;
        };
        if t.note {
            self.status = Some(NOTE_NOT_TASK.into());
            return;
        }
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return;
        }
        let (path, done) = (t.path.clone(), !t.completed);
        match self.store.set_completed(&path, done, (self.clock)()) {
            Ok(()) if self.focus == Focus::Preview => self.reload(),
            Ok(()) => {
                let project = self.selected_project().map(|p| p.path.clone());
                self.reload_keeping(project, None);
            }
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// MEDIUM → HIGH → LOW → MEDIUM. The cursor follows the task, so `p` can be pressed several times in a row.
    fn cycle_priority(&mut self) {
        let Some(t) = self.selected_task() else {
            return;
        };
        if t.note {
            self.status = Some(NOTE_NOT_TASK.into());
            return;
        }
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return;
        }
        let (path, next) = (t.path.clone(), t.priority.next());
        match self.store.set_priority(&path, next) {
            Ok(()) => self.reload(),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// The selected task, if it can be edited; otherwise explains why in the status line.
    fn editable_task(&mut self) -> Option<TaskEntry> {
        let t = self.selected_task()?.clone();
        if t.note {
            self.status = Some(NOTE_NOT_TASK.into());
            return None;
        }
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return None;
        }
        Some(t)
    }

    /// Assigns the task to AI (`assigned:`) or removes the assignment. Doesn't move the task.
    fn toggle_ai(&mut self) {
        let Some(t) = self.editable_task() else {
            return;
        };
        match self
            .store
            .toggle_in_list(&t.path, ListField::Assigned, AI_ASSIGNEE)
        {
            Ok(()) => self.reload(),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// Reloads projects, tasks and preview. Selects the given paths if they still exist,
    /// otherwise the index closest to the current one.
    fn reload_keeping(&mut self, project: Option<PathBuf>, task: Option<PathBuf>) {
        match self.store.projects() {
            Ok(p) => self.projects = p,
            Err(e) => {
                self.status = Some(e.to_string());
                return;
            }
        }
        let found = project
            .as_ref()
            .and_then(|path| self.projects.iter().position(|p| &p.path == path));
        if project.is_some() && found.is_none() {
            // The open project disappeared from disk: go back to the project list.
            self.focus = Focus::Projects;
        }
        self.project_sel = found.unwrap_or_else(|| nearest(self.project_sel, self.projects.len()));
        self.load_tasks(task, self.task_sel);
    }

    /// Loads tasks and notes of the selected project and then the preview.
    fn load_tasks(&mut self, task: Option<PathBuf>, index: usize) {
        self.tasks = match self.selected_project().map(|p| p.path.clone()) {
            None => Vec::new(),
            Some(project) => match self.project_rows(&project) {
                Ok(rows) => rows,
                Err(e) => {
                    self.status = Some(e.to_string());
                    Vec::new()
                }
            },
        };
        let found = task.and_then(|path| self.tasks.iter().position(|r| r.task.path == path));
        self.task_sel = found.unwrap_or_else(|| nearest(index, self.tasks.len()));
        self.load_preview();
    }

    /// Tasks as a tree, then the notes right before the first completed level-0 task.
    fn project_rows(&self, project: &Path) -> Result<Vec<TaskRow>, StoreError> {
        let mut tasks = self.store.tasks(project)?;
        if self.hide_completed {
            tasks.retain(|t| !t.completed);
        }
        let mut rows = tree::nest(tasks);
        if !self.hide_notes {
            let at = rows
                .iter()
                .position(|r| r.depth == 0 && r.task.completed)
                .unwrap_or(rows.len());
            let notes = self.store.notes(project)?;
            rows.splice(
                at..at,
                notes.into_iter().map(|task| TaskRow { task, depth: 0 }),
            );
        }
        Ok(rows)
    }

    /// Re-reads the file of the selected task. Scrolling resets to zero only if the task changed.
    fn load_preview(&mut self) {
        let path = self.selected_task().map(|t| t.path.clone());
        if path != self.preview_path {
            self.preview_scroll = 0;
        }
        self.preview = path.as_ref().map(|p| match self.store.read_task(p) {
            Ok(text) => text,
            Err(e) => format!("⚠ {e}"),
        });
        self.preview_path = path;
        self.preview_scroll = self.preview_scroll.min(self.max_scroll());
        if self.preview.is_none() && self.focus == Focus::Preview {
            self.focus = Focus::Tasks;
        }
    }

    /// Scrolling is allowed until the last line of the file is at the top of the panel.
    fn max_scroll(&self) -> u16 {
        let lines = self.preview.as_deref().map_or(0, |p| p.lines().count());
        u16::try_from(lines.saturating_sub(1)).unwrap_or(u16::MAX)
    }
}

/// Moves an index by `delta` staying within `0..len`.
fn step(index: usize, delta: isize, len: usize) -> usize {
    index
        .saturating_add_signed(delta)
        .min(len.saturating_sub(1))
}

/// The valid index closest to `index` in a list of `len` items.
fn nearest(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{
        app_with, fixture_root, press, type_text, write, FailingOpener, RecordingOpener,
    };
    use ratatui::crossterm::event::{KeyCode::*, KeyModifiers};
    use std::fs;

    fn project_names(app: &App) -> Vec<&str> {
        app.projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn task_titles(app: &App) -> Vec<&str> {
        app.tasks.iter().map(|r| r.task.title.as_str()).collect()
    }

    /// Focus on General's tasks: [cat food (open), broken (⚠), cat (completed)].
    fn open_general(root: &Path, opener: impl Opener + 'static) -> App {
        let mut app = app_with(root, opener);
        press(&mut app, &[Char('l')]);
        app
    }

    // --- Startup and navigation ---

    #[test]
    fn starts_on_projects_with_first_project_tasks_and_preview_loaded() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(project_names(&app), vec!["General", "Shopping"]);
        assert_eq!(app.project_sel, 0);
        assert_eq!(
            task_titles(&app),
            vec!["buy cat food", "broken", "buy a cat"]
        );
        assert_eq!(app.task_sel, 0);
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("title: buy cat food"));
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn project_movement_is_clamped() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Up, Char('k')]);
        assert_eq!(app.project_sel, 0);
        press(&mut app, &[Down, Char('j'), Down]);
        assert_eq!(app.project_sel, 1);
        press(&mut app, &[Char('k')]);
        assert_eq!(app.project_sel, 0);
    }

    #[test]
    fn moving_project_selection_loads_its_tasks_and_preview() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('j')]);
        assert_eq!(task_titles(&app), vec!["milk"]);
        assert_eq!(app.task_sel, 0);
        assert_eq!(app.preview.as_deref(), Some("whole milk\n"));
        assert_eq!(app.focus, Focus::Projects);
    }

    #[test]
    fn l_and_h_move_focus_along_projects_tasks_preview() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('h')]);
        assert_eq!(app.focus, Focus::Projects);
        press(&mut app, &[Char('l')]);
        assert_eq!(app.focus, Focus::Tasks);
        press(&mut app, &[Right]);
        assert_eq!(app.focus, Focus::Preview);
        press(&mut app, &[Char('l')]);
        assert_eq!(app.focus, Focus::Preview);
        press(&mut app, &[Left]);
        assert_eq!(app.focus, Focus::Tasks);
        press(&mut app, &[Char('h')]);
        assert_eq!(app.focus, Focus::Projects);
    }

    #[test]
    fn enter_on_project_focuses_tasks_and_esc_backspace_go_back() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Enter]);
        assert_eq!(app.focus, Focus::Tasks);
        assert_eq!(app.project_sel, 1);
        press(&mut app, &[Char('l'), Esc]);
        assert_eq!(app.focus, Focus::Tasks);
        press(&mut app, &[Backspace]);
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(app.project_sel, 1, "the project being left stays selected");
    }

    #[test]
    fn preview_needs_a_task_to_take_focus() {
        let dir = fixture_root();
        fs::create_dir(dir.path().join("Void")).unwrap();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Down, Char('l'), Char('l')]);
        assert_eq!(app.focus, Focus::Tasks);
        assert_eq!(app.preview, None);
    }

    #[test]
    fn task_movement_updates_preview_and_keeps_project() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('j'), Char('j'), Char('j')]);
        assert_eq!(app.task_sel, 2);
        assert_eq!(app.project_sel, 0);
        assert!(app.preview.as_deref().unwrap().contains("title: buy a cat"));
        press(&mut app, &[Up]);
        assert_eq!(app.task_sel, 1);
        assert!(app.preview.as_deref().unwrap().contains("[unclosed"));
    }

    #[test]
    fn preview_scrolls_when_focused_clamped_to_content() {
        let dir = fixture_root();
        let lines: String = (1..=10).map(|i| format!("line {i}\n")).collect();
        write(&dir.path().join("Shopping/milk.md"), &lines);
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(
            &mut app,
            &[Down, Char('l'), Char('l'), Char('j'), Down, Char('j')],
        );
        assert_eq!(app.preview_scroll, 3);
        press(&mut app, &[Char('k')]);
        assert_eq!(app.preview_scroll, 2);
        press(&mut app, &[Char('j'); 20]);
        assert_eq!(app.preview_scroll, 9, "the last line stays visible");
        press(&mut app, &[Up; 20]);
        assert_eq!(app.preview_scroll, 0);
    }

    #[test]
    fn preview_scroll_resets_when_task_changes() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char('j')]);
        assert_eq!(app.preview_scroll, 1);
        press(&mut app, &[Char('h'), Char('j')]);
        assert_eq!(app.preview_scroll, 0);
    }

    #[test]
    fn q_and_ctrl_c_quit() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('q')]);
        assert!(app.should_quit);
        let mut app = app_with(dir.path(), RecordingOpener::default());
        app.handle_key(KeyEvent::new(Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit);
    }

    // --- Reload from disk ---

    #[test]
    fn reload_keeps_selection_on_same_project_path() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::create_dir(dir.path().join("Aaa")).unwrap();
        app.reload();
        assert_eq!(project_names(&app), vec!["General", "Aaa", "Shopping"]);
        assert_eq!(app.project_sel, 2);
        assert_eq!(task_titles(&app), vec!["milk"]);
    }

    #[test]
    fn reload_keeps_selection_on_same_task_path() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        write(
            &dir.path().join("General/0.md"),
            "---\ntitle: first\ncreated: 2025-01-01\n---\n",
        );
        app.reload();
        assert_eq!(app.tasks[app.task_sel].task.title, "broken");
    }

    #[test]
    fn reload_moves_to_nearest_when_selected_project_disappears() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::remove_dir_all(dir.path().join("Shopping")).unwrap();
        app.reload();
        assert_eq!(app.project_sel, 0);
        assert_eq!(task_titles(&app).len(), 3);
    }

    #[test]
    fn reload_returns_focus_to_projects_when_open_project_vanishes() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('l'), Char('l')]);
        fs::remove_dir_all(dir.path().join("Shopping")).unwrap();
        app.reload();
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(project_names(&app), vec!["General"]);
    }

    #[test]
    fn reload_refreshes_preview_and_keeps_scroll() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char('j')]);
        let edited = fs::read_to_string(&a).unwrap() + "note added by hand\n";
        fs::write(&a, edited).unwrap();
        app.reload();
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("note added by hand"));
        assert_eq!(app.preview_scroll, 1);
        assert_eq!(app.focus, Focus::Preview);
    }

    #[test]
    fn reload_during_input_keeps_buffer() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "cake");
        fs::write(dir.path().join("General/new.md"), "x").unwrap();
        app.reload();
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Task,
                buffer: "cake".into()
            }
        );
        assert_eq!(app.tasks.len(), 4);
    }

    // --- Task actions ---

    #[test]
    fn space_toggles_and_cursor_stays_on_row() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char(' ')]);
        let a = fs::read_to_string(dir.path().join("General/a.md")).unwrap();
        assert!(a.contains("completed: 2026-12-10\n"));
        assert_eq!(
            task_titles(&app),
            vec!["broken", "buy cat food", "buy a cat"]
        );
        assert_eq!(app.task_sel, 0);
        press(&mut app, &[Down, Char(' ')]);
        assert!(
            !app.tasks
                .iter()
                .find(|r| r.task.title == "buy cat food")
                .unwrap()
                .task
                .completed
        );
    }

    #[test]
    fn space_works_from_preview_and_refreshes_it() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char(' ')]);
        assert_eq!(
            app.selected_task().unwrap().path,
            dir.path().join("General/a.md")
        );
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("completed: 2026-12-10"));
    }

    #[test]
    fn space_in_projects_does_nothing() {
        let dir = fixture_root();
        let before = fs::read_to_string(dir.path().join("General/a.md")).unwrap();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char(' ')]);
        assert_eq!(
            fs::read_to_string(dir.path().join("General/a.md")).unwrap(),
            before
        );
    }

    #[test]
    fn space_on_invalid_task_explains_and_keeps_file() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let before = fs::read_to_string(dir.path().join("General/broken.md")).unwrap();
        press(&mut app, &[Down, Char(' ')]);
        assert!(app.status.as_deref().unwrap().contains("invalid YAML"));
        assert_eq!(
            fs::read_to_string(dir.path().join("General/broken.md")).unwrap(),
            before
        );
    }

    #[test]
    fn status_clears_on_next_key() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char(' ')]);
        assert!(app.status.is_some());
        press(&mut app, &[Up]);
        assert_eq!(app.status, None);
    }

    #[test]
    fn enter_on_task_or_preview_opens_it() {
        let dir = fixture_root();
        let opener = RecordingOpener::default();
        let opened = opener.0.clone();
        let mut app = open_general(dir.path(), opener);
        press(&mut app, &[Enter, Char('l'), Enter]);
        let a = dir.path().join("General/a.md");
        assert_eq!(*opened.borrow(), vec![a.clone(), a]);
        assert_eq!(app.focus, Focus::Preview);
    }

    #[test]
    fn opener_failure_shows_status() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), FailingOpener);
        press(&mut app, &[Enter]);
        assert_eq!(app.status.as_deref(), Some("Can't open Sublime Text"));
    }

    #[test]
    fn n_creates_task_and_selects_it() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "Sponge cake");
        press(&mut app, &[Backspace]);
        type_text(&mut app, "e");
        press(&mut app, &[Enter]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(dir.path().join("General/sponge-cake.md").is_file());
        assert_eq!(app.tasks[app.task_sel].task.title, "Sponge cake");
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("title: Sponge cake"));
    }

    #[test]
    fn n_creates_project_and_selects_it() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "DNNR");
        press(&mut app, &[Enter]);
        assert_eq!(app.projects[app.project_sel].name, "DNNR");
        assert!(app.tasks.is_empty());
        assert_eq!(app.focus, Focus::Projects);
    }

    #[test]
    fn invalid_name_keeps_input_open_with_error() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "Shopping");
        press(&mut app, &[Enter]);
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Project,
                buffer: "Shopping".into()
            }
        );
        assert!(app.status.as_deref().unwrap().contains("already exists"));
    }

    #[test]
    fn esc_cancels_input() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "abc");
        press(&mut app, &[Esc]);
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.projects.len(), 2);
    }

    #[test]
    fn delete_project_requires_confirmation() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('d')]);
        assert_eq!(
            app.mode,
            Mode::Confirm {
                target: dir.path().join("Shopping"),
                prompt: "Move \"Shopping\" and 1 task(s) to the Trash?".into(),
                action: ConfirmAction::Delete,
            }
        );
        press(&mut app, &[Char('n')]);
        assert_eq!(app.status.as_deref(), Some("Cancelled"));
        assert!(dir.path().join("Shopping").exists());
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!dir.path().join("Shopping").exists());
        assert_eq!(project_names(&app), vec!["General"]);
        assert_eq!(app.project_sel, 0);
    }

    #[test]
    fn delete_task() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!dir.path().join("General/a.md").exists());
        assert_eq!(app.tasks.len(), 2);
        assert_eq!(app.focus, Focus::Tasks);
    }

    #[test]
    fn deleting_last_task_from_preview_moves_focus_to_tasks() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(
            &mut app,
            &[Down, Char('l'), Char('l'), Char('d'), Char('y')],
        );
        assert!(app.tasks.is_empty());
        assert_eq!(app.preview, None);
        assert_eq!(app.focus, Focus::Tasks);
    }

    #[test]
    fn c_hides_and_shows_completed_and_h_no_longer_does() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('c')]);
        assert_eq!(task_titles(&app), vec!["buy cat food", "broken"]);
        assert!(app.hide_completed);
        press(&mut app, &[Char('c')]);
        assert_eq!(app.tasks.len(), 3);
        press(&mut app, &[Char('h')]);
        assert!(!app.hide_completed);
        assert_eq!(app.focus, Focus::Projects);
    }

    fn task_tree(app: &App) -> Vec<String> {
        app.tasks
            .iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.task.title))
            .collect()
    }

    #[test]
    fn dependents_are_nested_under_their_requirements() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/c.md"),
            "---\ntitle: pet the cat\ncreated: 2026-01-05\ndepends on: ['a.md', b]\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        // `b` is completed: it stays in COMPLETED with the open dependent nested under it.
        assert_eq!(
            task_tree(&app),
            vec![
                "buy cat food",
                "  pet the cat",
                "broken",
                "buy a cat",
                "  pet the cat"
            ]
        );
        // Nested tasks are selected and checked like the others.
        press(&mut app, &[Down, Char(' ')]);
        let c = dir.path().join("General/c.md");
        assert!(fs::read_to_string(&c)
            .unwrap()
            .contains("completed: 2026-12-10"));
        assert_eq!(app.selected_task().unwrap().path, c);
    }

    #[test]
    fn shift_n_creates_subtask_of_selected_task() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let parent = dir.path().join("General/a.md");
        press(&mut app, &[Char('N')]);
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Subtask {
                    parent: parent.clone(),
                    title: "buy cat food".into()
                },
                buffer: String::new()
            }
        );
        type_text(&mut app, "Feed");
        press(&mut app, &[Enter]);
        let child = dir.path().join("General/feed.md");
        assert!(fs::read_to_string(&child)
            .unwrap()
            .contains("depends_on: ['a.md']\n"));
        assert_eq!(
            task_tree(&app),
            vec!["buy cat food", "  Feed", "broken", "buy a cat"]
        );
        assert_eq!(app.selected_task().unwrap().path, child);
        assert_eq!(app.focus, Focus::Tasks);
    }

    #[test]
    fn shift_n_works_from_preview_but_not_from_projects() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('N')]);
        assert_eq!(app.mode, Mode::Normal);
        press(&mut app, &[Char('l'), Char('l'), Char('N')]);
        assert!(matches!(
            app.mode,
            Mode::Input {
                kind: InputKind::Subtask { .. },
                ..
            }
        ));
    }

    #[test]
    fn r_renames_selected_task_keeping_file_and_cursor() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let a = dir.path().join("General/a.md");
        press(&mut app, &[Char('r')]);
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Rename { path: a.clone() },
                buffer: "buy cat food".into()
            }
        );
        press(&mut app, &[Backspace; 8]);
        type_text(&mut app, "the cat");
        press(&mut app, &[Enter]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("title: buy the cat\n"));
        assert_eq!(app.selected_task().unwrap().path, a);
        assert_eq!(app.selected_task().unwrap().title, "buy the cat");
    }

    #[test]
    fn r_with_empty_title_keeps_input_open() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('r')]);
        press(&mut app, &[Backspace; 30]);
        press(&mut app, &[Enter]);
        assert!(matches!(
            app.mode,
            Mode::Input {
                kind: InputKind::Rename { .. },
                ..
            }
        ));
        assert!(app.status.is_some());
        press(&mut app, &[Esc]);
        assert_eq!(app.selected_task().unwrap().title, "buy cat food");
    }

    #[test]
    fn r_on_invalid_task_explains_and_in_projects_does_nothing() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('r')]);
        assert_eq!(app.mode, Mode::Normal);
        press(&mut app, &[Char('l'), Down, Char('r')]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(app.status.as_deref().unwrap().contains("invalid YAML"));
    }

    #[test]
    fn hidden_requirement_releases_its_dependents() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/d.md"),
            "---\ntitle: done\ncompleted: 2026-01-09\n---\n",
        );
        write(
            &dir.path().join("General/e.md"),
            "---\ntitle: after\ncreated: 2026-01-07\ndepends_on: [d]\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        assert!(task_tree(&app).contains(&"  after".to_string()));
        press(&mut app, &[Char('c')]);
        assert_eq!(task_tree(&app), vec!["buy cat food", "after", "broken"]);
    }

    #[test]
    fn hidden_completed_stay_hidden_when_switching_project() {
        let dir = fixture_root();
        write(
            &dir.path().join("Shopping/done.md"),
            "---\ntitle: done\ncompleted: 2026-01-01\n---\n",
        );
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('c'), Down]);
        assert_eq!(task_titles(&app), vec!["milk"]);
    }

    #[test]
    fn paste_in_input_is_inserted_as_text_not_keys() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        app.handle_paste("milk\ndy");
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Task,
                buffer: "milk dy".into()
            }
        );
        assert_eq!(app.tasks.len(), 3);
    }

    #[test]
    fn paste_in_normal_mode_is_ignored() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        app.handle_paste("dy q");
        assert_eq!(app.mode, Mode::Normal);
        assert!(!app.should_quit);
        assert!(dir.path().join("General/a.md").exists());
    }

    #[test]
    fn p_cycles_priority_and_cursor_follows_task() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a).unwrap().contains("priority: high\n"));
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a).unwrap().contains("priority: low\n"));
        assert_eq!(
            task_titles(&app),
            vec!["broken", "buy cat food", "buy a cat"]
        );
        assert_eq!(
            app.task_sel, 1,
            "the cursor follows the task into its new group"
        );
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("priority: medium\n"));
        assert_eq!(app.task_sel, 0);
    }

    #[test]
    fn p_on_invalid_task_explains_and_keeps_file() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let before = fs::read_to_string(dir.path().join("General/broken.md")).unwrap();
        press(&mut app, &[Down, Char('p')]);
        assert!(app.status.as_deref().unwrap().contains("invalid YAML"));
        assert_eq!(
            fs::read_to_string(dir.path().join("General/broken.md")).unwrap(),
            before
        );
    }

    // --- Notes ---

    fn with_note(root: &Path) -> PathBuf {
        let note = root.join("General/NOTES/breeds.md");
        write(&note, "---\ntitle: cat breeds\n---\nsiamese\n");
        note
    }

    #[test]
    fn notes_sit_between_open_and_completed_and_a_toggles_them() {
        let dir = fixture_root();
        let note = with_note(dir.path());
        let mut app = open_general(dir.path(), RecordingOpener::default());
        assert_eq!(
            task_titles(&app),
            vec!["buy cat food", "broken", "cat breeds", "buy a cat"]
        );
        assert!(app.tasks[2].task.note);
        press(&mut app, &[Down, Down]);
        assert!(app.preview.as_deref().unwrap().contains("siamese"));
        press(&mut app, &[Char('a')]);
        assert!(app.hide_notes);
        assert_eq!(
            task_titles(&app),
            vec!["buy cat food", "broken", "buy a cat"]
        );
        press(&mut app, &[Char('a')]);
        assert_eq!(app.tasks.len(), 4);
        // With completed tasks hidden the notes stay at the bottom.
        press(&mut app, &[Char('c')]);
        assert_eq!(app.tasks.last().unwrap().task.path, note);
        assert_eq!(app.projects[0].total, 3, "notes don't count as tasks");
    }

    #[test]
    fn shift_a_creates_note_in_notes_folder_and_shows_it() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('a'), Char('A')]);
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Note,
                buffer: String::new()
            }
        );
        type_text(&mut app, "Cat breeds");
        press(&mut app, &[Enter]);
        let note = dir.path().join("General/NOTES/cat-breeds.md");
        assert!(!fs::read_to_string(&note).unwrap().contains("completed"));
        assert!(!app.hide_notes, "the new note is visible");
        assert_eq!(app.selected_task().unwrap().path, note);
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(app.projects[0].total, 3);
    }

    #[test]
    fn space_p_and_shift_n_on_a_note_explain_and_keep_file() {
        let dir = fixture_root();
        let note = with_note(dir.path());
        let before = fs::read_to_string(&note).unwrap();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Down]);
        for key in [Char(' '), Char('p'), Char('N')] {
            press(&mut app, &[key]);
            assert_eq!(app.mode, Mode::Normal);
            assert_eq!(app.status.as_deref(), Some(NOTE_NOT_TASK), "{key:?}");
        }
        assert_eq!(fs::read_to_string(&note).unwrap(), before);
    }

    #[test]
    fn notes_can_be_renamed_opened_and_deleted() {
        let dir = fixture_root();
        let note = with_note(dir.path());
        let opener = RecordingOpener::default();
        let opened = opener.0.clone();
        let mut app = open_general(dir.path(), opener);
        press(&mut app, &[Down, Down, Char('r')]);
        press(&mut app, &[Backspace; 6]);
        type_text(&mut app, "species");
        press(&mut app, &[Enter]);
        assert!(fs::read_to_string(&note)
            .unwrap()
            .contains("title: cat species\n"));
        assert_eq!(app.selected_task().unwrap().path, note);
        press(&mut app, &[Enter]);
        assert_eq!(*opened.borrow(), vec![note.clone()]);
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!note.exists());
        assert_eq!(app.tasks.len(), 3);
    }

    #[test]
    fn p_in_projects_does_nothing() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let before = fs::read_to_string(dir.path().join("General/a.md")).unwrap();
        press(&mut app, &[Char('p')]);
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(app.status, None);
        assert_eq!(
            fs::read_to_string(dir.path().join("General/a.md")).unwrap(),
            before
        );
    }

    // --- AI agents ---

    #[test]
    fn x_toggles_ai_assignee_without_moving_task() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let before: Vec<String> = task_titles(&app).into_iter().map(String::from).collect();
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("tags: [cat]\nassigned: [AI]\n"));
        assert_eq!(task_titles(&app), before, "it stays in its priority group");
        assert_eq!(app.status, None);
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("tags: [cat]\nassigned: []\n"));
    }

    #[test]
    fn shift_x_does_nothing() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let before = fs::read_to_string(&a).unwrap();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('X')]);
        assert_eq!(fs::read_to_string(&a).unwrap(), before);
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.status, None);
    }

    #[test]
    fn x_on_invalid_task_or_note_explains() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/NOTES/n.md"),
            "---\ntitle: note\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(INVALID_YAML));
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(NOTE_NOT_TASK));
    }
}

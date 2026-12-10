//! Stato della TUI e gestione dei tasti. Niente terminale: testabile con eventi finti.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::store::{ProjectSummary, Store, TaskEntry};

const INVALID_YAML: &str =
    "⚠ YAML non valido: correggi il file in Sublime prima di modificarlo dall'app";

/// Apre un file in un editor esterno. In produzione: Sublime Text.
pub trait Opener {
    fn open(&self, path: &Path) -> Result<(), String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum View {
    Projects,
    Tasks { project: PathBuf, name: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    Project,
    Task,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Input { kind: InputKind, buffer: String },
    Confirm { target: PathBuf, prompt: String },
}

pub struct App {
    store: Store,
    opener: Box<dyn Opener>,
    clock: fn() -> NaiveDate,
    pub view: View,
    pub mode: Mode,
    pub projects: Vec<ProjectSummary>,
    /// Task visibili del progetto aperto (già filtrati se `hide_completed`).
    pub tasks: Vec<TaskEntry>,
    pub selected: usize,
    pub hide_completed: bool,
    pub status: Option<String>,
    pub should_quit: bool,
}

impl App {
    pub fn new(store: Store, opener: Box<dyn Opener>, clock: fn() -> NaiveDate) -> Self {
        let mut app = Self {
            store,
            opener,
            clock,
            view: View::Projects,
            mode: Mode::Normal,
            projects: Vec::new(),
            tasks: Vec::new(),
            selected: 0,
            hide_completed: false,
            status: None,
            should_quit: false,
        };
        app.reload_keeping(None, 0);
        app
    }

    /// Ricarica dal disco tenendo selezionato lo stesso elemento (per path). Non tocca `mode`.
    pub fn reload(&mut self) {
        let path = self.selected_path();
        self.reload_keeping(path, self.selected);
    }

    /// Testo incollato (bracketed paste): entra nel campo di input come testo, mai come tasti.
    /// A capo e tab diventano spazi; fuori dalla modalità input viene ignorato.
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
            Mode::Confirm { target, .. } => self.handle_confirm(&target, key.code),
        }
    }

    fn handle_normal(&mut self, code: KeyCode) {
        let in_tasks = matches!(self.view, View::Tasks { .. });
        match code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Up | KeyCode::Char('k') => self.selected = self.selected.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => {
                if self.selected + 1 < self.len() {
                    self.selected += 1;
                }
            }
            KeyCode::Char('n') => {
                let kind = if in_tasks {
                    InputKind::Task
                } else {
                    InputKind::Project
                };
                self.mode = Mode::Input {
                    kind,
                    buffer: String::new(),
                };
            }
            KeyCode::Char('d') => self.ask_delete(),
            KeyCode::Enter if in_tasks => self.open_selected_task(),
            KeyCode::Enter => self.enter_selected_project(),
            KeyCode::Char(' ') if in_tasks => self.toggle_selected(),
            KeyCode::Char('p') if in_tasks => self.cycle_priority(),
            KeyCode::Char('h') if in_tasks => {
                self.hide_completed = !self.hide_completed;
                self.reload();
            }
            KeyCode::Esc | KeyCode::Backspace if in_tasks => self.back_to_projects(),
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

    /// Crea il progetto o il task. In caso di errore l'input resta aperto con il testo digitato.
    fn submit(&mut self, kind: InputKind, buffer: String) {
        let result = match (kind, &self.view) {
            (InputKind::Project, _) => self.store.create_project(&buffer),
            (InputKind::Task, View::Tasks { project, .. }) => {
                self.store.create_task(project, &buffer, (self.clock)())
            }
            (InputKind::Task, View::Projects) => return,
        };
        match result {
            Ok(path) => self.reload_keeping(Some(path), self.selected),
            Err(e) => {
                self.status = Some(e.to_string());
                self.mode = Mode::Input { kind, buffer };
            }
        }
    }

    fn handle_confirm(&mut self, target: &Path, code: KeyCode) {
        if !matches!(code, KeyCode::Char('y' | 'Y')) {
            self.status = Some("Annullato".into());
            return;
        }
        match self.store.delete(target) {
            Ok(()) => {
                self.status = Some("Spostato nel Cestino".into());
                self.reload_keeping(None, self.selected);
            }
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    fn ask_delete(&mut self) {
        let request = match &self.view {
            View::Projects => self.projects.get(self.selected).map(|p| {
                (
                    p.path.clone(),
                    format!("Spostare \"{}\" e {} task nel Cestino?", p.name, p.total),
                )
            }),
            View::Tasks { .. } => self.tasks.get(self.selected).map(|t| {
                (
                    t.path.clone(),
                    format!("Spostare \"{}\" nel Cestino?", t.title),
                )
            }),
        };
        if let Some((target, prompt)) = request {
            self.mode = Mode::Confirm { target, prompt };
        }
    }

    fn enter_selected_project(&mut self) {
        let Some(p) = self.projects.get(self.selected) else {
            return;
        };
        self.view = View::Tasks {
            project: p.path.clone(),
            name: p.name.clone(),
        };
        self.tasks.clear();
        self.reload_keeping(None, 0);
    }

    fn back_to_projects(&mut self) {
        if let View::Tasks { project, .. } = std::mem::replace(&mut self.view, View::Projects) {
            self.reload_keeping(Some(project), 0);
        }
    }

    fn open_selected_task(&mut self) {
        let Some(t) = self.tasks.get(self.selected) else {
            return;
        };
        if let Err(e) = self.opener.open(&t.path) {
            self.status = Some(e);
        }
    }

    /// Dopo la spunta il cursore resta sulla stessa riga, così si possono spuntare più task di fila.
    fn toggle_selected(&mut self) {
        let Some(t) = self.tasks.get(self.selected) else {
            return;
        };
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return;
        }
        let (path, done) = (t.path.clone(), !t.completed);
        match self.store.set_completed(&path, done, (self.clock)()) {
            Ok(()) => self.reload_keeping(None, self.selected),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// MEDIUM → HIGH → LOW → MEDIUM. Il cursore segue il task, così si può premere `p` più volte di fila.
    fn cycle_priority(&mut self) {
        let Some(t) = self.tasks.get(self.selected) else {
            return;
        };
        if t.invalid {
            self.status = Some(INVALID_YAML.into());
            return;
        }
        let (path, next) = (t.path.clone(), t.priority.next());
        match self.store.set_priority(&path, next) {
            Ok(()) => self.reload_keeping(Some(path), self.selected),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    fn len(&self) -> usize {
        match self.view {
            View::Projects => self.projects.len(),
            View::Tasks { .. } => self.tasks.len(),
        }
    }

    fn selected_path(&self) -> Option<PathBuf> {
        match self.view {
            View::Projects => self.projects.get(self.selected).map(|p| p.path.clone()),
            View::Tasks { .. } => self.tasks.get(self.selected).map(|t| t.path.clone()),
        }
    }

    /// Ricarica la vista corrente. Seleziona `path` se esiste ancora, altrimenti l'indice più vicino a `index`.
    fn reload_keeping(&mut self, path: Option<PathBuf>, index: usize) {
        if let View::Tasks { project, .. } = &self.view {
            if !project.is_dir() {
                let project = project.clone();
                self.view = View::Projects;
                self.reload_keeping(Some(project), 0);
                return;
            }
        }
        let loaded = match &self.view {
            View::Projects => self.store.projects().map(|p| self.projects = p),
            View::Tasks { project, .. } => self.store.tasks(project).map(|mut t| {
                if self.hide_completed {
                    t.retain(|t| !t.completed);
                }
                self.tasks = t;
            }),
        };
        if let Err(e) = loaded {
            self.status = Some(e.to_string());
            return;
        }
        let found = path.and_then(|p| match self.view {
            View::Projects => self.projects.iter().position(|x| x.path == p),
            View::Tasks { .. } => self.tasks.iter().position(|x| x.path == p),
        });
        self.selected = found.unwrap_or_else(|| index.min(self.len().saturating_sub(1)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{
        app_with, fixture_root, press, type_text, FailingOpener, RecordingOpener,
    };
    use ratatui::crossterm::event::{KeyCode::*, KeyModifiers};
    use std::fs;

    fn project_names(app: &App) -> Vec<&str> {
        app.projects.iter().map(|p| p.name.as_str()).collect()
    }

    #[test]
    fn starts_on_projects_with_first_selected() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        assert_eq!(app.view, View::Projects);
        assert_eq!(project_names(&app), vec!["General", "Spesa"]);
        assert_eq!(app.selected, 0);
        assert_eq!(app.mode, Mode::Normal);
    }

    #[test]
    fn movement_is_clamped() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Up, Char('k')]);
        assert_eq!(app.selected, 0);
        press(&mut app, &[Down, Char('j'), Down]);
        assert_eq!(app.selected, 1);
        press(&mut app, &[Char('k')]);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn enter_opens_project_and_esc_or_backspace_go_back() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Enter]);
        assert_eq!(
            app.view,
            View::Tasks {
                project: dir.path().join("Spesa"),
                name: "Spesa".into()
            }
        );
        assert_eq!(app.tasks.len(), 1);
        assert_eq!(app.selected, 0);
        press(&mut app, &[Esc]);
        assert_eq!(app.view, View::Projects);
        assert_eq!(
            app.selected, 1,
            "torna selezionato il progetto da cui si esce"
        );
        press(&mut app, &[Enter, Backspace]);
        assert_eq!(app.view, View::Projects);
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

    #[test]
    fn reload_keeps_selection_on_same_path() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::create_dir(dir.path().join("Aaa")).unwrap();
        app.reload();
        assert_eq!(project_names(&app), vec!["General", "Aaa", "Spesa"]);
        assert_eq!(app.selected, 2);
    }

    #[test]
    fn reload_moves_to_nearest_when_selected_disappears() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::remove_dir_all(dir.path().join("Spesa")).unwrap();
        app.reload();
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn reload_returns_to_projects_when_open_project_vanishes() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Enter]);
        fs::remove_dir_all(dir.path().join("Spesa")).unwrap();
        app.reload();
        assert_eq!(app.view, View::Projects);
        assert_eq!(project_names(&app), vec!["General"]);
    }

    #[test]
    fn reload_during_input_keeps_buffer() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Enter, Char('n')]);
        type_text(&mut app, "torta");
        fs::write(dir.path().join("General/nuovo.md"), "x").unwrap();
        app.reload();
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Task,
                buffer: "torta".into()
            }
        );
        assert_eq!(app.tasks.len(), 4);
    }

    fn task_titles(app: &App) -> Vec<&str> {
        app.tasks.iter().map(|t| t.title.as_str()).collect()
    }

    /// Apre General: [crocchette (aperto), rotto (⚠), gatto (completato)].
    fn open_general(root: &std::path::Path, opener: impl Opener + 'static) -> App {
        let mut app = app_with(root, opener);
        press(&mut app, &[Enter]);
        app
    }

    #[test]
    fn space_toggles_and_cursor_stays_on_row() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char(' ')]);
        let a = fs::read_to_string(dir.path().join("General/a.md")).unwrap();
        assert!(a.contains("completed: 2026-12-10\n"));
        assert_eq!(
            task_titles(&app),
            vec!["rotto", "comprare le crocchette", "comprare un gatto"]
        );
        assert_eq!(app.selected, 0);
        press(&mut app, &[Down, Char(' ')]);
        assert!(
            !app.tasks
                .iter()
                .find(|t| t.title == "comprare le crocchette")
                .unwrap()
                .completed
        );
    }

    #[test]
    fn space_on_invalid_task_explains_and_keeps_file() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let before = fs::read_to_string(dir.path().join("General/rotto.md")).unwrap();
        press(&mut app, &[Down, Char(' ')]);
        assert!(app.status.as_deref().unwrap().contains("YAML non valido"));
        assert_eq!(
            fs::read_to_string(dir.path().join("General/rotto.md")).unwrap(),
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
    fn enter_on_task_opens_it() {
        let dir = fixture_root();
        let opener = RecordingOpener::default();
        let opened = opener.0.clone();
        let mut app = open_general(dir.path(), opener);
        press(&mut app, &[Enter]);
        assert_eq!(*opened.borrow(), vec![dir.path().join("General/a.md")]);
        assert!(matches!(app.view, View::Tasks { .. }));
    }

    #[test]
    fn opener_failure_shows_status() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), FailingOpener);
        press(&mut app, &[Enter]);
        assert_eq!(
            app.status.as_deref(),
            Some("Impossibile aprire Sublime Text")
        );
    }

    #[test]
    fn n_creates_task_and_selects_it() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "Torta margherita");
        press(&mut app, &[Backspace]);
        type_text(&mut app, "a");
        press(&mut app, &[Enter]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(dir.path().join("General/torta-margherita.md").is_file());
        assert_eq!(app.tasks[app.selected].title, "Torta margherita");
    }

    #[test]
    fn n_creates_project_and_selects_it() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "DNNR");
        press(&mut app, &[Enter]);
        assert_eq!(app.projects[app.selected].name, "DNNR");
    }

    #[test]
    fn invalid_name_keeps_input_open_with_error() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        type_text(&mut app, "Spesa");
        press(&mut app, &[Enter]);
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Project,
                buffer: "Spesa".into()
            }
        );
        assert!(app.status.as_deref().unwrap().contains("esiste già"));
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
    fn delete_requires_confirmation() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('d')]);
        assert_eq!(
            app.mode,
            Mode::Confirm {
                target: dir.path().join("Spesa"),
                prompt: "Spostare \"Spesa\" e 1 task nel Cestino?".into()
            }
        );
        press(&mut app, &[Char('n')]);
        assert_eq!(app.status.as_deref(), Some("Annullato"));
        assert!(dir.path().join("Spesa").exists());
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!dir.path().join("Spesa").exists());
        assert_eq!(project_names(&app), vec!["General"]);
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn delete_task() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!dir.path().join("General/a.md").exists());
        assert_eq!(app.tasks.len(), 2);
    }

    #[test]
    fn h_hides_and_shows_completed() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('h')]);
        assert_eq!(task_titles(&app), vec!["comprare le crocchette", "rotto"]);
        press(&mut app, &[Char('h')]);
        assert_eq!(app.tasks.len(), 3);
    }

    #[test]
    fn paste_in_input_is_inserted_as_text_not_keys() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
        app.handle_paste("latte\ndy");
        assert_eq!(
            app.mode,
            Mode::Input {
                kind: InputKind::Task,
                buffer: "latte dy".into()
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
        assert_eq!(app.tasks[app.selected].path, a);
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a).unwrap().contains("priority: low\n"));
        assert_eq!(
            task_titles(&app),
            vec!["rotto", "comprare le crocchette", "comprare un gatto"]
        );
        assert_eq!(app.selected, 1, "il cursore segue il task nel nuovo gruppo");
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("priority: medium\n"));
        assert_eq!(app.selected, 0);
    }

    #[test]
    fn p_on_invalid_task_explains_and_keeps_file() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        let before = fs::read_to_string(dir.path().join("General/rotto.md")).unwrap();
        press(&mut app, &[Down, Char('p')]);
        assert!(app.status.as_deref().unwrap().contains("YAML non valido"));
        assert_eq!(
            fs::read_to_string(dir.path().join("General/rotto.md")).unwrap(),
            before
        );
    }

    #[test]
    fn p_in_projects_view_does_nothing() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('p')]);
        assert_eq!(app.view, View::Projects);
        assert_eq!(app.mode, Mode::Normal);
        assert_eq!(app.status, None);
    }
}

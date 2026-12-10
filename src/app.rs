//! Stato della TUI e gestione dei tasti. Niente terminale: testabile con eventi finti.

use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::store::{ProjectSummary, Store, StoreError, TaskEntry, AI_TAG};
use crate::task::Status;
use crate::tree::{self, TaskRow};

const INVALID_YAML: &str =
    "⚠ YAML non valido: correggi il file in Sublime prima di modificarlo dall'app";
const NOTE_NOT_TASK: &str = "Le note non si completano e non hanno priorità né sottotask";

/// Apre un file in un editor esterno. In produzione: Sublime Text.
pub trait Opener {
    fn open(&self, path: &Path) -> Result<(), String>;
}

/// Avvia un agente AI su un task. In produzione: `todos agent-run <task>` in background.
pub trait Launcher {
    fn launch(&self, task: &Path) -> Result<(), String>;
    /// Un agente sta lavorando su questo task adesso (anche se il file non dice ancora `working`).
    fn is_running(&self, task: &Path) -> bool;
}

/// Cosa fa `y` nella conferma.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfirmAction {
    /// Sposta `target` nel Cestino.
    Delete,
    /// Rilancia l'agente su `target`, che risulta in lavorazione ma senza agente attivo
    /// (esecuzione interrotta).
    Relaunch,
}

/// Pannello che riceve i tasti. `l`/`→` va avanti (Progetti → Task → Anteprima), `h`/`←` torna indietro.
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
    /// Sottotask (`N`): il nuovo task dipende dal file `parent`, che ha titolo `title`.
    Subtask {
        parent: PathBuf,
        title: String,
    },
    /// Nota (`A`): file nella sottocartella `NOTES` del progetto.
    Note,
    /// Rinomina (`r`) il task nel file `path`: cambia solo `title:`, non il nome del file.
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
    launcher: Box<dyn Launcher>,
    clock: fn() -> NaiveDate,
    pub focus: Focus,
    pub mode: Mode,
    pub projects: Vec<ProjectSummary>,
    pub project_sel: usize,
    /// Righe del pannello task: i task visibili (già filtrati se `hide_completed`) ad albero,
    /// con i requisiti annidati sotto chi li richiede. Un task può comparire più volte.
    /// Le note (se non `hide_notes`) stanno a livello 0 tra i task aperti e i completati.
    pub tasks: Vec<TaskRow>,
    pub task_sel: usize,
    /// Contenuto grezzo del task selezionato; `None` se non c'è nessun task.
    pub preview: Option<String>,
    /// Prima riga visibile dell'anteprima. Torna a 0 quando cambia il task selezionato.
    pub preview_scroll: u16,
    preview_path: Option<PathBuf>,
    pub hide_completed: bool,
    pub hide_notes: bool,
    pub status: Option<String>,
    pub should_quit: bool,
}

impl App {
    pub fn new(
        store: Store,
        opener: Box<dyn Opener>,
        launcher: Box<dyn Launcher>,
        clock: fn() -> NaiveDate,
    ) -> Self {
        let mut app = Self {
            store,
            opener,
            launcher,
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

    /// Ricarica dal disco tenendo selezionati lo stesso progetto e lo stesso task (per path).
    /// Non tocca `mode`.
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
            (Focus::Tasks | Focus::Preview, Char('X')) => self.start_agent(),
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
                    // La nota appena creata deve vedersi, anche se le note erano nascoste.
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
            self.status = Some("Annullato".into());
            return;
        }
        match action {
            ConfirmAction::Delete => match self.store.delete(target) {
                Ok(()) => {
                    self.status = Some("Spostato nel Cestino".into());
                    self.reload();
                }
                Err(e) => self.status = Some(e.to_string()),
            },
            ConfirmAction::Relaunch if self.launcher.is_running(target) => {
                self.status = Some("Claude sta già lavorando su questo task".into());
            }
            ConfirmAction::Relaunch => self.launch(target),
        }
    }

    /// Apre l'input già riempito con il titolo attuale.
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
                    format!("Spostare \"{}\" e {} task nel Cestino?", p.name, p.total),
                )
            }),
            Focus::Tasks | Focus::Preview => self.selected_task().map(|t| {
                (
                    t.path.clone(),
                    format!("Spostare \"{}\" nel Cestino?", t.title),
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

    /// Dall'elenco task il cursore resta sulla stessa riga, così si possono spuntare più task di fila.
    /// Dall'anteprima invece segue il task, perché si sta leggendo proprio quel file.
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

    /// MEDIUM → HIGH → LOW → MEDIUM. Il cursore segue il task, così si può premere `p` più volte di fila.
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

    /// Il task selezionato, se si può modificare; altrimenti spiega perché nella riga di stato.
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

    /// Mette o toglie il task dalla coda AI. Il cursore segue il task nel nuovo gruppo.
    fn toggle_ai(&mut self) {
        let Some(t) = self.editable_task() else {
            return;
        };
        match self.store.toggle_tag(&t.path, AI_TAG) {
            Ok(()) => self.reload(),
            Err(e) => self.status = Some(e.to_string()),
        }
    }

    /// Avvia Claude sul task: serve il tag AI e un progetto configurato (`.project.yml`).
    fn start_agent(&mut self) {
        let Some(t) = self.editable_task() else {
            return;
        };
        if t.completed {
            self.status = Some("Il task è già completato".into());
            return;
        }
        if !t.is_ai() {
            self.status = Some(format!(
                "Premi prima x: Claude lavora solo sui task con il tag {AI_TAG}"
            ));
            return;
        }
        let project = t.path.parent().unwrap_or(Path::new(""));
        if let Err(e) = self.store.project_config(project) {
            self.status = Some(e.to_string());
            return;
        }
        if self.launcher.is_running(&t.path) {
            self.status = Some(format!("Claude sta già lavorando su \"{}\"", t.title));
            return;
        }
        if t.status == Some(Status::Working) {
            self.mode = Mode::Confirm {
                prompt: format!(
                    "\"{}\" risulta in lavorazione ma Claude non è attivo. Rilanciarlo?",
                    t.title
                ),
                target: t.path,
                action: ConfirmAction::Relaunch,
            };
            return;
        }
        self.launch(&t.path);
    }

    fn launch(&mut self, task: &Path) {
        self.status = Some(match self.launcher.launch(task) {
            Ok(()) => "Claude avviato: il task passa in IN LAVORAZIONE".into(),
            Err(e) => e,
        });
    }

    /// Ricarica progetti, task e anteprima. Seleziona i path indicati se esistono ancora,
    /// altrimenti l'indice più vicino a quello attuale.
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
            // Il progetto aperto è sparito dal disco: si torna all'elenco progetti.
            self.focus = Focus::Projects;
        }
        self.project_sel = found.unwrap_or_else(|| nearest(self.project_sel, self.projects.len()));
        self.load_tasks(task, self.task_sel);
    }

    /// Carica task e note del progetto selezionato e poi l'anteprima.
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

    /// Task ad albero, poi le note subito prima del primo task completato di livello 0.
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

    /// Rilegge il file del task selezionato. Lo scroll riparte da zero solo se il task è cambiato.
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

    /// Si può scorrere finché l'ultima riga del file è in cima al pannello.
    fn max_scroll(&self) -> u16 {
        let lines = self.preview.as_deref().map_or(0, |p| p.lines().count());
        u16::try_from(lines.saturating_sub(1)).unwrap_or(u16::MAX)
    }
}

/// Sposta un indice di `delta` restando dentro `0..len`.
fn step(index: usize, delta: isize, len: usize) -> usize {
    index
        .saturating_add_signed(delta)
        .min(len.saturating_sub(1))
}

/// L'indice valido più vicino a `index` in una lista di `len` elementi.
fn nearest(index: usize, len: usize) -> usize {
    index.min(len.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{
        app_with, app_with_launcher, configure_project, fixture_root, press, type_text, write,
        FailingOpener, RecordingLauncher, RecordingOpener,
    };
    use ratatui::crossterm::event::{KeyCode::*, KeyModifiers};
    use std::fs;

    fn project_names(app: &App) -> Vec<&str> {
        app.projects.iter().map(|p| p.name.as_str()).collect()
    }

    fn task_titles(app: &App) -> Vec<&str> {
        app.tasks.iter().map(|r| r.task.title.as_str()).collect()
    }

    /// Focus sui task di General: [crocchette (aperto), rotto (⚠), gatto (completato)].
    fn open_general(root: &Path, opener: impl Opener + 'static) -> App {
        let mut app = app_with(root, opener);
        press(&mut app, &[Char('l')]);
        app
    }

    // --- Avvio e navigazione ---

    #[test]
    fn starts_on_projects_with_first_project_tasks_and_preview_loaded() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        assert_eq!(app.focus, Focus::Projects);
        assert_eq!(project_names(&app), vec!["General", "Spesa"]);
        assert_eq!(app.project_sel, 0);
        assert_eq!(
            task_titles(&app),
            vec!["comprare le crocchette", "rotto", "comprare un gatto"]
        );
        assert_eq!(app.task_sel, 0);
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("title: comprare le crocchette"));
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
        assert_eq!(task_titles(&app), vec!["latte"]);
        assert_eq!(app.task_sel, 0);
        assert_eq!(app.preview.as_deref(), Some("latte intero\n"));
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
        assert_eq!(
            app.project_sel, 1,
            "resta selezionato il progetto da cui si esce"
        );
    }

    #[test]
    fn preview_needs_a_task_to_take_focus() {
        let dir = fixture_root();
        fs::create_dir(dir.path().join("Vuoto")).unwrap();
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
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("title: comprare un gatto"));
        press(&mut app, &[Up]);
        assert_eq!(app.task_sel, 1);
        assert!(app.preview.as_deref().unwrap().contains("[non chiuso"));
    }

    #[test]
    fn preview_scrolls_when_focused_clamped_to_content() {
        let dir = fixture_root();
        let lines: String = (1..=10).map(|i| format!("riga {i}\n")).collect();
        write(&dir.path().join("Spesa/latte.md"), &lines);
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(
            &mut app,
            &[Down, Char('l'), Char('l'), Char('j'), Down, Char('j')],
        );
        assert_eq!(app.preview_scroll, 3);
        press(&mut app, &[Char('k')]);
        assert_eq!(app.preview_scroll, 2);
        press(&mut app, &[Char('j'); 20]);
        assert_eq!(app.preview_scroll, 9, "l'ultima riga resta visibile");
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

    // --- Ricarica dal disco ---

    #[test]
    fn reload_keeps_selection_on_same_project_path() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::create_dir(dir.path().join("Aaa")).unwrap();
        app.reload();
        assert_eq!(project_names(&app), vec!["General", "Aaa", "Spesa"]);
        assert_eq!(app.project_sel, 2);
        assert_eq!(task_titles(&app), vec!["latte"]);
    }

    #[test]
    fn reload_keeps_selection_on_same_task_path() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        write(
            &dir.path().join("General/0.md"),
            "---\ntitle: primo\ncreated: 2025-01-01\n---\n",
        );
        app.reload();
        assert_eq!(app.tasks[app.task_sel].task.title, "rotto");
    }

    #[test]
    fn reload_moves_to_nearest_when_selected_project_disappears() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        fs::remove_dir_all(dir.path().join("Spesa")).unwrap();
        app.reload();
        assert_eq!(app.project_sel, 0);
        assert_eq!(task_titles(&app).len(), 3);
    }

    #[test]
    fn reload_returns_focus_to_projects_when_open_project_vanishes() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('l'), Char('l')]);
        fs::remove_dir_all(dir.path().join("Spesa")).unwrap();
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
        let edited = fs::read_to_string(&a).unwrap() + "nota aggiunta a mano\n";
        fs::write(&a, edited).unwrap();
        app.reload();
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("nota aggiunta a mano"));
        assert_eq!(app.preview_scroll, 1);
        assert_eq!(app.focus, Focus::Preview);
    }

    #[test]
    fn reload_during_input_keeps_buffer() {
        let dir = fixture_root();
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('n')]);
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

    // --- Azioni sui task ---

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
        assert_eq!(app.task_sel, 0);
        press(&mut app, &[Down, Char(' ')]);
        assert!(
            !app.tasks
                .iter()
                .find(|r| r.task.title == "comprare le crocchette")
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
        assert_eq!(app.tasks[app.task_sel].task.title, "Torta margherita");
        assert!(app
            .preview
            .as_deref()
            .unwrap()
            .contains("title: Torta margherita"));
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
    fn delete_project_requires_confirmation() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('d')]);
        assert_eq!(
            app.mode,
            Mode::Confirm {
                target: dir.path().join("Spesa"),
                prompt: "Spostare \"Spesa\" e 1 task nel Cestino?".into(),
                action: ConfirmAction::Delete,
            }
        );
        press(&mut app, &[Char('n')]);
        assert_eq!(app.status.as_deref(), Some("Annullato"));
        assert!(dir.path().join("Spesa").exists());
        press(&mut app, &[Char('d'), Char('y')]);
        assert!(!dir.path().join("Spesa").exists());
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
        assert_eq!(task_titles(&app), vec!["comprare le crocchette", "rotto"]);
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
            "---\ntitle: accarezzare\ncreated: 2026-01-05\ndepends on: ['a.md', b]\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        // `b` è completato: resta in COMPLETATI con il dipendente aperto annidato sotto.
        assert_eq!(
            task_tree(&app),
            vec![
                "comprare le crocchette",
                "  accarezzare",
                "rotto",
                "comprare un gatto",
                "  accarezzare"
            ]
        );
        // I task annidati si selezionano e si spuntano come gli altri.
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
                    title: "comprare le crocchette".into()
                },
                buffer: String::new()
            }
        );
        type_text(&mut app, "Sfamare");
        press(&mut app, &[Enter]);
        let child = dir.path().join("General/sfamare.md");
        assert!(fs::read_to_string(&child)
            .unwrap()
            .contains("depends_on: ['a.md']\n"));
        assert_eq!(
            task_tree(&app),
            vec![
                "comprare le crocchette",
                "  Sfamare",
                "rotto",
                "comprare un gatto"
            ]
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
                buffer: "comprare le crocchette".into()
            }
        );
        press(&mut app, &[Backspace; 13]);
        type_text(&mut app, "il gatto");
        press(&mut app, &[Enter]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("title: comprare il gatto\n"));
        assert_eq!(app.selected_task().unwrap().path, a);
        assert_eq!(app.selected_task().unwrap().title, "comprare il gatto");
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
        assert_eq!(app.selected_task().unwrap().title, "comprare le crocchette");
    }

    #[test]
    fn r_on_invalid_task_explains_and_in_projects_does_nothing() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('r')]);
        assert_eq!(app.mode, Mode::Normal);
        press(&mut app, &[Char('l'), Down, Char('r')]);
        assert_eq!(app.mode, Mode::Normal);
        assert!(app.status.as_deref().unwrap().contains("YAML non valido"));
    }

    #[test]
    fn hidden_requirement_releases_its_dependents() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/d.md"),
            "---\ntitle: fatto\ncompleted: 2026-01-09\n---\n",
        );
        write(
            &dir.path().join("General/e.md"),
            "---\ntitle: dopo\ncreated: 2026-01-07\ndepends_on: [d]\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        assert!(task_tree(&app).contains(&"  dopo".to_string()));
        press(&mut app, &[Char('c')]);
        assert_eq!(
            task_tree(&app),
            vec!["comprare le crocchette", "dopo", "rotto"]
        );
    }

    #[test]
    fn hidden_completed_stay_hidden_when_switching_project() {
        let dir = fixture_root();
        write(
            &dir.path().join("Spesa/fatto.md"),
            "---\ntitle: fatto\ncompleted: 2026-01-01\n---\n",
        );
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('c'), Down]);
        assert_eq!(task_titles(&app), vec!["latte"]);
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
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('p')]);
        assert!(fs::read_to_string(&a).unwrap().contains("priority: low\n"));
        assert_eq!(
            task_titles(&app),
            vec!["rotto", "comprare le crocchette", "comprare un gatto"]
        );
        assert_eq!(app.task_sel, 1, "il cursore segue il task nel nuovo gruppo");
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
        let before = fs::read_to_string(dir.path().join("General/rotto.md")).unwrap();
        press(&mut app, &[Down, Char('p')]);
        assert!(app.status.as_deref().unwrap().contains("YAML non valido"));
        assert_eq!(
            fs::read_to_string(dir.path().join("General/rotto.md")).unwrap(),
            before
        );
    }

    // --- Note ---

    fn with_note(root: &Path) -> PathBuf {
        let note = root.join("General/NOTES/razze.md");
        write(&note, "---\ntitle: razze di gatti\n---\nsiamese\n");
        note
    }

    #[test]
    fn notes_sit_between_open_and_completed_and_a_toggles_them() {
        let dir = fixture_root();
        let note = with_note(dir.path());
        let mut app = open_general(dir.path(), RecordingOpener::default());
        assert_eq!(
            task_titles(&app),
            vec![
                "comprare le crocchette",
                "rotto",
                "razze di gatti",
                "comprare un gatto"
            ]
        );
        assert!(app.tasks[2].task.note);
        press(&mut app, &[Down, Down]);
        assert!(app.preview.as_deref().unwrap().contains("siamese"));
        press(&mut app, &[Char('a')]);
        assert!(app.hide_notes);
        assert_eq!(
            task_titles(&app),
            vec!["comprare le crocchette", "rotto", "comprare un gatto"]
        );
        press(&mut app, &[Char('a')]);
        assert_eq!(app.tasks.len(), 4);
        // Con i completati nascosti le note restano in fondo.
        press(&mut app, &[Char('c')]);
        assert_eq!(app.tasks.last().unwrap().task.path, note);
        assert_eq!(app.projects[0].total, 3, "le note non contano come task");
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
        type_text(&mut app, "Razze di gatti");
        press(&mut app, &[Enter]);
        let note = dir.path().join("General/NOTES/razze-di-gatti.md");
        assert!(!fs::read_to_string(&note).unwrap().contains("completed"));
        assert!(!app.hide_notes, "la nuova nota si vede");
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
        press(&mut app, &[Backspace; 8]);
        type_text(&mut app, "dei gatti");
        press(&mut app, &[Enter]);
        assert!(fs::read_to_string(&note)
            .unwrap()
            .contains("title: razze dei gatti\n"));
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

    // --- Agenti AI ---

    #[test]
    fn x_toggles_ai_tag_and_cursor_follows_task() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a)
            .unwrap()
            .contains("tags: [gatto, AI]\n"));
        assert_eq!(
            task_titles(&app),
            vec!["rotto", "comprare le crocchette", "comprare un gatto"],
            "in CODA AI, dopo i gruppi di priorità"
        );
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('x')]);
        assert!(fs::read_to_string(&a).unwrap().contains("tags: [gatto]\n"));
    }

    #[test]
    fn x_on_invalid_task_or_note_explains() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/NOTES/n.md"),
            "---\ntitle: nota\n---\n",
        );
        let mut app = open_general(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(INVALID_YAML));
        press(&mut app, &[Down, Char('x')]);
        assert_eq!(app.status.as_deref(), Some(NOTE_NOT_TASK));
    }

    #[test]
    fn shift_x_launches_agent_on_configured_ai_task() {
        let dir = fixture_root();
        configure_project(&dir.path().join("General"));
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Char('x'), Char('X')]);
        assert_eq!(*launcher.0.borrow(), vec![dir.path().join("General/a.md")]);
        assert!(
            app.status.as_deref().unwrap().contains("Claude avviato"),
            "{:?}",
            app.status
        );
    }

    #[test]
    fn shift_x_explains_why_it_cannot_start() {
        let dir = fixture_root();
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Char('X')]);
        assert!(
            app.status.as_deref().unwrap().contains("Premi prima x"),
            "{:?}",
            app.status
        );
        press(&mut app, &[Char('x'), Char('X')]);
        assert!(
            app.status.as_deref().unwrap().contains(".project.yml"),
            "{:?}",
            app.status
        );
        press(&mut app, &[Down, Down, Char('X')]);
        assert_eq!(app.tasks[app.task_sel].task.title, "comprare un gatto");
        assert_eq!(app.status.as_deref(), Some("Il task è già completato"));
        assert!(launcher.0.borrow().is_empty());
    }

    #[test]
    fn shift_x_twice_launches_only_one_agent() {
        let dir = fixture_root();
        configure_project(&dir.path().join("General"));
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Char('x'), Char('X'), Char('X')]);
        assert_eq!(launcher.0.borrow().len(), 1);
        assert_eq!(
            app.status.as_deref(),
            Some("Claude sta già lavorando su \"comprare le crocchette\"")
        );
        assert_eq!(
            app.mode,
            Mode::Normal,
            "nessuna conferma: non c'è niente da rilanciare"
        );
    }

    #[test]
    fn shift_x_on_working_task_asks_before_relaunching() {
        let dir = fixture_root();
        let a = dir.path().join("General/a.md");
        configure_project(&dir.path().join("General"));
        write(
            &a,
            "---\ntitle: comprare le crocchette\ncreated: 2026-01-01\ntags: [gatto, AI]\nstatus: working\n---\n",
        );
        let launcher = RecordingLauncher::default();
        let mut app = app_with_launcher(dir.path(), RecordingOpener::default(), launcher.clone());
        press(&mut app, &[Char('l'), Down]);
        assert_eq!(app.tasks[app.task_sel].task.path, a);
        press(&mut app, &[Char('X')]);
        assert_eq!(
            app.mode,
            Mode::Confirm {
                target: a.clone(),
                prompt: "\"comprare le crocchette\" risulta in lavorazione ma Claude non è attivo. Rilanciarlo?"
                    .into(),
                action: ConfirmAction::Relaunch,
            }
        );
        press(&mut app, &[Char('n')]);
        assert!(launcher.0.borrow().is_empty());
        press(&mut app, &[Char('X'), Char('y')]);
        assert_eq!(*launcher.0.borrow(), vec![a]);
    }
}

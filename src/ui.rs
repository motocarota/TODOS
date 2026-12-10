//! Rendering della TUI a partire dallo stato `App`.
//!
//! ```text
//! ┌ Progetti ─┐┌ <progetto> ──────────┐   40% dell'altezza
//! └───────────┘└──────────────────────┘   colonne 30/70
//! ┌ <file del task selezionato> ──────┐
//! │ contenuto grezzo                  │   60% dell'altezza
//! └───────────────────────────────────┘
//!  riga di stato
//!  riga di aiuto
//! ```

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Focus, InputKind, Mode};
use crate::store::{TaskEntry, NOTES_DIR};
use crate::task::Status;

/// Colore del bordo del pannello che ha il focus.
const FOCUS: Color = Color::Cyan;

pub fn render(frame: &mut Frame, app: &App) {
    let help = help_lines(app, frame.area().width);
    let [main, status_area, help_area] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(u16::try_from(help.len()).unwrap_or(u16::MAX)),
    ])
    .areas(frame.area());
    let [top, preview_area] =
        Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(main);
    let [projects_area, tasks_area] =
        Layout::horizontal([Constraint::Percentage(30), Constraint::Percentage(70)]).areas(top);

    render_projects(frame, app, projects_area);
    render_tasks(frame, app, tasks_area);
    render_preview(frame, app, preview_area);
    frame.render_widget(Paragraph::new(status_line(app)), status_area);
    frame.render_widget(Paragraph::new(help), help_area);
}

fn panel(title: String, focused: bool) -> Block<'static> {
    let block = Block::bordered().title(format!(" {title} "));
    if focused {
        block
            .border_style(Style::new().fg(FOCUS))
            .title_style(Style::new().fg(FOCUS).add_modifier(Modifier::BOLD))
    } else {
        block
    }
}

/// Lista con il marcatore `> ` sulla riga selezionata; in negativo solo se il pannello ha il focus.
fn render_list(
    frame: &mut Frame,
    area: Rect,
    block: Block<'static>,
    items: Vec<ListItem<'static>>,
    selected: usize,
    focused: bool,
    empty_hint: &'static str,
) {
    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(empty_hint)
                .style(Style::new().fg(Color::DarkGray))
                .wrap(Wrap { trim: true })
                .block(block),
            area,
        );
        return;
    }
    let highlight = if focused {
        Style::new().add_modifier(Modifier::REVERSED)
    } else {
        Style::new().add_modifier(Modifier::BOLD)
    };
    let list = List::new(items)
        .block(block)
        .highlight_symbol("> ")
        .highlight_style(highlight);
    let mut state = ListState::default().with_selected(Some(selected));
    frame.render_stateful_widget(list, area, &mut state);
}

fn render_projects(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Projects;
    let width = app
        .projects
        .iter()
        .map(|p| p.name.chars().count())
        .max()
        .unwrap_or(0);
    let items = app
        .projects
        .iter()
        .map(|p| ListItem::new(format!("{:<width$}  {}/{}", p.name, p.open, p.total)))
        .collect();
    render_list(
        frame,
        area,
        panel("Progetti".into(), focused),
        items,
        app.project_sel,
        focused,
        "Nessun progetto: premi n per crearne uno",
    );
}

fn render_tasks(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Tasks;
    let title = app
        .selected_project()
        .map_or_else(|| "Task".to_string(), |p| p.name.clone());
    let (items, selected_row) = task_rows(app);
    let hint = if app.selected_project().is_some() {
        "Nessun task: premi n per crearne uno"
    } else {
        ""
    };
    render_list(
        frame,
        area,
        panel(title, focused),
        items,
        selected_row,
        focused,
        hint,
    );
}

fn render_preview(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Preview;
    // Per le note anche la cartella, così si vede che il file sta in `NOTES/`.
    let title = app
        .selected_task()
        .and_then(|t| {
            let name = t.path.file_name()?.to_string_lossy().into_owned();
            Some(if t.note {
                format!("{NOTES_DIR}/{name}")
            } else {
                name
            })
        })
        .unwrap_or_else(|| "Anteprima".to_string());
    let block = panel(title, focused);
    let paragraph = match &app.preview {
        Some(text) => Paragraph::new(text.replace('\t', "    "))
            .wrap(Wrap { trim: false })
            .scroll((app.preview_scroll, 0)),
        None => Paragraph::new("Nessun task selezionato").style(Style::new().fg(Color::DarkGray)),
    };
    frame.render_widget(paragraph.block(block), area);
}

/// Righe del pannello task: un'intestazione per gruppo (HIGH, MEDIUM, LOW, IN LAVORAZIONE,
/// DA TESTARE, NOTE, COMPLETATI) seguita dai suoi task.
/// Il gruppo lo decidono solo i task di primo livello: quelli annidati seguono chi li richiede,
/// rientrati di due spazi per livello.
/// Restituisce anche la riga a cui corrisponde `app.task_sel`, che conta solo i task.
fn task_rows(app: &App) -> (Vec<ListItem<'static>>, usize) {
    let header_style = Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD);
    let mut items = Vec::new();
    let mut selected_row = 0;
    let mut current_group = None;
    for (i, row) in app.tasks.iter().enumerate() {
        let t = &row.task;
        if row.depth == 0 {
            let group = if t.note { "NOTE" } else { t.group().label() };
            if current_group != Some(group) {
                items.push(ListItem::new(Line::from(group).style(header_style)));
                current_group = Some(group);
            }
        }
        if i == app.task_sel {
            selected_row = items.len();
        }
        items.push(task_item(t, row.depth));
    }
    (items, selected_row)
}

fn task_item(t: &TaskEntry, depth: usize) -> ListItem<'static> {
    let mut spans = vec![Span::raw("  ".repeat(depth))];
    if !t.note {
        spans.push(Span::raw(if t.completed { "[x] " } else { "[ ] " }));
    }
    match t.status {
        Some(Status::Working) => {
            spans.push(Span::styled("⟳ ", Style::new().fg(Color::Yellow)));
        }
        Some(Status::Failed) => spans.push(Span::styled("✗ ", Style::new().fg(Color::Red))),
        Some(Status::Review) | None => {}
    }
    if t.invalid {
        spans.push(Span::styled("⚠ ", Style::new().fg(Color::Yellow)));
    }
    spans.push(Span::raw(t.title.clone()));
    let tags = t.tags.iter().map(|tag| (format!(" #{tag}"), Color::Cyan));
    let assigned = t.assigned.iter().map(|a| (format!(" @{a}"), Color::Green));
    let mut badges = tags.chain(assigned).peekable();
    if badges.peek().is_some() {
        spans.push(Span::raw(" "));
    }
    for (text, color) in badges {
        spans.push(Span::styled(text, Style::new().fg(color)));
    }
    let style = if t.completed {
        Style::new().fg(Color::DarkGray)
    } else {
        Style::new()
    };
    ListItem::new(Line::from(spans)).style(style)
}

fn status_line(app: &App) -> Line<'static> {
    match &app.mode {
        Mode::Input { kind, buffer } => {
            let label = match kind {
                InputKind::Project => "Nuovo progetto".to_string(),
                InputKind::Task => "Nuovo task".to_string(),
                InputKind::Subtask { title, .. } => format!("Nuovo sottotask di \"{title}\""),
                InputKind::Note => "Nuova nota".to_string(),
                InputKind::Rename { .. } => "Rinomina".to_string(),
            };
            let mut text = format!("{label}: {buffer}█");
            if let Some(err) = &app.status {
                text.push_str(&format!("   ({err})"));
            }
            Line::from(text)
        }
        Mode::Confirm { prompt, .. } => {
            Line::from(format!("{prompt} (y/n)")).style(Style::new().fg(Color::Yellow))
        }
        Mode::Normal => Line::from(app.status.clone().unwrap_or_default()),
    }
}

/// Scorciatoie del contesto attuale. Se non stanno in `width` colonne vanno a capo,
/// spezzando solo tra una scorciatoia e l'altra.
fn help_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let completed = if app.hide_completed {
        "c mostra completati"
    } else {
        "c nascondi completati"
    };
    let notes = if app.hide_notes {
        "a mostra note"
    } else {
        "a nascondi note"
    };
    let text = match (&app.mode, app.focus) {
        (Mode::Input { .. }, _) => "⏎ conferma  esc annulla".to_string(),
        (Mode::Confirm { .. }, _) => "y conferma  qualsiasi altro tasto annulla".to_string(),
        (Mode::Normal, Focus::Projects) => {
            format!("hjkl naviga  n nuovo progetto  A nuova nota  d elimina  {completed}  {notes}  q esci")
        }
        (Mode::Normal, Focus::Tasks) => format!(
            "hjkl naviga  ␣ completa  p priorità  x assegna ad AI  r rinomina  ⏎ apri  n nuovo  N sottotask  A nuova nota  d elimina  {completed}  {notes}  q esci"
        ),
        (Mode::Normal, Focus::Preview) => {
            "jk scorri  h indietro  ␣ completa  p priorità  x assegna ad AI  r rinomina  ⏎ apri  d elimina  q esci".to_string()
        }
    };
    let mut lines: Vec<String> = Vec::new();
    for item in text.split("  ") {
        match lines.last_mut() {
            Some(line) if line.chars().count() + 2 + item.chars().count() <= usize::from(width) => {
                line.push_str("  ");
                line.push_str(item);
            }
            _ => lines.push(item.to_string()),
        }
    }
    lines
        .into_iter()
        .map(|l| Line::from(l).style(Style::new().fg(Color::DarkGray)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{app_with, fixture_root, press, type_text, write, RecordingOpener};
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;
    use ratatui::crossterm::event::KeyCode::*;
    use ratatui::Terminal;

    const W: u16 = 100;
    const H: u16 = 30;

    fn buffer(app: &App) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(W, H)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        terminal.backend().buffer().clone()
    }

    fn screen(app: &App) -> String {
        let buf = buffer(app);
        buf.content
            .chunks(buf.area.width as usize)
            .map(|row| {
                row.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn line_of(screen: &str, needle: &str) -> usize {
        screen
            .lines()
            .position(|l| l.contains(needle))
            .unwrap_or_else(|| panic!("{needle:?} non trovato in:\n{screen}"))
    }

    /// Colonna (in caratteri) di `needle` nella riga `row`.
    fn col_of(screen: &str, row: usize, needle: &str) -> usize {
        let line = screen.lines().nth(row).unwrap();
        let byte = line
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} non trovato in {line:?}"));
        line[..byte].chars().count()
    }

    #[test]
    fn three_panels_projects_left_tasks_right_preview_below() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let top = line_of(&s, "Progetti");
        assert_eq!(top, 0, "{s}");
        assert!(col_of(&s, top, "General") >= (W as usize) * 30 / 100, "{s}");
        let preview = line_of(&s, "a.md");
        assert!(preview > line_of(&s, "comprare un gatto"), "{s}");
        assert!(
            preview < (H as usize) / 2,
            "l'anteprima occupa la parte bassa:\n{s}"
        );
    }

    #[test]
    fn projects_panel_lists_names_with_open_total() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.contains("> General  2/3"), "{s}");
        assert!(s.contains("  Spesa    1/1"), "{s}");
    }

    #[test]
    fn tasks_panel_groups_by_priority_with_tags() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/urgente.md"),
            "---\ntitle: urgente\npriority: high\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "HIGH"),
            line_of(&s, "> [ ] urgente"),
            line_of(&s, "MEDIUM"),
            line_of(&s, "  [ ] comprare le crocchette  #gatto"),
            line_of(&s, "  [ ] ⚠ rotto"),
            line_of(&s, "COMPLETATI"),
            line_of(&s, "  [x] comprare un gatto  #gatto"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(!s.contains("LOW"), "i gruppi vuoti non compaiono:\n{s}");
    }

    #[test]
    fn rows_show_assigned_with_at_prefix_after_tags() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/a.md"),
            "---\ntitle: comprare le crocchette\ntags: [gatto]\nassigned: [pippo, pluto]\n---\n",
        );
        write(
            &dir.path().join("General/solo.md"),
            "---\ntitle: solo\nassigned: pippo\n---\n",
        );
        write(
            &dir.path().join("General/NOTES/n.md"),
            "---\ntitle: nota\nassigned: [pluto]\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(
            s.contains("[ ] comprare le crocchette  #gatto @pippo @pluto"),
            "{s}"
        );
        assert!(s.contains("[ ] solo  @pippo"), "{s}");
        assert!(s.contains("  nota  @pluto"), "{s}");
    }

    #[test]
    fn dependents_are_indented_under_requirement_even_when_completed() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/c.md"),
            "---\ntitle: accarezzare\ncreated: 2026-01-05\ndepends_on: [b]\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "> [ ] comprare le crocchette  #gatto"),
            line_of(&s, "  [ ] ⚠ rotto"),
            line_of(&s, "COMPLETATI"),
            line_of(&s, "  [x] comprare un gatto  #gatto"),
            line_of(&s, "    [ ] accarezzare"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
    }

    #[test]
    fn selection_marker_lands_on_task_rows_not_headers() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Down, Down]);
        let s = screen(&app);
        assert!(s.contains("> [x] comprare un gatto"), "{s}");
        assert!(
            !s.contains("> COMPLETATI") && !s.contains("> MEDIUM"),
            "{s}"
        );
    }

    #[test]
    fn preview_shows_raw_file_of_selected_task() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let title = line_of(&s, "a.md");
        assert!(s.lines().nth(title + 1).unwrap().contains("---"), "{s}");
        assert!(
            s.lines()
                .nth(title + 2)
                .unwrap()
                .contains("title: comprare le crocchette"),
            "{s}"
        );
        press(&mut app, &[Char('l'), Down, Down]);
        let s = screen(&app);
        assert!(s.contains("b.md"), "{s}");
        assert!(s.contains("completed: 2026-01-03"), "{s}");
    }

    #[test]
    fn preview_scroll_hides_first_lines() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char('l'), Char('j'), Char('j')]);
        let s = screen(&app);
        let title = line_of(&s, "a.md");
        assert!(
            s.lines()
                .nth(title + 1)
                .unwrap()
                .contains("created: 2026-01-01"),
            "{s}"
        );
    }

    #[test]
    fn long_preview_lines_wrap() {
        let dir = fixture_root();
        let long = format!("{} FINE\n", "parola ".repeat(30));
        write(&dir.path().join("Spesa/latte.md"), &long);
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        assert!(screen(&app).contains("FINE"));
    }

    #[test]
    fn focused_panel_has_highlighted_border() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let preview_row = line_of(&screen(&app), "a.md") as u16;
        let corners = |app: &App| {
            let buf = buffer(app);
            [
                buf[(0, 0)].fg,
                buf[(W * 30 / 100, 0)].fg,
                buf[(0, preview_row)].fg,
            ]
        };
        assert_eq!(corners(&app), [FOCUS, Color::Reset, Color::Reset]);
        press(&mut app, &[Char('l')]);
        assert_eq!(corners(&app), [Color::Reset, FOCUS, Color::Reset]);
        press(&mut app, &[Char('l')]);
        assert_eq!(corners(&app), [Color::Reset, Color::Reset, FOCUS]);
    }

    #[test]
    fn empty_project_shows_hints() {
        let dir = fixture_root();
        std::fs::create_dir(dir.path().join("Vuoto")).unwrap();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Down]);
        let s = screen(&app);
        assert!(s.contains("Nessun task: premi n per crearne uno"), "{s}");
        assert!(s.contains("Nessun task selezionato"), "{s}");
    }

    #[test]
    fn help_line_depends_on_focus() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.contains("n nuovo progetto"), "{s}");
        assert!(s.contains("q esci"), "{s}");
        press(&mut app, &[Char('l')]);
        let s = screen(&app);
        assert!(s.contains("␣ completa"), "{s}");
        assert!(s.contains("c nascondi completati"), "{s}");
        assert!(
            s.contains("q esci"),
            "la riga di aiuto va a capo invece di tagliarsi: {s}"
        );
        press(&mut app, &[Char('c')]);
        assert!(screen(&app).contains("c mostra completati"));
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("jk scorri"));
    }

    #[test]
    fn input_confirm_and_status_lines() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char('n')]);
        type_text(&mut app, "tor");
        assert!(screen(&app).contains("Nuovo task: tor█"));
        press(&mut app, &[Esc, Char('d')]);
        assert!(screen(&app).contains("Spostare \"comprare le crocchette\" nel Cestino? (y/n)"));
        press(&mut app, &[Char('n')]);
        assert!(screen(&app).contains("Annullato"));
    }

    #[test]
    fn subtask_prompt_names_parent_and_help_lists_shift_n() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("N sottotask"));
        press(&mut app, &[Char('N')]);
        type_text(&mut app, "sf");
        let s = screen(&app);
        assert!(
            s.contains("Nuovo sottotask di \"comprare le crocchette\": sf█"),
            "{s}"
        );
    }

    #[test]
    fn rename_prompt_and_help_list_r() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("r rinomina"));
        press(&mut app, &[Char('r')]);
        let s = screen(&app);
        assert!(s.contains("Rinomina: comprare le crocchette█"), "{s}");
    }

    #[test]
    fn notes_have_their_own_group_without_checkbox() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/NOTES/razze.md"),
            "---\ntitle: razze di gatti\ntags: [gatto]\n---\n",
        );
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "  [ ] ⚠ rotto"),
            line_of(&s, "NOTE"),
            line_of(&s, "  razze di gatti  #gatto"),
            line_of(&s, "COMPLETATI"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(!s.contains("] razze"), "{s}");
        press(&mut app, &[Char('l'), Down, Down]);
        let s = screen(&app);
        assert!(s.contains("> razze di gatti"), "{s}");
        assert!(s.contains("NOTES/razze.md"), "{s}");
        press(&mut app, &[Char('a')]);
        let s = screen(&app);
        assert!(!s.contains("NOTE") && !s.contains("razze"), "{s}");
        assert!(s.contains("a mostra note"), "{s}");
    }

    #[test]
    fn note_prompt_and_help_list_a() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(
            s.contains("A nuova nota") && s.contains("a nascondi note"),
            "{s}"
        );
        press(&mut app, &[Char('A')]);
        type_text(&mut app, "raz");
        assert!(screen(&app).contains("Nuova nota: raz█"));
    }

    #[test]
    fn hidden_completed_hides_their_header() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('c')]);
        assert!(!screen(&app).contains("COMPLETATI"));
    }

    fn screen_sized(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buf = terminal.backend().buffer().clone();
        buf.content
            .chunks(width as usize)
            .map(|row| {
                row.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn ai_assignee_is_shown_and_only_status_moves_tasks_into_ai_groups() {
        let dir = tempfile::tempdir().unwrap();
        let g = dir.path().join("General");
        write(
            &g.join("basso.md"),
            "---\ntitle: basso\npriority: low\n---\n",
        );
        write(
            &g.join("coda.md"),
            "---\ntitle: coda\nassigned: [AI]\n---\n",
        );
        write(
            &g.join("lavoro.md"),
            "---\ntitle: lavoro\ntags: [AI]\nstatus: working\n---\n",
        );
        write(
            &g.join("fallito.md"),
            "---\ntitle: fallito\ntags: [AI]\nstatus: failed\n---\n",
        );
        write(
            &g.join("testare.md"),
            "---\ntitle: testare\ntags: [AI]\nstatus: review\n---\n",
        );
        write(&g.join("NOTES/nota.md"), "---\ntitle: nota\n---\n");
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        let s = screen_sized(&app, 120, 60);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "[ ] coda  @AI"),
            line_of(&s, "LOW"),
            line_of(&s, "[ ] basso"),
            line_of(&s, "IN LAVORAZIONE"),
            line_of(&s, "[ ] ⟳ lavoro  #AI"),
            line_of(&s, "DA TESTARE"),
            line_of(&s, "[ ] ✗ fallito  #AI"),
            line_of(&s, "[ ] testare  #AI"),
            line_of(&s, "NOTE"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(!s.contains("CODA AI"), "{s}");
        assert!(
            s.contains("x assegna ad AI") && !s.contains("avvia Claude"),
            "aiuto:\n{s}"
        );
    }
}

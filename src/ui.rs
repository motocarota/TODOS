//! Renders the TUI from the `App` state.
//!
//! ```text
//! ┌ Projects ─┐┌ <project> ───────────┐   40% of the height
//! └───────────┘└──────────────────────┘   columns 30/70
//! ┌ <file of the selected task> ──────┐
//! │ raw content                       │   60% of the height
//! └───────────────────────────────────┘
//!  status line
//!  help line
//! ```

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListItem, ListState, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Focus, InputKind, Mode};
use crate::store::{TaskEntry, NOTES_DIR};
use crate::task::Status;

/// Border color of the focused panel.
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

/// List with the `> ` marker on the selected row; reversed only if the panel has focus.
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
        panel("Projects".into(), focused),
        items,
        app.project_sel,
        focused,
        "No projects: press n to create one",
    );
}

fn render_tasks(frame: &mut Frame, app: &App, area: Rect) {
    let focused = app.focus == Focus::Tasks;
    let title = app
        .selected_project()
        .map_or_else(|| "Task".to_string(), |p| p.name.clone());
    let (items, selected_row) = task_rows(app);
    let hint = if app.selected_project().is_some() {
        "No tasks: press n to create one"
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
    // For notes also the folder, so it's clear the file lives in `NOTES/`.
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
        .unwrap_or_else(|| "Preview".to_string());
    let block = panel(title, focused);
    let paragraph = match &app.preview {
        Some(text) => Paragraph::new(text.replace('\t', "    "))
            .wrap(Wrap { trim: false })
            .scroll((app.preview_scroll, 0)),
        None => Paragraph::new("No task selected").style(Style::new().fg(Color::DarkGray)),
    };
    frame.render_widget(paragraph.block(block), area);
}

/// Rows of the task panel: one header per group (HIGH, MEDIUM, LOW, NOTES, COMPLETED)
/// followed by its tasks.
/// Only top-level tasks decide the group: nested ones follow the task that requires them,
/// indented by two spaces per level.
/// Also returns the row that `app.task_sel` maps to, which counts only tasks.
fn task_rows(app: &App) -> (Vec<ListItem<'static>>, usize) {
    let header_style = Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD);
    let mut items = Vec::new();
    let mut selected_row = 0;
    let mut current_group = None;
    for (i, row) in app.tasks.iter().enumerate() {
        let t = &row.task;
        if row.depth == 0 {
            let group = if t.note { "NOTES" } else { t.group().label() };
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
    if let Some(status) = t.status {
        let (label, color) = status_badge(status);
        spans.push(Span::styled(format!(" ({label})"), Style::new().fg(color)));
    }
    let style = if t.completed {
        Style::new().fg(Color::DarkGray)
    } else {
        Style::new()
    };
    ListItem::new(Line::from(spans)).style(style)
}

/// Label and color of the work status shown after the assignees.
fn status_badge(status: Status) -> (&'static str, Color) {
    match status {
        Status::Working => ("working", Color::Yellow),
        Status::Review => ("ready", Color::Green),
        Status::Failed => ("failed", Color::Red),
    }
}

fn status_line(app: &App) -> Line<'static> {
    match &app.mode {
        Mode::Input { kind, buffer } => {
            let label = match kind {
                InputKind::Project => "New project".to_string(),
                InputKind::Task => "New task".to_string(),
                InputKind::Subtask { title, .. } => format!("New subtask of \"{title}\""),
                InputKind::Note => "New note".to_string(),
                InputKind::Rename { .. } => "Rename".to_string(),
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

/// Shortcuts for the current context. If they don't fit in `width` columns they wrap,
/// breaking only between one shortcut and the next.
fn help_lines(app: &App, width: u16) -> Vec<Line<'static>> {
    let completed = if app.hide_completed {
        "c show completed"
    } else {
        "c hide completed"
    };
    let notes = if app.hide_notes {
        "a show notes"
    } else {
        "a hide notes"
    };
    let text = match (&app.mode, app.focus) {
        (Mode::Input { .. }, _) => "⏎ confirm  esc cancel".to_string(),
        (Mode::Confirm { .. }, _) => "y confirm  any other key cancels".to_string(),
        (Mode::Normal, Focus::Projects) => {
            format!("hjkl navigate  n new project  A new note  d delete  {completed}  {notes}  q quit")
        }
        (Mode::Normal, Focus::Tasks) => format!(
            "hjkl navigate  ␣ complete  p priority  x assign to AI  r rename  ⏎ open  n new  N subtask  A new note  d delete  {completed}  {notes}  q quit"
        ),
        (Mode::Normal, Focus::Preview) => {
            "jk scroll  h back  ␣ complete  p priority  x assign to AI  r rename  ⏎ open  d delete  q quit".to_string()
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
            .unwrap_or_else(|| panic!("{needle:?} not found in:\n{screen}"))
    }

    /// Column (in characters) of `needle` in row `row`.
    fn col_of(screen: &str, row: usize, needle: &str) -> usize {
        let line = screen.lines().nth(row).unwrap();
        let byte = line
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} not found in {line:?}"));
        line[..byte].chars().count()
    }

    #[test]
    fn three_panels_projects_left_tasks_right_preview_below() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let top = line_of(&s, "Projects");
        assert_eq!(top, 0, "{s}");
        assert!(col_of(&s, top, "General") >= (W as usize) * 30 / 100, "{s}");
        let preview = line_of(&s, "a.md");
        assert!(preview > line_of(&s, "buy a cat"), "{s}");
        assert!(
            preview < (H as usize) / 2,
            "the preview takes the lower part:\n{s}"
        );
    }

    #[test]
    fn projects_panel_lists_names_with_open_total() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.contains("> General   2/3"), "{s}");
        assert!(s.contains("  Shopping  1/1"), "{s}");
    }

    #[test]
    fn tasks_panel_groups_by_priority_with_tags() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/urgent.md"),
            "---\ntitle: urgent\npriority: high\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "HIGH"),
            line_of(&s, "> [ ] urgent"),
            line_of(&s, "MEDIUM"),
            line_of(&s, "  [ ] buy cat food  #cat"),
            line_of(&s, "  [ ] ⚠ broken"),
            line_of(&s, "COMPLETED"),
            line_of(&s, "  [x] buy a cat  #cat"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(!s.contains("LOW"), "empty groups don't show up:\n{s}");
    }

    #[test]
    fn rows_show_assigned_with_at_prefix_after_tags() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/a.md"),
            "---\ntitle: buy cat food\ntags: [cat]\nassigned: [alice, bob]\n---\n",
        );
        write(
            &dir.path().join("General/solo.md"),
            "---\ntitle: solo\nassigned: alice\n---\n",
        );
        write(
            &dir.path().join("General/NOTES/n.md"),
            "---\ntitle: note\nassigned: [bob]\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.contains("[ ] buy cat food  #cat @alice @bob"), "{s}");
        assert!(s.contains("[ ] solo  @alice"), "{s}");
        assert!(s.contains("  note  @bob"), "{s}");
    }

    #[test]
    fn dependents_are_indented_under_requirement_even_when_completed() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/c.md"),
            "---\ntitle: pet the cat\ncreated: 2026-01-05\ndepends_on: [b]\n---\n",
        );
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "> [ ] buy cat food  #cat"),
            line_of(&s, "  [ ] ⚠ broken"),
            line_of(&s, "COMPLETED"),
            line_of(&s, "  [x] buy a cat  #cat"),
            line_of(&s, "    [ ] pet the cat"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
    }

    #[test]
    fn selection_marker_lands_on_task_rows_not_headers() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Down, Down]);
        let s = screen(&app);
        assert!(s.contains("> [x] buy a cat"), "{s}");
        assert!(!s.contains("> COMPLETED") && !s.contains("> MEDIUM"), "{s}");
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
                .contains("title: buy cat food"),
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
        let long = format!("{} END\n", "word ".repeat(30));
        write(&dir.path().join("Shopping/milk.md"), &long);
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down]);
        assert!(screen(&app).contains("END"));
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
        std::fs::create_dir(dir.path().join("Void")).unwrap();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Down]);
        let s = screen(&app);
        assert!(s.contains("No tasks: press n to create one"), "{s}");
        assert!(s.contains("No task selected"), "{s}");
    }

    #[test]
    fn help_line_depends_on_focus() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.contains("n new project"), "{s}");
        assert!(s.contains("q quit"), "{s}");
        press(&mut app, &[Char('l')]);
        let s = screen(&app);
        assert!(s.contains("␣ complete"), "{s}");
        assert!(s.contains("c hide completed"), "{s}");
        assert!(
            s.contains("q quit"),
            "the help line wraps instead of being cut: {s}"
        );
        press(&mut app, &[Char('c')]);
        assert!(screen(&app).contains("c show completed"));
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("jk scroll"));
    }

    #[test]
    fn input_confirm_and_status_lines() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l'), Char('n')]);
        type_text(&mut app, "cak");
        assert!(screen(&app).contains("New task: cak█"));
        press(&mut app, &[Esc, Char('d')]);
        assert!(screen(&app).contains("Move \"buy cat food\" to the Trash? (y/n)"));
        press(&mut app, &[Char('n')]);
        assert!(screen(&app).contains("Cancelled"));
    }

    #[test]
    fn subtask_prompt_names_parent_and_help_lists_shift_n() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("N subtask"));
        press(&mut app, &[Char('N')]);
        type_text(&mut app, "sf");
        let s = screen(&app);
        assert!(s.contains("New subtask of \"buy cat food\": sf█"), "{s}");
    }

    #[test]
    fn rename_prompt_and_help_list_r() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        assert!(screen(&app).contains("r rename"));
        press(&mut app, &[Char('r')]);
        let s = screen(&app);
        assert!(s.contains("Rename: buy cat food█"), "{s}");
    }

    #[test]
    fn notes_have_their_own_group_without_checkbox() {
        let dir = fixture_root();
        write(
            &dir.path().join("General/NOTES/breeds.md"),
            "---\ntitle: cat breeds\ntags: [cat]\n---\n",
        );
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "  [ ] ⚠ broken"),
            line_of(&s, "NOTES"),
            line_of(&s, "  cat breeds  #cat"),
            line_of(&s, "COMPLETED"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(!s.contains("] cat breeds"), "{s}");
        press(&mut app, &[Char('l'), Down, Down]);
        let s = screen(&app);
        assert!(s.contains("> cat breeds"), "{s}");
        assert!(s.contains("NOTES/breeds.md"), "{s}");
        press(&mut app, &[Char('a')]);
        let s = screen(&app);
        assert!(!s.contains("NOTES") && !s.contains("breeds"), "{s}");
        assert!(s.contains("a show notes"), "{s}");
    }

    #[test]
    fn note_prompt_and_help_list_a() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(
            s.contains("A new note") && s.contains("a hide notes"),
            "{s}"
        );
        press(&mut app, &[Char('A')]);
        type_text(&mut app, "cat");
        assert!(screen(&app).contains("New note: cat█"));
    }

    #[test]
    fn hidden_completed_hides_their_header() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('c')]);
        assert!(!screen(&app).contains("COMPLETED"));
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
    fn ai_status_is_shown_after_assignees_and_tasks_stay_in_their_group() {
        let dir = tempfile::tempdir().unwrap();
        let g = dir.path().join("General");
        write(
            &g.join("minor.md"),
            "---\ntitle: minor\npriority: low\n---\n",
        );
        write(
            &g.join("queued.md"),
            "---\ntitle: queued\nassigned: [AI]\n---\n",
        );
        write(
            &g.join("work.md"),
            "---\ntitle: work\ntags: [AI]\nstatus: working\n---\n",
        );
        write(
            &g.join("failed.md"),
            "---\ntitle: failed\ntags: [AI]\nstatus: failed\n---\n",
        );
        write(
            &g.join("to-test.md"),
            "---\ntitle: to test\ntags: [AI]\nstatus: review\n---\n",
        );
        write(
            &g.join("approved.md"),
            "---\ntitle: approved\ncompleted: 2026-12-10\nassigned: [AI]\nstatus: review\n---\n",
        );
        write(&g.join("NOTES/note.md"), "---\ntitle: note\n---\n");
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Char('l')]);
        let s = screen_sized(&app, 120, 60);
        let order = [
            line_of(&s, "MEDIUM"),
            line_of(&s, "[ ] failed  #AI (failed)"),
            line_of(&s, "[ ] queued  @AI"),
            line_of(&s, "[ ] to test  #AI (ready)"),
            line_of(&s, "[ ] work  #AI (working)"),
            line_of(&s, "LOW"),
            line_of(&s, "[ ] minor"),
            line_of(&s, "NOTES"),
            line_of(&s, "COMPLETED"),
            line_of(&s, "[x] approved  @AI (ready)"),
        ];
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}\n{s}");
        assert!(
            !s.contains("IN PROGRESS") && !s.contains("TO TEST"),
            "status doesn't move tasks into separate groups:\n{s}"
        );
        assert!(!s.contains("AI QUEUE"), "{s}");
        assert!(
            s.contains("x assign to AI") && !s.contains("launch Claude"),
            "help:\n{s}"
        );
    }
}

//! Rendering della TUI a partire dallo stato `App`.

use ratatui::layout::{Constraint, Layout};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{List, ListItem, ListState, Paragraph};
use ratatui::Frame;

use crate::app::{App, InputKind, Mode, View};

pub fn render(frame: &mut Frame, app: &App) {
    let [title_area, list_area, status_area, help_area] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    let title = match &app.view {
        View::Projects => "TODOS".to_string(),
        View::Tasks { name, .. } => name.clone(),
    };
    frame.render_widget(
        Paragraph::new(Line::from(title).style(Style::new().add_modifier(Modifier::BOLD))),
        title_area,
    );

    let items = match app.view {
        View::Projects => project_items(app),
        View::Tasks { .. } => task_items(app),
    };
    if items.is_empty() {
        let hint = match app.view {
            View::Projects => "  Nessun progetto: premi n per crearne uno",
            View::Tasks { .. } => "  Nessun task: premi n per crearne uno",
        };
        frame.render_widget(Paragraph::new(hint).style(Style::new().fg(Color::DarkGray)), list_area);
    } else {
        let list = List::new(items)
            .highlight_symbol("> ")
            .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        let mut state = ListState::default().with_selected(Some(app.selected));
        frame.render_stateful_widget(list, list_area, &mut state);
    }

    frame.render_widget(Paragraph::new(status_line(app)), status_area);
    frame.render_widget(Paragraph::new(help_line(app)), help_area);
}

fn project_items(app: &App) -> Vec<ListItem<'static>> {
    let width = app.projects.iter().map(|p| p.name.chars().count()).max().unwrap_or(0);
    app.projects
        .iter()
        .map(|p| ListItem::new(format!("{:<width$}  {:>3}/{} task", p.name, p.open, p.total)))
        .collect()
}

fn task_items(app: &App) -> Vec<ListItem<'static>> {
    app.tasks
        .iter()
        .map(|t| {
            let mut spans = vec![Span::raw(if t.completed { "[x] " } else { "[ ] " })];
            if t.invalid {
                spans.push(Span::styled("⚠ ", Style::new().fg(Color::Yellow)));
            }
            spans.push(Span::raw(t.title.clone()));
            if !t.tags.is_empty() {
                spans.push(Span::raw(" "));
            }
            for tag in &t.tags {
                spans.push(Span::styled(format!(" #{tag}"), Style::new().fg(Color::Cyan)));
            }
            let style = if t.completed { Style::new().fg(Color::DarkGray) } else { Style::new() };
            ListItem::new(Line::from(spans)).style(style)
        })
        .collect()
}

fn status_line(app: &App) -> Line<'static> {
    match &app.mode {
        Mode::Input { kind, buffer } => {
            let label = match kind {
                InputKind::Project => "Nuovo progetto",
                InputKind::Task => "Nuovo task",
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

fn help_line(app: &App) -> Line<'static> {
    let text = match (&app.mode, &app.view) {
        (Mode::Input { .. }, _) => "⏎ conferma  esc annulla",
        (Mode::Confirm { .. }, _) => "y conferma  qualsiasi altro tasto annulla",
        (Mode::Normal, View::Projects) => "↑↓/jk muovi  ⏎ apri  n nuovo  d elimina  q esci",
        (Mode::Normal, View::Tasks { .. }) if app.hide_completed => {
            "␣ completa  ⏎ apri in Sublime  n nuovo  d elimina  h mostra completati  esc indietro  q esci"
        }
        (Mode::Normal, View::Tasks { .. }) => {
            "␣ completa  ⏎ apri in Sublime  n nuovo  d elimina  h nascondi completati  esc indietro  q esci"
        }
    };
    Line::from(text).style(Style::new().fg(Color::DarkGray))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::{app_with, fixture_root, press, type_text, RecordingOpener};
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode::*;
    use ratatui::Terminal;

    fn screen(app: &App) -> String {
        let mut terminal = Terminal::new(TestBackend::new(100, 10)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buf = terminal.backend().buffer();
        buf.content
            .chunks(buf.area.width as usize)
            .map(|row| row.iter().map(|c| c.symbol()).collect::<String>().trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn projects_view() {
        let dir = fixture_root();
        let app = app_with(dir.path(), RecordingOpener::default());
        let s = screen(&app);
        assert!(s.starts_with("TODOS"), "{s}");
        assert!(s.contains("> General    2/3 task"), "{s}");
        assert!(s.contains("  Spesa      1/1 task"), "{s}");
        assert!(s.contains("q esci"), "{s}");
    }

    #[test]
    fn tasks_view() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Enter]);
        let s = screen(&app);
        assert!(s.starts_with("General"), "{s}");
        assert!(s.contains("> [ ] comprare le crocchette  #gatto"), "{s}");
        assert!(s.contains("  [ ] ⚠ rotto"), "{s}");
        assert!(s.contains("  [x] comprare un gatto  #gatto"), "{s}");
        assert!(s.contains("h nascondi completati"), "{s}");
    }

    #[test]
    fn input_confirm_and_status_lines() {
        let dir = fixture_root();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Enter, Char('n')]);
        type_text(&mut app, "tor");
        assert!(screen(&app).contains("Nuovo task: tor█"));
        press(&mut app, &[Esc, Char('d')]);
        assert!(screen(&app).contains("Spostare \"comprare le crocchette\" nel Cestino? (y/n)"));
        press(&mut app, &[Char('n')]);
        assert!(screen(&app).contains("Annullato"));
    }

    #[test]
    fn empty_project_shows_hint() {
        let dir = fixture_root();
        std::fs::create_dir(dir.path().join("Vuoto")).unwrap();
        let mut app = app_with(dir.path(), RecordingOpener::default());
        press(&mut app, &[Down, Down, Enter]);
        assert!(screen(&app).contains("Nessun task: premi n per crearne uno"));
    }
}

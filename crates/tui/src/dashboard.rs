use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use graph::{CodebaseGraph, Node};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    layout::{Constraint, Direction, Layout},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use std::io;
use std::sync::Arc;
use storage::Storage;

pub fn run_dashboard(_storage: Arc<Storage>, graph: Arc<CodebaseGraph>) -> anyhow::Result<()> {
    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let res = run_app(&mut terminal, graph);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = res {
        eprintln!("Dashboard error: {:?}", err);
    }

    Ok(())
}

struct App {
    nodes: Vec<Node>,
    selected_index: usize,
    list_state: ListState,
    graph: Arc<CodebaseGraph>,
}

impl App {
    fn new(graph: Arc<CodebaseGraph>) -> anyhow::Result<Self> {
        let nodes = graph.get_all_nodes(500)?;
        let mut list_state = ListState::default();
        if !nodes.is_empty() {
            list_state.select(Some(0));
        }

        Ok(Self {
            nodes,
            selected_index: 0,
            list_state,
            graph,
        })
    }

    fn next(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        self.selected_index = (self.selected_index + 1) % self.nodes.len();
        self.list_state.select(Some(self.selected_index));
    }

    fn previous(&mut self) {
        if self.nodes.is_empty() {
            return;
        }
        if self.selected_index == 0 {
            self.selected_index = self.nodes.len() - 1;
        } else {
            self.selected_index -= 1;
        }
        self.list_state.select(Some(self.selected_index));
    }
}

fn run_app<B: Backend>(
    terminal: &mut Terminal<B>,
    graph: Arc<CodebaseGraph>,
) -> anyhow::Result<()> {
    let mut app = App::new(graph)?;

    loop {
        terminal.draw(|f| ui(f, &mut app))?;

        if event::poll(std::time::Duration::from_millis(100))? {
            if let Event::Key(key) = event::read()? {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Down | KeyCode::Char('j') => app.next(),
                    KeyCode::Up | KeyCode::Char('k') => app.previous(),
                    _ => {}
                }
            }
        }
    }
}

fn ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(10),
            Constraint::Length(3),
        ])
        .split(f.area());

    // 1. Header
    let title = Paragraph::new(Line::from(vec![
        Span::styled(
            " CONETS ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(" Codebase Graph Explorer & Relationship Inspector"),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::Cyan)),
    );
    f.render_widget(title, chunks[0]);

    // 2. Middle Split (Left: Nodes List, Right: Node Details & Callers/Callees)
    let main_chunks = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(40), Constraint::Percentage(60)])
        .split(chunks[1]);

    // Left List
    let items: Vec<ListItem> = app
        .nodes
        .iter()
        .map(|node| {
            let kind_color = match node.kind.to_string().as_str() {
                "Function" => Color::Green,
                "Struct" => Color::Yellow,
                "File" => Color::Blue,
                "Module" => Color::Magenta,
                _ => Color::White,
            };

            let line = Line::from(vec![
                Span::styled(
                    format!("[{:<8}] ", node.kind.to_string()),
                    Style::default().fg(kind_color),
                ),
                Span::raw(&node.name),
            ]);
            ListItem::new(line)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(" Indexed Nodes ({}) ", app.nodes.len()))
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Yellow)),
        )
        .highlight_style(
            Style::default()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("▶ ");

    f.render_stateful_widget(list, main_chunks[0], &mut app.list_state);

    // Right Details
    let details_text = if let Some(selected) = app.nodes.get(app.selected_index) {
        let callers = app.graph.get_callers(&selected.id).unwrap_or_default();
        let callees = app.graph.get_callees(&selected.id).unwrap_or_default();
        let impacted = app
            .graph
            .get_impacted_nodes(&selected.id, 2)
            .unwrap_or_default();

        let mut lines = vec![
            Line::from(vec![
                Span::styled(
                    "Symbol:   ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    &selected.name,
                    Style::default()
                        .fg(Color::White)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Kind:     ", Style::default().fg(Color::Cyan)),
                Span::raw(selected.kind.to_string()),
            ]),
            Line::from(vec![
                Span::styled("Path:     ", Style::default().fg(Color::Cyan)),
                Span::raw(format!("{}:{:?}", selected.path, selected.start_line)),
            ]),
            Line::from(vec![
                Span::styled("Node ID:  ", Style::default().fg(Color::Cyan)),
                Span::raw(&selected.id),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "--- Callers (Incoming Edges) ---",
                Style::default().fg(Color::Green),
            )),
        ];

        if callers.is_empty() {
            lines.push(Line::from("  (No direct callers recorded in graph)"));
        } else {
            for c in callers {
                lines.push(Line::from(format!(
                    "  ← {} ({}) at {}:{:?}",
                    c.name,
                    c.kind.to_string(),
                    c.path,
                    c.start_line
                )));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "--- Callees (Outgoing Edges) ---",
            Style::default().fg(Color::Yellow),
        )));

        if callees.is_empty() {
            lines.push(Line::from("  (No direct callees recorded in graph)"));
        } else {
            for c in callees {
                lines.push(Line::from(format!(
                    "  → {} ({}) at {}:{:?}",
                    c.name,
                    c.kind.to_string(),
                    c.path,
                    c.start_line
                )));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "--- Impacted Dependencies (Reverse Graph BFS) ---",
            Style::default().fg(Color::Magenta),
        )));

        if impacted.is_empty() {
            lines.push(Line::from("  No dependent symbols or modules"));
        } else {
            for imp in impacted.iter().take(8) {
                lines.push(Line::from(format!(
                    "  • {} ({})",
                    imp.name,
                    imp.kind.to_string()
                )));
            }
        }

        lines
    } else {
        vec![Line::from("No node selected")]
    };

    let details_panel = Paragraph::new(details_text)
        .block(
            Block::default()
                .title(" Node Relationships & Impact ")
                .borders(Borders::ALL)
                .border_style(Style::default().fg(Color::Green)),
        )
        .wrap(Wrap { trim: true });

    f.render_widget(details_panel, main_chunks[1]);

    // 3. Footer
    let footer = Paragraph::new(Line::from(vec![
        Span::styled(
            " [↑/k] Up  [↓/j] Down ",
            Style::default().fg(Color::Black).bg(Color::White),
        ),
        Span::raw("  "),
        Span::styled(
            " [q/Esc] Exit Dashboard ",
            Style::default().fg(Color::Black).bg(Color::Red),
        ),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(Color::DarkGray)),
    );
    f.render_widget(footer, chunks[2]);
}

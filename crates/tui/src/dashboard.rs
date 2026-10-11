use crate::theme::Theme;
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use graph::{CodebaseGraph, Node};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    layout::{Constraint, Direction, Layout},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph, Wrap},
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
    achievements_loop(terminal, &mut app)
}

fn achievements_loop<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> anyhow::Result<()> {
    loop {
        terminal.draw(|f| ui(f, app))?;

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

    // 1. Header with black and deep purple styling (no emojis)
    let title = Paragraph::new(Line::from(vec![
        Span::styled(
            " CUNETS ",
            Style::default()
                .fg(Theme::DARK_BG)
                .bg(Theme::PRIMARY)
                .add_modifier(Modifier::BOLD),
        ),
        Span::styled(" | ", Style::default().fg(Theme::BORDER)),
        Span::styled(
            "Codebase Graph Explorer & Relationship Inspector",
            Style::default().fg(Theme::TEXT_BRIGHT),
        ),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::BORDER))
            .style(Style::default().bg(Theme::DARK_BG)),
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
                "Function" => Theme::SUCCESS,
                "Struct" => Theme::PRIMARY,
                "File" => Theme::INFO,
                "Module" => Theme::PRIMARY_DARK,
                _ => Theme::TEXT_MUTED,
            };

            let line = Line::from(vec![
                Span::styled(
                    format!("[{:<8}] ", node.kind.to_string()),
                    Style::default().fg(kind_color),
                ),
                Span::styled(&node.name, Style::default().fg(Theme::TEXT_MAIN)),
            ]);
            ListItem::new(line)
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(format!(" Indexed Nodes ({}) ", app.nodes.len()))
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Theme::BORDER))
                .style(Style::default().bg(Theme::PANEL_BG)),
        )
        .highlight_style(
            Style::default()
                .bg(Theme::SURFACE)
                .fg(Theme::PRIMARY_LIGHT)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol("> ");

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
                        .fg(Theme::PRIMARY)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    &selected.name,
                    Style::default()
                        .fg(Theme::TEXT_BRIGHT)
                        .add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("Kind:     ", Style::default().fg(Theme::PRIMARY_MUTED)),
                Span::styled(
                    selected.kind.to_string(),
                    Style::default().fg(Theme::TEXT_MAIN),
                ),
            ]),
            Line::from(vec![
                Span::styled("Path:     ", Style::default().fg(Theme::PRIMARY_MUTED)),
                Span::styled(
                    format!("{}:{:?}", selected.path, selected.start_line),
                    Style::default().fg(Theme::TEXT_MAIN),
                ),
            ]),
            Line::from(vec![
                Span::styled("Node ID:  ", Style::default().fg(Theme::PRIMARY_MUTED)),
                Span::styled(&selected.id, Style::default().fg(Theme::TEXT_DIM)),
            ]),
            Line::from(""),
            Line::from(Span::styled(
                "--- Callers (Incoming Edges) ---",
                Style::default()
                    .fg(Theme::PRIMARY)
                    .add_modifier(Modifier::BOLD),
            )),
        ];

        if callers.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (No direct callers recorded in graph)",
                Style::default().fg(Theme::TEXT_DIM),
            )));
        } else {
            for c in callers {
                lines.push(Line::from(vec![
                    Span::styled("  <- ", Style::default().fg(Theme::PRIMARY_MUTED)),
                    Span::styled(
                        format!(
                            "{} ({}) at {}:{:?}",
                            c.name,
                            c.kind.to_string(),
                            c.path,
                            c.start_line
                        ),
                        Style::default().fg(Theme::TEXT_MAIN),
                    ),
                ]));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "--- Callees (Outgoing Edges) ---",
            Style::default()
                .fg(Theme::INFO)
                .add_modifier(Modifier::BOLD),
        )));

        if callees.is_empty() {
            lines.push(Line::from(Span::styled(
                "  (No direct callees recorded in graph)",
                Style::default().fg(Theme::TEXT_DIM),
            )));
        } else {
            for c in callees {
                lines.push(Line::from(vec![
                    Span::styled("  -> ", Style::default().fg(Theme::INFO)),
                    Span::styled(
                        format!(
                            "{} ({}) at {}:{:?}",
                            c.name,
                            c.kind.to_string(),
                            c.path,
                            c.start_line
                        ),
                        Style::default().fg(Theme::TEXT_MAIN),
                    ),
                ]));
            }
        }

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "--- Impacted Dependencies (Reverse Graph BFS) ---",
            Style::default()
                .fg(Theme::WARNING)
                .add_modifier(Modifier::BOLD),
        )));

        if impacted.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No dependent symbols or modules",
                Style::default().fg(Theme::TEXT_DIM),
            )));
        } else {
            for imp in impacted.iter().take(8) {
                lines.push(Line::from(vec![
                    Span::styled("  * ", Style::default().fg(Theme::WARNING)),
                    Span::styled(
                        format!("{} ({})", imp.name, imp.kind.to_string()),
                        Style::default().fg(Theme::TEXT_MAIN),
                    ),
                ]));
            }
        }

        lines
    } else {
        vec![Line::from(Span::styled(
            "No node selected",
            Style::default().fg(Theme::TEXT_DIM),
        ))]
    };

    let details_panel = Paragraph::new(details_text)
        .block(
            Block::default()
                .title(" Node Relationships & Impact ")
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Theme::BORDER))
                .style(Style::default().bg(Theme::PANEL_BG)),
        )
        .wrap(Wrap { trim: true });

    f.render_widget(details_panel, main_chunks[1]);

    // 3. Footer with keybindings hints (no emojis)
    let footer = Paragraph::new(Line::from(vec![
        Span::styled(
            " [Up/k] Up | [Down/j] Down ",
            Style::default().fg(Theme::TEXT_MAIN).bg(Theme::SURFACE),
        ),
        Span::raw("  "),
        Span::styled(
            " [q/Esc] Exit Dashboard ",
            Style::default().fg(Theme::TEXT_MAIN).bg(Theme::SURFACE),
        ),
    ]))
    .block(
        Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::BORDER))
            .style(Style::default().bg(Theme::DARK_BG)),
    );
    f.render_widget(footer, chunks[2]);
}

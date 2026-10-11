use anyhow::Result;
use conets_core::Config;
use context::ContextPipeline;
use crossterm::{
    event::{
        self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyModifiers,
        MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use graph::CodebaseGraph;
use indexer::Indexer;
use observability::TokenTracker;
use providers::{
    gemini::GeminiProvider, mistral::MistralProvider, openrouter::OpenRouterProvider, Message,
    Provider, Role,
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState,
        Wrap,
    },
    Frame, Terminal,
};
use safety::{PermissionLevel, WorkspaceGuard};
use std::{
    collections::VecDeque,
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use storage::Storage;
use tools::{default_tools, Tool, ToolContext};

use crate::theme::Theme;

const SPINNER_FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[derive(Debug, Clone, PartialEq)]
pub enum AgentStatus {
    Idle,
    Reasoning,
    ExecutingTool(String),
    Paused,
}

#[derive(Debug, Clone)]
pub enum EntryType {
    User,
    Assistant,
    ToolCall { name: String, args: String },
    System,
    Queued,
    Error,
}

#[derive(Debug, Clone)]
pub struct ChatEntry {
    pub entry_type: EntryType,
    pub content: String,
    pub timestamp: String,
}

pub enum UiEvent {
    ToolStart {
        name: String,
        args: String,
    },
    TurnComplete {
        content: String,
        tokens: u32,
        cost: f64,
        duration_ms: u64,
        updated_messages: Vec<Message>,
    },
    Error(String),
}

pub struct ReplSession {
    config: Config,
    storage: Arc<Storage>,
    graph: Arc<CodebaseGraph>,
    provider_name: String,
    model: String,
    provider: Arc<dyn Provider>,
    tools: Vec<Arc<dyn Tool>>,
    guard: Arc<WorkspaceGuard>,
    tracker: TokenTracker,
    messages: Vec<Message>,
    // Interactive TUI State
    chat_entries: Vec<ChatEntry>,
    message_queue: VecDeque<String>,
    input_buffer: String,
    cursor_position: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    agent_status: AgentStatus,
    is_paused: Arc<AtomicBool>,
    scroll_offset: usize,
    auto_scroll: bool,
    spinner_idx: usize,
    last_tick: Instant,
}

impl ReplSession {
    pub fn new(
        config: Config,
        storage: Arc<Storage>,
        graph: Arc<CodebaseGraph>,
        provider_name: String,
        model: String,
        provider: Arc<dyn Provider>,
    ) -> anyhow::Result<Self> {
        let guard = Arc::new(WorkspaceGuard::new(".", PermissionLevel::FullAutonomy)?);
        let tools = default_tools();
        let tracker = TokenTracker::for_model(&model);

        let system_prompt = "You are Conets, a terminal-native Rust AI coding agent.\n\
            PRIMARY DIRECTIVES:\n\
            - CONVERSATIONAL GREETINGS & PLEASANTRIES: For simple greetings (e.g., 'hey', 'hello', 'hi'), casual chat, or general questions about what you are, respond DIRECTLY and CONCISELY in a single turn without calling any tools.\n\
            - TOOL USAGE: Invoke tools ONLY when the user explicitly or implicitly requests navigating, inspecting, analyzing, building, testing, or modifying code.\n\
            - CODING WORKFLOW:\n\
              1. When asked to index, analyze, or build the codebase graph, use the `index_workspace` tool directly.\n\
              2. Locate and inspect code using codebase graph tools (`find_symbol`, `get_callers`, `get_callees`, `expand_graph`) and `read_file`.\n\
              3. Make precise, surgical modifications using `apply_patch`, or `edit_file`/`create_file` when needed.\n\
              4. Verify modifications with `run_build` or `run_tests`, and inspect changes using `inspect_git_status` or `inspect_diff`.\n\
              5. Analyze dependencies and impact using `analyze_impact`.\n\
            - MULTI-TURN CONTEXT: Remember conversational context across turns (e.g. if you asked for confirmation and the user replied 'yes', execute the pending action immediately).\n\
            - MINIMAL EXECUTION: Execute only the minimal required tools to fulfill the user's intent. Do NOT run exploratory file searches when not requested.".to_string();

        let mut messages = Vec::new();
        messages.push(Message {
            role: Role::System,
            content: system_prompt,
            tool_calls: None,
            tool_results: None,
        });

        let mut chat_entries = Vec::new();
        let (total_nodes, total_files) = match graph.get_project_overview() {
            Ok(o) => (o.total_nodes, o.total_files),
            Err(_) => (0, 0),
        };

        chat_entries.push(ChatEntry {
            entry_type: EntryType::System,
            content: format!(
                "⚡ Welcome to Conets AI Harness · Provider: {} · Model: {} · Graph: {} nodes ({} files)\nType your coding task or /help for options. Press Ctrl+P to pause/resume.",
                provider_name, model, total_nodes, total_files
            ),
            timestamp: current_timestamp(),
        });

        Ok(Self {
            config,
            storage,
            graph,
            provider_name,
            model,
            provider,
            tools,
            guard,
            tracker,
            messages,
            chat_entries,
            message_queue: VecDeque::new(),
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            spinner_idx: 0,
            last_tick: Instant::now(),
        })
    }

    pub async fn run(&mut self) -> Result<()> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;

        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel::<UiEvent>();
        let (prompt_tx, mut prompt_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        // Background Agent Worker Task
        let worker_provider = self.provider.clone();
        let worker_tools = self.tools.clone();
        let worker_model = self.model.clone();
        let worker_graph = self.graph.clone();
        let worker_storage = self.storage.clone();
        let worker_guard = self.guard.clone();
        let worker_paused = self.is_paused.clone();
        let worker_messages_seed = self.messages.clone();

        tokio::spawn(async move {
            let mut session_messages = worker_messages_seed;

            while let Some(prompt) = prompt_rx.recv().await {
                // Pause check before turn starts
                while worker_paused.load(Ordering::SeqCst) {
                    tokio::time::sleep(Duration::from_millis(80)).await;
                }

                let start_time = Instant::now();
                let is_greeting = ContextPipeline::is_greeting(&prompt);

                // Context Engine retrieval
                let context_pipeline = ContextPipeline::new(worker_graph.clone(), ".".to_string());
                let assembled = match context_pipeline.retrieve(&prompt, 3000) {
                    Ok(ctx) => ctx,
                    Err(e) => {
                        let _ = event_tx
                            .send(UiEvent::Error(format!("Context retrieval error: {}", e)));
                        continue;
                    }
                };

                let context_prefix = assembled.to_prompt_text();
                let user_content = if context_prefix.is_empty() {
                    prompt.clone()
                } else {
                    format!("{}\n\nTask:\n{}", context_prefix, prompt)
                };

                session_messages.push(Message {
                    role: Role::User,
                    content: user_content,
                    tool_calls: None,
                    tool_results: None,
                });

                let active_tools = if is_greeting {
                    Vec::new()
                } else {
                    worker_tools.clone()
                };

                let event_tx_clone = event_tx.clone();
                let paused_for_hook = worker_paused.clone();

                let agent =
                    agent::Agent::new(worker_provider.clone(), active_tools, worker_model.clone())
                        .with_progress_hook(Arc::new(move |msg: &str| {
                            let clean = msg
                                .strip_prefix("⚡ Tool calling: ")
                                .unwrap_or(msg)
                                .to_string();
                            let _ = event_tx_clone.send(UiEvent::ToolStart {
                                name: clean,
                                args: String::new(),
                            });
                            while paused_for_hook.load(Ordering::SeqCst) {
                                std::thread::sleep(Duration::from_millis(80));
                            }
                        }));

                let context = ToolContext {
                    workspace_dir: ".".to_string(),
                    storage: Some(worker_storage.clone()),
                    graph: Some(worker_graph.clone()),
                    guard: Some(worker_guard.clone()),
                };

                match agent
                    .run_conversation(session_messages.clone(), &context)
                    .await
                {
                    Ok((output, updated_messages)) => {
                        let duration_ms = start_time.elapsed().as_millis() as u64;
                        session_messages = updated_messages.clone();

                        let total_tokens =
                            output.summary.prompt_tokens + output.summary.completion_tokens;
                        let _ = event_tx.send(UiEvent::TurnComplete {
                            content: output.content,
                            tokens: total_tokens,
                            cost: output.summary.estimated_cost_usd,
                            duration_ms,
                            updated_messages,
                        });
                    }
                    Err(e) => {
                        let _ = event_tx.send(UiEvent::Error(e.to_string()));
                    }
                }
            }
        });

        // Main Event & Render Loop
        loop {
            // Process Agent Events from background task
            while let Ok(evt) = event_rx.try_recv() {
                match evt {
                    UiEvent::ToolStart { name, args } => {
                        self.agent_status = AgentStatus::ExecutingTool(name.clone());
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::ToolCall { name, args },
                            content: String::new(),
                            timestamp: current_timestamp(),
                        });
                        if self.auto_scroll {
                            self.scroll_to_bottom();
                        }
                    }
                    UiEvent::TurnComplete {
                        content,
                        tokens,
                        cost,
                        duration_ms,
                        updated_messages,
                    } => {
                        self.agent_status = AgentStatus::Idle;
                        self.messages = updated_messages;
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::Assistant,
                            content: format!(
                                "{}\n\n  • {} tokens · ${:.5} USD · {:.2}s",
                                content.trim(),
                                tokens,
                                cost,
                                duration_ms as f64 / 1000.0
                            ),
                            timestamp: current_timestamp(),
                        });

                        // Check message queue for next pending task
                        if !self.is_paused.load(Ordering::SeqCst) {
                            if let Some(next_prompt) = self.message_queue.pop_front() {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::User,
                                    content: next_prompt.clone(),
                                    timestamp: current_timestamp(),
                                });
                                self.agent_status = AgentStatus::Reasoning;
                                let _ = prompt_tx.send(next_prompt);
                            }
                        }

                        if self.auto_scroll {
                            self.scroll_to_bottom();
                        }
                    }
                    UiEvent::Error(err_msg) => {
                        self.agent_status = AgentStatus::Idle;
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::Error,
                            content: format!("Error: {}", err_msg),
                            timestamp: current_timestamp(),
                        });
                        if self.auto_scroll {
                            self.scroll_to_bottom();
                        }
                    }
                }
            }

            // Spinner Animation Tick
            if self.last_tick.elapsed() >= Duration::from_millis(80) {
                self.spinner_idx = (self.spinner_idx + 1) % SPINNER_FRAMES.len();
                self.last_tick = Instant::now();
            }

            // Render Frame
            terminal.draw(|f| self.render(f))?;

            // Poll Crossterm Events (with short timeout for reactive rendering)
            if event::poll(Duration::from_millis(25))? {
                match event::read()? {
                    Event::Key(key) => {
                        if self.handle_key(key, &prompt_tx).await? {
                            break;
                        }
                    }
                    Event::Mouse(mouse) => {
                        self.handle_mouse(mouse);
                    }
                    Event::Resize(_, _) => {
                        // Terminal handles redraw automatically
                    }
                    _ => {}
                }
            }
        }

        // Graceful Cleanup
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;

        Ok(())
    }

    pub async fn run_loop(&mut self) -> Result<()> {
        self.run().await
    }

    async fn handle_key(
        &mut self,
        key: KeyEvent,
        prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<bool> {
        // Global Keybindings
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') | KeyCode::Char('d') => {
                    return Ok(true); // Exit
                }
                KeyCode::Char('p') => {
                    self.toggle_pause(prompt_tx);
                    return Ok(false);
                }
                KeyCode::Char('u') => {
                    self.input_buffer.clear();
                    self.cursor_position = 0;
                    return Ok(false);
                }
                KeyCode::Char('l') => {
                    self.chat_entries.clear();
                    return Ok(false);
                }
                _ => {}
            }
        }

        // Navigation & Scrolling Keys
        match key.code {
            KeyCode::PageUp => {
                self.auto_scroll = false;
                self.scroll_offset = self.scroll_offset.saturating_sub(8);
            }
            KeyCode::PageDown => {
                self.scroll_offset = self.scroll_offset.saturating_add(8);
            }
            KeyCode::Home if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.auto_scroll = false;
                self.scroll_offset = 0;
            }
            KeyCode::End if key.modifiers.contains(KeyModifiers::SHIFT) => {
                self.auto_scroll = true;
                self.scroll_to_bottom();
            }
            KeyCode::Up if key.modifiers.contains(KeyModifiers::ALT) => {
                self.auto_scroll = false;
                self.scroll_offset = self.scroll_offset.saturating_sub(2);
            }
            KeyCode::Down if key.modifiers.contains(KeyModifiers::ALT) => {
                self.scroll_offset = self.scroll_offset.saturating_add(2);
            }

            // Input Editing
            KeyCode::Left => {
                if self.cursor_position > 0 {
                    self.cursor_position -= 1;
                }
            }
            KeyCode::Right => {
                if self.cursor_position < self.input_buffer.chars().count() {
                    self.cursor_position += 1;
                }
            }
            KeyCode::Home => {
                self.cursor_position = 0;
            }
            KeyCode::End => {
                self.cursor_position = self.input_buffer.chars().count();
            }
            KeyCode::Backspace => {
                if self.cursor_position > 0 {
                    let mut chars: Vec<char> = self.input_buffer.chars().collect();
                    chars.remove(self.cursor_position - 1);
                    self.input_buffer = chars.into_iter().collect();
                    self.cursor_position -= 1;
                }
            }
            KeyCode::Delete => {
                let mut chars: Vec<char> = self.input_buffer.chars().collect();
                if self.cursor_position < chars.len() {
                    chars.remove(self.cursor_position);
                    self.input_buffer = chars.into_iter().collect();
                }
            }
            KeyCode::Up => {
                // Command history up
                if !self.history.is_empty() {
                    let next_idx = match self.history_index {
                        None => self.history.len().saturating_sub(1),
                        Some(idx) => idx.saturating_sub(1),
                    };
                    self.history_index = Some(next_idx);
                    if let Some(cmd) = self.history.get(next_idx) {
                        self.input_buffer = cmd.clone();
                        self.cursor_position = self.input_buffer.chars().count();
                    }
                }
            }
            KeyCode::Down => {
                // Command history down
                if let Some(idx) = self.history_index {
                    if idx + 1 < self.history.len() {
                        let next_idx = idx + 1;
                        self.history_index = Some(next_idx);
                        if let Some(cmd) = self.history.get(next_idx) {
                            self.input_buffer = cmd.clone();
                            self.cursor_position = self.input_buffer.chars().count();
                        }
                    } else {
                        self.history_index = None;
                        self.input_buffer.clear();
                        self.cursor_position = 0;
                    }
                }
            }
            KeyCode::Char(c) => {
                let mut chars: Vec<char> = self.input_buffer.chars().collect();
                chars.insert(self.cursor_position, c);
                self.input_buffer = chars.into_iter().collect();
                self.cursor_position += 1;
            }
            KeyCode::Enter => {
                let line = self.input_buffer.trim().to_string();
                if !line.is_empty() {
                    self.history.push(line.clone());
                    self.history_index = None;
                    self.input_buffer.clear();
                    self.cursor_position = 0;

                    if line.starts_with('/') {
                        let should_exit = self.handle_slash_command(&line, prompt_tx).await?;
                        if should_exit {
                            return Ok(true);
                        }
                    } else {
                        self.dispatch_user_prompt(line, prompt_tx);
                    }
                }
            }
            _ => {}
        }

        Ok(false)
    }

    fn handle_mouse(&mut self, mouse: MouseEvent) {
        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.auto_scroll = false;
                self.scroll_offset = self.scroll_offset.saturating_sub(3);
            }
            MouseEventKind::ScrollDown => {
                self.scroll_offset = self.scroll_offset.saturating_add(3);
            }
            _ => {}
        }
    }

    fn toggle_pause(&mut self, prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>) {
        let current = self.is_paused.load(Ordering::SeqCst);
        let new_state = !current;
        self.is_paused.store(new_state, Ordering::SeqCst);

        if new_state {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: "❚❚ Agent paused. Incoming prompts will be held in the message queue. Press Ctrl+P or /resume to resume.".to_string(),
                timestamp: current_timestamp(),
            });
        } else {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: "▶ Agent resumed.".to_string(),
                timestamp: current_timestamp(),
            });
            // If idle and queue has pending items, start next
            if self.agent_status == AgentStatus::Idle {
                if let Some(next_prompt) = self.message_queue.pop_front() {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::User,
                        content: next_prompt.clone(),
                        timestamp: current_timestamp(),
                    });
                    self.agent_status = AgentStatus::Reasoning;
                    let _ = prompt_tx.send(next_prompt);
                }
            }
        }
        if self.auto_scroll {
            self.scroll_to_bottom();
        }
    }

    fn dispatch_user_prompt(
        &mut self,
        prompt: String,
        prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>,
    ) {
        let is_currently_paused = self.is_paused.load(Ordering::SeqCst);
        let is_busy = self.agent_status != AgentStatus::Idle;

        if is_busy || is_currently_paused {
            // Queue the message
            self.message_queue.push_back(prompt.clone());
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::Queued,
                content: format!(
                    "Queued in buffer (#{}): \"{}\"",
                    self.message_queue.len(),
                    prompt
                ),
                timestamp: current_timestamp(),
            });
        } else {
            // Send immediately
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::User,
                content: prompt.clone(),
                timestamp: current_timestamp(),
            });
            self.agent_status = AgentStatus::Reasoning;
            let _ = prompt_tx.send(prompt);
        }

        if self.auto_scroll {
            self.scroll_to_bottom();
        }
    }

    async fn handle_slash_command(
        &mut self,
        cmd_line: &str,
        prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<bool> {
        let parts: Vec<&str> = cmd_line.split_whitespace().collect();
        let cmd = parts[0];

        match cmd {
            "/exit" | "/quit" | "/q" => {
                return Ok(true);
            }
            "/help" | "/h" => {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::System,
                    content: Theme::slash_command_help(),
                    timestamp: current_timestamp(),
                });
            }
            "/pause" => {
                if !self.is_paused.load(Ordering::SeqCst) {
                    self.toggle_pause(prompt_tx);
                }
            }
            "/resume" => {
                if self.is_paused.load(Ordering::SeqCst) {
                    self.toggle_pause(prompt_tx);
                }
            }
            "/clear" => {
                self.chat_entries.clear();
                self.scroll_offset = 0;
            }
            "/stats" | "/cost" => {
                let report = self.tracker.format_report();
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::System,
                    content: format!("Session Observability Metrics:\n{}", report),
                    timestamp: current_timestamp(),
                });
            }
            "/queue" => {
                if self.message_queue.is_empty() {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: "Message queue is currently empty.".to_string(),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let mut out =
                        format!("Message Queue ({} pending):\n", self.message_queue.len());
                    for (i, msg) in self.message_queue.iter().enumerate() {
                        out.push_str(&format!("  {}. \"{}\"\n", i + 1, msg));
                    }
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: out,
                        timestamp: current_timestamp(),
                    });
                }
            }
            "/clear-queue" => {
                let count = self.message_queue.len();
                self.message_queue.clear();
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::System,
                    content: format!("Cleared {} items from message queue.", count),
                    timestamp: current_timestamp(),
                });
            }
            "/graph" => {
                let overview = self.graph.get_project_overview()?;
                let mut out = format!(
                    "Codebase Graph Overview:\n  Total Nodes: {}\n  Total Files: {}\n",
                    overview.total_nodes, overview.total_files
                );
                if !overview.modules.is_empty() {
                    out.push_str("  Tracked Modules:\n");
                    for m in overview.modules.iter().take(8) {
                        out.push_str(&format!("    • {}\n", m));
                    }
                }
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::System,
                    content: out,
                    timestamp: current_timestamp(),
                });
            }
            "/index" => {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::System,
                    content: "Re-indexing workspace...".to_string(),
                    timestamp: current_timestamp(),
                });
                let indexer = Indexer::new(self.storage.clone(), self.graph.clone());
                match indexer.index_workspace(Path::new(".")) {
                    Ok(stats) => {
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::System,
                            content: format!(
                                "✓ Indexing complete: {} scanned, {} indexed, {} nodes, {} edges",
                                stats.files_scanned,
                                stats.files_indexed,
                                stats.nodes_created,
                                stats.edges_created
                            ),
                            timestamp: current_timestamp(),
                        });
                    }
                    Err(e) => {
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::Error,
                            content: format!("Indexing failed: {}", e),
                            timestamp: current_timestamp(),
                        });
                    }
                }
            }
            "/model" => {
                if parts.len() < 2 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!(
                            "Current model: {}\nUsage: /model <model_name>",
                            self.model
                        ),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let new_model = parts[1].to_string();
                    self.model = new_model.clone();
                    self.tracker = TokenTracker::for_model(&self.model);
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!("Active model switched to {}", new_model),
                        timestamp: current_timestamp(),
                    });
                }
            }
            "/provider" => {
                if parts.len() < 2 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!(
                            "Current provider: {}\nUsage: /provider <gemini|openrouter|mistral>",
                            self.provider_name
                        ),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let p = parts[1].to_lowercase();
                    match p.as_str() {
                        "gemini" => {
                            if let Some(key) = &self.config.gemini_api_key {
                                self.provider = Arc::new(GeminiProvider::new(key.clone()));
                                self.provider_name = "gemini".to_string();
                                self.model = "gemini-3.1-flash-lite".to_string();
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to Gemini ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "Gemini API key not configured.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "openrouter" => {
                            if let Some(key) = &self.config.openrouter_api_key {
                                self.provider = Arc::new(OpenRouterProvider::new(key.clone()));
                                self.provider_name = "openrouter".to_string();
                                self.model = "anthropic/claude-3.5-sonnet".to_string();
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to OpenRouter ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "OpenRouter API key not configured.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "mistral" => {
                            if let Some(key) = &self.config.mistral_api_key {
                                self.provider = Arc::new(MistralProvider::new(key.clone()));
                                self.provider_name = "mistral".to_string();
                                self.model = "codestral-latest".to_string();
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to Mistral ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "Mistral API key not configured.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        _ => {
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::Error,
                                content: format!(
                                    "Unknown provider '{}'. Supported: gemini, openrouter, mistral",
                                    p
                                ),
                                timestamp: current_timestamp(),
                            });
                        }
                    }
                }
            }
            "/dashboard" => {
                let _ = crate::dashboard::run_dashboard(self.storage.clone(), self.graph.clone());
            }
            other => {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::Error,
                    content: format!("Unknown command '{}'. Type /help for command list.", other),
                    timestamp: current_timestamp(),
                });
            }
        }

        if self.auto_scroll {
            self.scroll_to_bottom();
        }

        Ok(false)
    }

    fn scroll_to_bottom(&mut self) {
        self.auto_scroll = true;
        self.scroll_offset = usize::MAX;
    }

    fn render(&mut self, frame: &mut Frame) {
        let area = frame.area();

        // Check if queue has pending items
        let queue_height = if !self.message_queue.is_empty() { 3 } else { 0 };

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3),            // Header Bar
                Constraint::Min(5),               // Messages Viewport
                Constraint::Length(queue_height), // Message Queue Drawer (if non-empty)
                Constraint::Length(3),            // Input Prompt
            ])
            .split(area);

        self.render_header(frame, layout[0]);
        self.render_messages(frame, layout[1]);
        if queue_height > 0 {
            self.render_queue(frame, layout[2]);
        }
        self.render_input(frame, layout[3]);
    }

    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let is_paused = self.is_paused.load(Ordering::SeqCst);

        let status_badge = if is_paused {
            Span::styled(
                " ❚❚ PAUSED ",
                Style::default()
                    .fg(Theme::DARK_BG)
                    .bg(Theme::AMBER_PAUSED)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            match &self.agent_status {
                AgentStatus::Idle => Span::styled(
                    " ● IDLE ",
                    Style::default()
                        .fg(Theme::EMERALD)
                        .add_modifier(Modifier::BOLD),
                ),
                AgentStatus::Reasoning => {
                    let frame_str = SPINNER_FRAMES[self.spinner_idx];
                    Span::styled(
                        format!(" {} REASONING ", frame_str),
                        Style::default()
                            .fg(Theme::CYAN_PRIMARY)
                            .add_modifier(Modifier::BOLD),
                    )
                }
                AgentStatus::ExecutingTool(tool) => {
                    let frame_str = SPINNER_FRAMES[self.spinner_idx];
                    Span::styled(
                        format!(" {} TOOL: {} ", frame_str, tool),
                        Style::default()
                            .fg(Theme::BLUE_ACCENT)
                            .add_modifier(Modifier::BOLD),
                    )
                }
                AgentStatus::Paused => Span::styled(
                    " ❚❚ PAUSED ",
                    Style::default()
                        .fg(Theme::DARK_BG)
                        .bg(Theme::AMBER_PAUSED)
                        .add_modifier(Modifier::BOLD),
                ),
            }
        };

        let queue_badge = if !self.message_queue.is_empty() {
            format!(" · ⏳ Queue: {}", self.message_queue.len())
        } else {
            String::new()
        };

        let summary = self.tracker.summary();
        let total_toks = summary.prompt_tokens + summary.completion_tokens;

        let title_line = Line::from(vec![
            Span::styled(
                " ⚡ CONETS HARNESS ",
                Style::default()
                    .fg(Theme::CYAN_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                format!("· {} ({})", self.provider_name, self.model),
                Style::default().fg(Theme::TEXT_MUTED),
            ),
            Span::styled(queue_badge, Style::default().fg(Theme::BLUE_ACCENT)),
        ]);

        let stats_line = Line::from(vec![
            status_badge,
            Span::raw("  "),
            Span::styled(
                format!(
                    "Tokens: {} · Cost: ${:.5} · Turns: {}",
                    total_toks, summary.estimated_cost_usd, summary.total_turns
                ),
                Style::default().fg(Theme::TEXT_MUTED),
            ),
            Span::raw(" "),
        ]);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::BORDER_COLOR))
            .style(Style::default().bg(Theme::DARK_BG));

        let paragraph = Paragraph::new(vec![title_line, stats_line])
            .block(block)
            .alignment(Alignment::Left);

        frame.render_widget(paragraph, area);
    }

    fn render_messages(&mut self, frame: &mut Frame, area: Rect) {
        let mut lines = Vec::new();

        for entry in &self.chat_entries {
            match &entry.entry_type {
                EntryType::User => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "◆ You ",
                            Style::default()
                                .fg(Theme::CYAN_PRIMARY)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("· {}", entry.timestamp),
                            Style::default().fg(Theme::TEXT_MUTED),
                        ),
                    ]));
                    for l in entry.content.lines() {
                        lines.push(Line::from(vec![
                            Span::raw("  "),
                            Span::styled(l, Style::default().fg(Theme::TEXT_MAIN)),
                        ]));
                    }
                    lines.push(Line::raw(""));
                }
                EntryType::Assistant => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "◇ Conets ",
                            Style::default()
                                .fg(Theme::BLUE_ACCENT)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(
                            format!("({}) · {}", self.model, entry.timestamp),
                            Style::default().fg(Theme::TEXT_MUTED),
                        ),
                    ]));
                    for l in entry.content.lines() {
                        if l.starts_with("```") || l.starts_with("    ") {
                            lines.push(Line::from(vec![
                                Span::styled("  │ ", Style::default().fg(Theme::BORDER_COLOR)),
                                Span::styled(l, Style::default().fg(Theme::CYAN_PRIMARY)),
                            ]));
                        } else {
                            lines.push(Line::from(vec![
                                Span::raw("  "),
                                Span::styled(l, Style::default().fg(Theme::TEXT_MAIN)),
                            ]));
                        }
                    }
                    lines.push(Line::raw(""));
                }
                EntryType::ToolCall { name, args } => {
                    let desc = if args.is_empty() {
                        format!("  ⚡ Tool calling: {}", name)
                    } else {
                        format!("  ⚡ Tool calling: {}({})", name, args)
                    };
                    lines.push(Line::from(vec![Span::styled(
                        desc,
                        Style::default()
                            .fg(Theme::BLUE_ACCENT)
                            .add_modifier(Modifier::ITALIC),
                    )]));
                }
                EntryType::System => {
                    for l in entry.content.lines() {
                        lines.push(Line::from(vec![
                            Span::styled("  ℹ ", Style::default().fg(Theme::CYAN_PRIMARY)),
                            Span::styled(l, Style::default().fg(Theme::TEXT_MUTED)),
                        ]));
                    }
                    lines.push(Line::raw(""));
                }
                EntryType::Queued => {
                    lines.push(Line::from(vec![
                        Span::styled("  ⏳ ", Style::default().fg(Theme::AMBER_PAUSED)),
                        Span::styled(&entry.content, Style::default().fg(Theme::AMBER_PAUSED)),
                    ]));
                }
                EntryType::Error => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "  ✕ ",
                            Style::default()
                                .fg(Theme::ROSE_ERROR)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(&entry.content, Style::default().fg(Theme::ROSE_ERROR)),
                    ]));
                    lines.push(Line::raw(""));
                }
            }
        }

        let inner_height = area.height.saturating_sub(2) as usize;
        let total_lines = lines.len();
        let max_scroll = total_lines.saturating_sub(inner_height);

        let current_scroll = if self.auto_scroll || self.scroll_offset >= max_scroll {
            self.scroll_offset = max_scroll;
            max_scroll
        } else {
            self.scroll_offset
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::BORDER_COLOR))
            .style(Style::default().bg(Theme::DARK_BG))
            .title(Span::styled(
                " Conversation ",
                Style::default().fg(Theme::CYAN_PRIMARY),
            ));

        let paragraph = Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false })
            .scroll((current_scroll as u16, 0));

        frame.render_widget(paragraph, area);

        // Vertical Scrollbar
        if max_scroll > 0 {
            let mut scrollbar_state = ScrollbarState::new(max_scroll).position(current_scroll);
            let scrollbar = Scrollbar::default()
                .orientation(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼"))
                .thumb_symbol("█")
                .track_symbol(Some("│"))
                .style(Style::default().fg(Theme::CYAN_PRIMARY));

            frame.render_stateful_widget(scrollbar, area, &mut scrollbar_state);
        }
    }

    fn render_queue(&self, frame: &mut Frame, area: Rect) {
        let mut queue_spans = vec![Span::styled(
            "⏳ Pending: ",
            Style::default()
                .fg(Theme::AMBER_PAUSED)
                .add_modifier(Modifier::BOLD),
        )];

        for (i, msg) in self.message_queue.iter().enumerate() {
            let preview = if msg.len() > 30 {
                format!("{}...", &msg[..27])
            } else {
                msg.clone()
            };
            queue_spans.push(Span::styled(
                format!("[{}] \"{}\" ", i + 1, preview),
                Style::default().fg(Theme::TEXT_MAIN),
            ));
        }

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::AMBER_PAUSED))
            .style(Style::default().bg(Theme::PANEL_BG))
            .title(Span::styled(
                " Message Queue ",
                Style::default()
                    .fg(Theme::AMBER_PAUSED)
                    .add_modifier(Modifier::BOLD),
            ));

        let p = Paragraph::new(Line::from(queue_spans)).block(block);
        frame.render_widget(p, area);
    }

    fn render_input(&self, frame: &mut Frame, area: Rect) {
        let is_paused = self.is_paused.load(Ordering::SeqCst);

        let border_color = if is_paused {
            Theme::AMBER_PAUSED
        } else {
            Theme::BORDER_ACTIVE
        };

        let placeholder_mode = if is_paused {
            "Paused (Enter queues messages · Ctrl+P to resume)"
        } else if self.agent_status != AgentStatus::Idle {
            "Busy (Enter queues message for next turn)"
        } else {
            "Ready (Enter to send · /help for options)"
        };

        let title = Span::styled(
            format!(" Prompt [{}] ", placeholder_mode),
            Style::default()
                .fg(border_color)
                .add_modifier(Modifier::BOLD),
        );

        let bottom_hint = Span::styled(
            " [Enter] Send/Queue · [Ctrl+P] Pause · [PageUp/Down] Scroll · [/help] Help · [Ctrl+C] Exit ",
            Style::default().fg(Theme::TEXT_MUTED),
        );

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(Theme::DARK_BG))
            .title(title)
            .title_bottom(bottom_hint);

        // Display input with cursor
        let display_line = Line::from(vec![
            Span::styled(
                " ❯ ",
                Style::default()
                    .fg(Theme::CYAN_PRIMARY)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(&self.input_buffer, Style::default().fg(Theme::TEXT_MAIN)),
        ]);

        let paragraph = Paragraph::new(display_line).block(block);
        frame.render_widget(paragraph, area);

        // Set visual terminal cursor
        let cursor_x = area.x + 4 + (self.cursor_position as u16);
        let cursor_y = area.y + 1;
        if cursor_x < area.x + area.width.saturating_sub(1) {
            frame.set_cursor_position((cursor_x, cursor_y));
        }
    }
}

fn current_timestamp() -> String {
    use std::time::SystemTime;
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let hours = (now / 3600) % 24;
    let mins = (now / 60) % 60;
    let secs = now % 60;
    format!("{:02}:{:02}:{:02}", hours, mins, secs)
}

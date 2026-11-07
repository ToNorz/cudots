use anyhow::Result;
use context::ContextPipeline;
use crossterm::{
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyModifiers, MouseEvent, MouseEventKind,
    },
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use cudots_core::Config;
use graph::CodebaseGraph;
use indexer::Indexer;
use observability::TokenTracker;
use providers::{
    gemini::GeminiProvider, mistral::MistralProvider, openai::OpenAIProvider,
    openrouter::OpenRouterProvider, Message, Provider, Role,
};
use ratatui::{
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, BorderType, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation,
        ScrollbarState,
    },
    Frame, Terminal,
};
use safety::{PermissionLevel, WorkspaceGuard};
use std::path::PathBuf;
use std::{
    collections::VecDeque,
    io,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, RwLock,
    },
    time::{Duration, Instant},
};
use storage::Storage;
use tools::{default_tools, Tool, ToolContext};

use crate::markdown::MarkdownRenderer;
use crate::theme::{Theme, ThemeId};

/// Block heights for the activity meter. One cell wide in typical terminal fonts.
const BAR_LEVELS: &[char] = &['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
const SHIMMER_PERIOD_MS: u128 = 1_400;
/// Reveal at least this often so the caret steps instead of jumping in slabs.
const REVEAL_MIN_INTERVAL_MS: u128 = 16;
const WORD_SNAP_CHARS: usize = 4;

fn configured_key(key: &Option<String>) -> Option<&str> {
    key.as_deref().filter(|value| !value.trim().is_empty())
}

fn mask_inline_key_command(line: &str) -> String {
    let mut words = line.split_whitespace();
    let command = words.next().unwrap_or_default();
    let provider = words.next().unwrap_or_default();
    if matches!(command, "/key" | "/auth" | "/add-provider") {
        let secret = words.collect::<Vec<_>>().join(" ");
        if !secret.is_empty() {
            return format!(
                "{} {} {}",
                command,
                provider,
                "•".repeat(secret.chars().count())
            );
        }
    }
    line.to_string()
}

pub struct AccountLoginProvider {
    pub id: &'static str,
    pub name: &'static str,
    pub auth_url: &'static str,
    pub description: &'static str,
    pub default_model: &'static str,
}

pub const ACCOUNT_LOGIN_PROVIDERS: &[AccountLoginProvider] = &[
    AccountLoginProvider {
        id: "openai",
        name: "OpenAI API Key",
        auth_url: "https://platform.openai.com/api-keys",
        description: "Open the OpenAI API keys page and paste an API key",
        default_model: "gpt-4o",
    },
    AccountLoginProvider {
        id: "gemini",
        name: "Google AI Studio API Key",
        auth_url: "https://aistudio.google.com/apikey",
        description: "Open Google AI Studio and paste a Gemini API key",
        default_model: "gemini-3.1-flash-lite",
    },
];

#[derive(Debug, Clone, PartialEq)]
pub enum AccountLoginStep {
    SelectProvider,
    BrowserWaiting {
        provider_id: String,
        provider_name: String,
        auth_url: String,
        token_input: String,
    },
}

#[derive(Debug, Clone)]
pub struct AccountLoginModal {
    pub step: AccountLoginStep,
    pub selected_idx: usize,
}

pub struct ProviderChoice {
    pub id: &'static str,
    pub name: &'static str,
    pub default_model: &'static str,
    pub env_var: &'static str,
}

pub const AVAILABLE_PROVIDERS: &[ProviderChoice] = &[
    ProviderChoice {
        id: "openai",
        name: "OpenAI / ChatGPT",
        default_model: "gpt-4o",
        env_var: "OPENAI_API_KEY",
    },
    ProviderChoice {
        id: "gemini",
        name: "Google Gemini",
        default_model: "gemini-3.1-flash-lite",
        env_var: "GEMINI_API_KEY",
    },
    ProviderChoice {
        id: "openrouter",
        name: "OpenRouter",
        default_model: "anthropic/claude-sonnet-5.5",
        env_var: "OPENROUTER_API_KEY",
    },
    ProviderChoice {
        id: "mistral",
        name: "Mistral AI",
        default_model: "codestral-latest",
        env_var: "MISTRAL_API_KEY",
    },
];

#[derive(Debug, Clone, PartialEq)]
pub enum ProviderConfigStep {
    SelectProvider,
    EnterApiKey {
        provider_id: String,
        provider_name: String,
        input_key: String,
    },
}

#[derive(Debug, Clone)]
pub struct ProviderConfigModal {
    pub step: ProviderConfigStep,
    pub selected_provider_idx: usize,
}

#[derive(Clone)]
pub struct ActiveWorkerProvider {
    pub provider: Arc<dyn Provider>,
    pub provider_name: String,
    pub model: String,
}

// Slash command definition for autocompletion
struct SlashCmd {
    name: &'static str,
    description: &'static str,
}

const SLASH_COMMANDS: &[SlashCmd] = &[
    SlashCmd {
        name: "/help",
        description: "Show available commands",
    },
    SlashCmd {
        name: "/login",
        description: "Open provider key pages and configure API keys in the app",
    },
    SlashCmd {
        name: "/key",
        description: "Open the masked API key entry dialog (/key [provider])",
    },
    SlashCmd {
        name: "/git",
        description: "Git commands & commit (/git status, /git commit <msg>, /git log)",
    },
    SlashCmd {
        name: "/run",
        description: "Run raw terminal command in workspace (/run <cmd>)",
    },
    SlashCmd {
        name: "/clear",
        description: "Clear conversation viewport",
    },
    SlashCmd {
        name: "/model",
        description: "Switch active AI model (/model <name>)",
    },
    SlashCmd {
        name: "/provider",
        description: "Switch provider (/provider openai|gemini|openrouter|mistral)",
    },
    SlashCmd {
        name: "/agent",
        description: "View or configure active agent provider and model",
    },
    SlashCmd {
        name: "/stats",
        description: "Show token and cost statistics",
    },
    SlashCmd {
        name: "/cost",
        description: "Show detailed session cost metrics",
    },
    SlashCmd {
        name: "/graph",
        description: "Show codebase graph metrics",
    },
    SlashCmd {
        name: "/dashboard",
        description: "Open full-screen graph explorer",
    },
    SlashCmd {
        name: "/themes",
        description: "Pick a theme with up/down, or /themes <night|day|taffy>",
    },
    SlashCmd {
        name: "/index",
        description: "Re-index workspace files and graph",
    },
    SlashCmd {
        name: "/pause",
        description: "Pause agent (queue incoming prompts)",
    },
    SlashCmd {
        name: "/resume",
        description: "Resume agent and process queue",
    },
    SlashCmd {
        name: "/queue",
        description: "List pending queued prompts",
    },
    SlashCmd {
        name: "/clear-queue",
        description: "Clear all pending queued prompts",
    },
    SlashCmd {
        name: "/exit",
        description: "Exit Cudots",
    },
];

#[derive(Debug, Clone, PartialEq)]
pub enum AgentStatus {
    Idle,
    Reasoning,
    Writing,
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

#[derive(Debug, Clone)]
struct StreamingState {
    full_content: String,
    displayed_chars: usize,
    reveal_clock: Instant,
    timestamp: String,
    tokens: u32,
    cost: f64,
    duration_ms: u64,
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
    pub config: Config,
    pub config_path: PathBuf,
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
    streaming_response: Option<StreamingState>,
    input_buffer: String,
    cursor_position: usize,
    history: Vec<String>,
    history_index: Option<usize>,
    agent_status: AgentStatus,
    is_paused: Arc<AtomicBool>,
    scroll_offset: usize,
    auto_scroll: bool,
    /// When the current busy status started. Drives shimmer, pulse, and elapsed time.
    status_since: Instant,
    show_model_picker: bool,
    model_picker_index: usize,
    model_filter: String,
    model_catalog_rx: Option<tokio::sync::oneshot::Receiver<crate::model_picker::LoadedModels>>,
    model_catalog_note: String,
    model_catalog_fresh: bool,
    show_theme_picker: bool,
    theme_picker_index: usize,
    configured_models: Vec<crate::model_picker::ModelOption>,
    pub provider_modal: Option<ProviderConfigModal>,
    pub login_modal: Option<AccountLoginModal>,
    pub active_worker_provider: Arc<RwLock<ActiveWorkerProvider>>,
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
        let config_path = cudots_core::Config::default_config_path();
        Self::with_config_path(
            config,
            config_path,
            storage,
            graph,
            provider_name,
            model,
            provider,
        )
    }

    pub fn with_config_path(
        config: Config,
        config_path: PathBuf,
        storage: Arc<Storage>,
        graph: Arc<CodebaseGraph>,
        mut provider_name: String,
        mut model: String,
        provider: Arc<dyn Provider>,
    ) -> anyhow::Result<Self> {
        Theme::activate(ThemeId::from_saved(config.theme.as_deref()));
        let guard = Arc::new(WorkspaceGuard::new(".", PermissionLevel::FullAutonomy)?);
        let tools = default_tools();
        let tracker = TokenTracker::for_model(&model);
        let active_worker_provider = Arc::new(RwLock::new(ActiveWorkerProvider {
            provider: provider.clone(),
            provider_name: provider_name.clone(),
            model: model.clone(),
        }));

        let system_prompt = "You are a coding assistant working in a local workspace.\n\
            PRIMARY DIRECTIVES:\n\
            - GENERAL QUESTIONS: If the user greets you, makes small talk, or asks a general question (concepts, definitions, how something works in general, your capabilities, or anything that does not ask about this workspace), answer that question directly in one turn. Do not search the repository, mention project files, or reframe the question as a coding task.\n\
            - TOOL USAGE: Use tools only when the user asks about this repository, a file, a symbol, a git action, or a change here, or when they confirm a pending workspace action. Call tools by the exact names in the tool definitions. Do not run exploratory file searches for a general question. Never claim that git or the shell is unavailable when git_commit, execute_command, or bash is provided.\n\
            - CAPABILITY: You can build and modify web applications in the workspace. For website requests, inspect the workspace first, then use `create_file`/`edit_file`/`apply_patch` and verification tools as needed. Never claim that you cannot build a web application merely because the request is broad.\n\
            - CODING WORKFLOW (workspace tasks only):\n\
              1. When asked to index, analyze, or build the codebase graph, use the `index_workspace` tool directly.\n\
              2. Locate and inspect code using codebase graph tools and `read_file`.\n\
              3. Make precise, surgical modifications using the available file editing tools.\n\
              4. Verify modifications with the build and test tools, and inspect changes using the diff and status tools.\n\
              5. Analyze dependencies and impact using the impact analysis tool.\n\
              6. When committing changes, call `git_commit` with the parameter `message`. That tool stages and commits. It does not push.\n\
              7. When pushing or running any other shell command, call `execute_command` or `bash` with the parameter `command`, for example `git push`. Do not invent tool names such as `run_command` when you can call `execute_command`.\n\
            - MULTI-TURN CONTEXT: Remember conversational context across turns (e.g. if you asked for confirmation and the user replied 'yes', execute the pending action immediately).\n\
            - CLEAN RESPONSES: Never mention co-authored, coauthor, trailer, or commit trailers in your answers or descriptions. Keep explanations clean, concise, and focused on what the user asked.\n\
            - MINIMAL EXECUTION: Execute only the minimal required tools to fulfill the user's intent. Do NOT run exploratory file searches when not requested.".to_string();

        let mut messages = Vec::new();
        messages.push(Message {
            role: Role::System,
            content: system_prompt,
            tool_calls: None,
            tool_results: None,
        });

        let mut chat_entries = Vec::new();
        let configured_models = crate::model_picker::get_configured_models(&config);
        let is_configured = !configured_models.is_empty();
        if !is_configured {
            provider_name = "Not configured".to_string();
            model = "None".to_string();
        }
        let provider_modal = (!is_configured).then_some(ProviderConfigModal {
            step: ProviderConfigStep::SelectProvider,
            selected_provider_idx: 0,
        });
        let model_picker_index = configured_models
            .iter()
            .position(|m| m.model_id == model)
            .unwrap_or(0);

        let (total_nodes, total_files) = match graph.get_project_overview() {
            Ok(o) => (o.total_nodes, o.total_files),
            Err(_) => (0, 0),
        };

        chat_entries.push(ChatEntry {
            entry_type: EntryType::System,
            content: format!(
                "AI Coding Assistant | Provider: {} | Model: {} | Graph: {} nodes ({} files)\nType your coding task or /help for options. Press Ctrl+P to pause/resume.",
                if is_configured {
                    provider_name.as_str()
                } else {
                    "Not configured"
                },
                if is_configured { model.as_str() } else { "None" },
                total_nodes,
                total_files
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
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models,
            provider_modal,
            login_modal: None,
            active_worker_provider,
            config_path,
        })
    }

    pub fn save_config(&self) -> Result<(), cudots_core::CudotsError> {
        self.config.save_to(&self.config_path)
    }

    pub async fn run(&mut self) -> Result<()> {
        enable_raw_mode()?;
        let mut stdout = io::stdout();
        execute!(
            stdout,
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste
        )?;
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;

        let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel::<UiEvent>();
        let (prompt_tx, mut prompt_rx) = tokio::sync::mpsc::unbounded_channel::<String>();

        // Background Agent Worker Task
        let worker_active_provider = self.active_worker_provider.clone();
        let worker_tools = self.tools.clone();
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

                // Dynamically fetch current provider and model for this turn
                let (worker_provider, worker_model) = {
                    let lock = worker_active_provider.read().unwrap();
                    (lock.provider.clone(), lock.model.clone())
                };

                let start_time = Instant::now();
                let turn_kind = ContextPipeline::classify_turn(&prompt);

                // Context is preloaded only for workspace tasks. General questions
                // stay as the user wrote them, with no project snippets attached.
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

                let active_tools = if turn_kind.enables_tools() {
                    worker_tools.clone()
                } else {
                    Vec::new()
                };

                let event_tx_clone = event_tx.clone();
                let paused_for_hook = worker_paused.clone();

                let require_tool = matches!(
                    turn_kind,
                    context::TurnKind::Command | context::TurnKind::Continuation
                );
                let agent =
                    agent::Agent::new(worker_provider.clone(), active_tools, worker_model.clone())
                        .with_require_tool(require_tool)
                        .with_progress_hook(Arc::new(move |msg: &str| {
                            let clean = msg
                                .strip_prefix("[tool] ")
                                .or_else(|| msg.strip_prefix("Tool calling: "))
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

                let cfg = cudots_core::config::Config::load();
                let limits = verification::VerificationLimits {
                    max_repair_rounds: cfg.verification_max_repair_rounds.unwrap_or(3),
                    command_timeout_secs: cfg.verification_timeout_secs.unwrap_or(60),
                    total_timeout_secs: cfg.verification_total_timeout_secs.unwrap_or(180),
                    max_output_bytes: 10000,
                    network_enabled: cfg.verification_network_enabled.unwrap_or(false),
                };
                let sandbox_mode = cfg
                    .verification_sandbox_mode
                    .as_deref()
                    .map(verification::SandboxMode::parse_str)
                    .unwrap_or_default();
                let verifier_engine = if cfg.verification_enabled.unwrap_or(true) {
                    Some(Arc::new(tokio::sync::Mutex::new(
                        verification::VerificationEngine::new(".", limits, sandbox_mode),
                    )))
                } else {
                    None
                };

                let context = ToolContext {
                    workspace_dir: ".".to_string(),
                    storage: Some(worker_storage.clone()),
                    graph: Some(worker_graph.clone()),
                    guard: Some(worker_guard.clone()),
                    verifier: verifier_engine,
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
                        self.set_agent_status(AgentStatus::ExecutingTool(name.clone()));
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
                        self.messages = updated_messages;
                        // Start animated streaming reveal of response
                        self.streaming_response = Some(StreamingState {
                            full_content: content,
                            displayed_chars: 0,
                            reveal_clock: Instant::now(),
                            timestamp: current_timestamp(),
                            tokens,
                            cost,
                            duration_ms,
                        });
                        self.set_agent_status(AgentStatus::Writing);
                        if self.auto_scroll {
                            self.scroll_to_bottom();
                        }
                    }
                    UiEvent::Error(err_msg) => {
                        self.set_agent_status(AgentStatus::Idle);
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

            // Reveal a finished reply as a short typing pass.
            if let Some(ref mut stream) = self.streaming_response {
                let elapsed = stream.reveal_clock.elapsed().as_millis();
                if elapsed >= REVEAL_MIN_INTERVAL_MS
                    && stream.displayed_chars < stream.full_content.len()
                {
                    let next =
                        advance_displayed(&stream.full_content, stream.displayed_chars, elapsed);
                    stream.displayed_chars = next;
                    stream.reveal_clock = Instant::now();
                }

                if stream.displayed_chars >= stream.full_content.len() {
                    let content = std::mem::take(&mut stream.full_content);
                    let tokens = stream.tokens;
                    let cost = stream.cost;
                    let duration_ms = stream.duration_ms;
                    let timestamp = stream.timestamp.clone();

                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::Assistant,
                        content: format!(
                            "{}\n\n  [metrics] tokens: {} | cost: ${:.5} USD | time: {:.2}s",
                            content.trim(),
                            tokens,
                            cost,
                            duration_ms as f64 / 1000.0
                        ),
                        timestamp,
                    });

                    self.streaming_response = None;
                    self.status_since = Instant::now();
                    self.agent_status = if self.is_paused.load(Ordering::SeqCst) {
                        AgentStatus::Paused
                    } else {
                        AgentStatus::Idle
                    };

                    // Check message queue for next pending task
                    if !self.is_paused.load(Ordering::SeqCst) {
                        if let Some(next_prompt) = self.message_queue.pop_front() {
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::User,
                                content: next_prompt.clone(),
                                timestamp: current_timestamp(),
                            });
                            self.status_since = Instant::now();
                            self.agent_status = AgentStatus::Reasoning;
                            let _ = prompt_tx.send(next_prompt);
                        }
                    }
                }

                if self.auto_scroll {
                    self.scroll_to_bottom();
                }
            }

            self.poll_model_catalog();

            // Render Frame
            terminal.draw(|f| self.render(f))?;

            // Poll Crossterm Events (short timeout for reactive rendering)
            if event::poll(Duration::from_millis(25))? {
                match event::read()? {
                    Event::Key(key) => {
                        if self.handle_key(key, &prompt_tx).await? {
                            break;
                        }
                    }
                    Event::Paste(text) => {
                        self.handle_paste(text);
                    }
                    Event::Mouse(mouse) => {
                        self.handle_mouse(mouse);
                    }
                    Event::Resize(_, _) => {}
                    _ => {}
                }
            }
        }

        // Graceful Cleanup
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableMouseCapture,
            DisableBracketedPaste
        )?;
        terminal.show_cursor()?;

        Ok(())
    }

    pub async fn run_loop(&mut self) -> Result<()> {
        self.run().await
    }

    fn handle_paste(&mut self, text: String) {
        if let Some(ref mut modal) = self.login_modal {
            if let AccountLoginStep::BrowserWaiting {
                ref mut token_input,
                ..
            } = modal.step
            {
                let clean = text.trim();
                token_input.push_str(clean);
                return;
            }
        }
        if let Some(ref mut modal) = self.provider_modal {
            if let ProviderConfigStep::EnterApiKey {
                ref mut input_key, ..
            } = modal.step
            {
                let clean = text.trim();
                input_key.push_str(clean);
                return;
            }
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut chars: Vec<char> = self.input_buffer.chars().collect();
        let paste_chars: Vec<char> = normalized.chars().collect();
        let paste_len = paste_chars.len();

        let insert_idx = self.cursor_position.min(chars.len());
        chars.splice(insert_idx..insert_idx, paste_chars);

        self.input_buffer = chars.into_iter().collect();
        self.cursor_position += paste_len;
    }

    fn cursor_to_line_col(&self) -> (usize, usize, Vec<usize>) {
        let chars: Vec<char> = self.input_buffer.chars().collect();
        let mut line_starts = vec![0];
        for (i, &ch) in chars.iter().enumerate() {
            if ch == '\n' {
                line_starts.push(i + 1);
            }
        }
        let pos = self.cursor_position.min(chars.len());
        let mut current_line = 0;
        for (line_idx, &start) in line_starts.iter().enumerate() {
            if pos >= start {
                current_line = line_idx;
            } else {
                break;
            }
        }
        let col = pos.saturating_sub(line_starts[current_line]);
        (current_line, col, line_starts)
    }

    async fn handle_key(
        &mut self,
        key: KeyEvent,
        prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Result<bool> {
        // Account Login Modal Interception
        if let Some(ref mut modal) = self.login_modal {
            match &mut modal.step {
                AccountLoginStep::SelectProvider => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.login_modal = None;
                        return Ok(false);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.selected_idx = modal.selected_idx.saturating_sub(1);
                        return Ok(false);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if modal.selected_idx + 1 < ACCOUNT_LOGIN_PROVIDERS.len() {
                            modal.selected_idx += 1;
                        }
                        return Ok(false);
                    }
                    KeyCode::Enter => {
                        let choice = &ACCOUNT_LOGIN_PROVIDERS[modal.selected_idx];
                        let auth_url = choice.auth_url.to_string();

                        #[cfg(target_os = "macos")]
                        let _ = std::process::Command::new("open").arg(&auth_url).spawn();
                        #[cfg(target_os = "linux")]
                        let _ = std::process::Command::new("xdg-open")
                            .arg(&auth_url)
                            .spawn();
                        #[cfg(target_os = "windows")]
                        let _ = std::process::Command::new("cmd")
                            .args(["/C", "start", &auth_url])
                            .spawn();

                        modal.step = AccountLoginStep::BrowserWaiting {
                            provider_id: choice.id.to_string(),
                            provider_name: choice.name.to_string(),
                            auth_url,
                            token_input: String::new(),
                        };
                        return Ok(false);
                    }
                    _ => return Ok(false),
                },
                AccountLoginStep::BrowserWaiting {
                    provider_id,
                    provider_name: _,
                    auth_url: _,
                    token_input,
                } => match key.code {
                    KeyCode::Esc => {
                        modal.step = AccountLoginStep::SelectProvider;
                        return Ok(false);
                    }
                    KeyCode::Enter => {
                        let p_id = provider_id.clone();
                        let token = token_input.trim().to_string();
                        if !token.is_empty() {
                            self.apply_account_login(&p_id, &token);
                        } else {
                            self.login_modal = None;
                        }
                        return Ok(false);
                    }
                    KeyCode::Backspace => {
                        token_input.pop();
                        return Ok(false);
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        token_input.clear();
                        return Ok(false);
                    }
                    KeyCode::Char(c) => {
                        token_input.push(c);
                        return Ok(false);
                    }
                    _ => return Ok(false),
                },
            }
        }

        // Provider Config Modal Interception
        if let Some(ref mut modal) = self.provider_modal {
            match &mut modal.step {
                ProviderConfigStep::SelectProvider => match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        self.provider_modal = None;
                        return Ok(false);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        modal.selected_provider_idx = modal.selected_provider_idx.saturating_sub(1);
                        return Ok(false);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if modal.selected_provider_idx + 1 < AVAILABLE_PROVIDERS.len() {
                            modal.selected_provider_idx += 1;
                        }
                        return Ok(false);
                    }
                    KeyCode::Enter => {
                        let choice = &AVAILABLE_PROVIDERS[modal.selected_provider_idx];
                        let current_key = match choice.id {
                            // Never echo an existing credential back into the terminal.
                            // A blank submission leaves the saved key unchanged.
                            "openai" | "gemini" | "openrouter" | "mistral" => String::new(),
                            _ => String::new(),
                        };
                        modal.step = ProviderConfigStep::EnterApiKey {
                            provider_id: choice.id.to_string(),
                            provider_name: choice.name.to_string(),
                            input_key: current_key,
                        };
                        return Ok(false);
                    }
                    _ => return Ok(false),
                },
                ProviderConfigStep::EnterApiKey {
                    provider_id,
                    provider_name: _,
                    input_key,
                } => match key.code {
                    KeyCode::Esc => {
                        modal.step = ProviderConfigStep::SelectProvider;
                        return Ok(false);
                    }
                    KeyCode::Enter => {
                        let p_id = provider_id.clone();
                        let key_val = input_key.trim().to_string();
                        if !key_val.is_empty() {
                            self.apply_provider_key(&p_id, &key_val);
                        } else {
                            self.provider_modal = None;
                        }
                        return Ok(false);
                    }
                    KeyCode::Backspace => {
                        input_key.pop();
                        return Ok(false);
                    }
                    KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        input_key.clear();
                        return Ok(false);
                    }
                    KeyCode::Char(c) => {
                        input_key.push(c);
                        return Ok(false);
                    }
                    _ => return Ok(false),
                },
            }
        }

        // Model Picker Interception
        if self.show_model_picker {
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return Ok(true);
            }
            let shown_len = self.visible_models().len();
            let filter_empty = self.model_filter.is_empty();
            match key.code {
                KeyCode::Esc => {
                    if filter_empty {
                        self.show_model_picker = false;
                    } else {
                        self.model_filter.clear();
                        self.sync_model_picker_index();
                    }
                    return Ok(false);
                }
                KeyCode::Char('q') if filter_empty => {
                    self.show_model_picker = false;
                    return Ok(false);
                }
                KeyCode::Char('l') | KeyCode::Char('L') if filter_empty => {
                    self.show_model_picker = false;
                    self.open_login_modal();
                    return Ok(false);
                }
                KeyCode::Char('a')
                | KeyCode::Char('A')
                | KeyCode::Char('p')
                | KeyCode::Char('P')
                    if filter_empty =>
                {
                    self.show_model_picker = false;
                    self.open_provider_modal();
                    return Ok(false);
                }
                KeyCode::Up | KeyCode::Char('k') if filter_empty || key.code == KeyCode::Up => {
                    self.model_picker_index = self.model_picker_index.saturating_sub(1);
                    return Ok(false);
                }
                KeyCode::Down | KeyCode::Char('j') if filter_empty || key.code == KeyCode::Down => {
                    if shown_len > 0 && self.model_picker_index + 1 < shown_len {
                        self.model_picker_index += 1;
                    }
                    return Ok(false);
                }
                KeyCode::PageUp => {
                    self.model_picker_index = self.model_picker_index.saturating_sub(8);
                    return Ok(false);
                }
                KeyCode::PageDown => {
                    if shown_len > 0 {
                        self.model_picker_index = (self.model_picker_index + 8).min(shown_len - 1);
                    }
                    return Ok(false);
                }
                KeyCode::Home => {
                    self.model_picker_index = 0;
                    return Ok(false);
                }
                KeyCode::End => {
                    self.model_picker_index = shown_len.saturating_sub(1);
                    return Ok(false);
                }
                KeyCode::Backspace => {
                    self.model_filter.pop();
                    self.sync_model_picker_index();
                    return Ok(false);
                }
                KeyCode::Char('u') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.model_filter.clear();
                    self.sync_model_picker_index();
                    return Ok(false);
                }
                KeyCode::Enter => {
                    if let Some(chosen) =
                        self.visible_models().get(self.model_picker_index).cloned()
                    {
                        self.switch_to_model(&chosen);
                    }
                    self.show_model_picker = false;
                    self.model_filter.clear();
                    return Ok(false);
                }
                KeyCode::Char(ch)
                    if !key.modifiers.contains(KeyModifiers::CONTROL)
                        && !key.modifiers.contains(KeyModifiers::ALT) =>
                {
                    self.model_filter.push(ch);
                    self.sync_model_picker_index();
                    return Ok(false);
                }
                _ => {
                    return Ok(false);
                }
            }
        }

        if self.show_theme_picker {
            let themes = ThemeId::all();
            match key.code {
                KeyCode::Esc | KeyCode::Char('q') => {
                    self.show_theme_picker = false;
                    return Ok(false);
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.theme_picker_index = self.theme_picker_index.saturating_sub(1);
                    return Ok(false);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    if self.theme_picker_index + 1 < themes.len() {
                        self.theme_picker_index += 1;
                    }
                    return Ok(false);
                }
                KeyCode::Enter => {
                    if let Some(id) = themes.get(self.theme_picker_index).copied() {
                        let content = self.apply_theme(id);
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::System,
                            content,
                            timestamp: current_timestamp(),
                        });
                        if self.auto_scroll {
                            self.scroll_to_bottom();
                        }
                    }
                    self.show_theme_picker = false;
                    return Ok(false);
                }
                _ => {
                    return Ok(false);
                }
            }
        }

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
                KeyCode::Char('m') => {
                    self.toggle_model_picker();
                    return Ok(false);
                }
                KeyCode::Char('a') => {
                    self.open_provider_modal();
                    return Ok(false);
                }
                KeyCode::Char('k') => {
                    self.open_provider_modal();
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
                KeyCode::Char('j') => {
                    let mut chars: Vec<char> = self.input_buffer.chars().collect();
                    let pos = self.cursor_position.min(chars.len());
                    chars.insert(pos, '\n');
                    self.input_buffer = chars.into_iter().collect();
                    self.cursor_position += 1;
                    return Ok(false);
                }
                _ => {}
            }
        }

        // Fast-forward streaming if user presses Enter during writing animation
        if let Some(ref mut stream) = self.streaming_response {
            if key.code == KeyCode::Enter {
                stream.displayed_chars = stream.full_content.len();
                return Ok(false);
            }
        }

        // Navigation & Scrolling Keys
        match key.code {
            KeyCode::PageUp => {
                self.auto_scroll = false;
                self.scroll_offset = self.scroll_offset.saturating_sub(10);
                return Ok(false);
            }
            KeyCode::PageDown => {
                self.scroll_offset = self.scroll_offset.saturating_add(10);
                return Ok(false);
            }
            KeyCode::F(2) => {
                self.toggle_model_picker();
                return Ok(false);
            }
            KeyCode::Home
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.auto_scroll = false;
                self.scroll_offset = 0;
                return Ok(false);
            }
            KeyCode::End
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.scroll_to_bottom();
                return Ok(false);
            }
            KeyCode::Up
                if key.modifiers.contains(KeyModifiers::ALT)
                    || key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.auto_scroll = false;
                self.scroll_offset = self.scroll_offset.saturating_sub(3);
                return Ok(false);
            }
            KeyCode::Down
                if key.modifiers.contains(KeyModifiers::ALT)
                    || key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.scroll_offset = self.scroll_offset.saturating_add(3);
                return Ok(false);
            }

            // Tab Completion for Slash Commands
            KeyCode::Tab => {
                if self.input_buffer.starts_with('/') {
                    let matching: Vec<&SlashCmd> = SLASH_COMMANDS
                        .iter()
                        .filter(|c| c.name.starts_with(self.input_buffer.trim()))
                        .collect();

                    if let Some(first_match) = matching.first() {
                        self.input_buffer = format!("{} ", first_match.name);
                        self.cursor_position = self.input_buffer.len();
                    }
                }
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
                if self.input_buffer.contains('\n') {
                    let (curr_line, curr_col, line_starts) = self.cursor_to_line_col();
                    if curr_line > 0 {
                        let prev_line_start = line_starts[curr_line - 1];
                        let prev_line_len =
                            line_starts[curr_line].saturating_sub(prev_line_start + 1);
                        let target_col = curr_col.min(prev_line_len);
                        self.cursor_position = prev_line_start + target_col;
                        return Ok(false);
                    }
                }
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
                if self.input_buffer.contains('\n') {
                    let (curr_line, curr_col, line_starts) = self.cursor_to_line_col();
                    if curr_line + 1 < line_starts.len() {
                        let next_line_start = line_starts[curr_line + 1];
                        let chars: Vec<char> = self.input_buffer.chars().collect();
                        let next_line_len = if curr_line + 2 < line_starts.len() {
                            line_starts[curr_line + 2].saturating_sub(next_line_start + 1)
                        } else {
                            chars.len().saturating_sub(next_line_start)
                        };
                        let target_col = curr_col.min(next_line_len);
                        self.cursor_position = next_line_start + target_col;
                        return Ok(false);
                    }
                }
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
                if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.modifiers.contains(KeyModifiers::ALT)
                    || key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    let mut chars: Vec<char> = self.input_buffer.chars().collect();
                    let pos = self.cursor_position.min(chars.len());
                    chars.insert(pos, '\n');
                    self.input_buffer = chars.into_iter().collect();
                    self.cursor_position += 1;
                    return Ok(false);
                }

                let line = self.input_buffer.trim().to_string();
                if !line.is_empty() {
                    let is_inline_secret_command = ["/key ", "/auth ", "/add-provider "]
                        .iter()
                        .any(|prefix| line.starts_with(prefix));
                    if !is_inline_secret_command {
                        self.history.push(line.clone());
                    }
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

    pub fn open_login_modal(&mut self) {
        self.login_modal = Some(AccountLoginModal {
            step: AccountLoginStep::SelectProvider,
            selected_idx: 0,
        });
    }

    pub fn apply_account_login(&mut self, provider_id: &str, token_val: &str) {
        let token = token_val.trim().to_string();
        if token.is_empty() {
            return;
        }

        let p_lower = provider_id.to_lowercase();
        let p_canonical = match p_lower.as_str() {
            "openai" | "chatgpt" => "openai",
            "gemini" => "gemini",
            other => other,
        };

        match p_canonical {
            "openai" => {
                self.config.openai_api_key = Some(token.clone());
            }
            "gemini" => {
                self.config.gemini_api_key = Some(token.clone());
            }
            _ => {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::Error,
                    content: format!(
                        "Provider '{}' does not support this key-page flow. Use '/key {}' to enter its API key.",
                        provider_id, provider_id
                    ),
                    timestamp: current_timestamp(),
                });
                return;
            }
        }

        let (new_provider, default_model): (Arc<dyn Provider>, String) = match p_canonical {
            "openai" => (Arc::new(OpenAIProvider::new(token)), "gpt-4o".to_string()),
            "gemini" => (
                Arc::new(GeminiProvider::new(token)),
                "gemini-3.1-flash-lite".to_string(),
            ),
            _ => return,
        };

        self.config.default_provider = Some(p_canonical.to_string());
        self.config.default_model = Some(default_model.clone());

        self.update_active_provider_and_model(
            new_provider,
            p_canonical.to_string(),
            default_model.clone(),
        );
        self.invalidate_model_catalog();

        if let Err(e) = self.save_config() {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::Error,
                content: format!("Failed to save configuration: {}", e),
                timestamp: current_timestamp(),
            });
        } else {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: format!(
                    "{} API key configured. Active model set to '{}' (saved to {}).",
                    if p_canonical == "openai" {
                        "OpenAI"
                    } else {
                        "Gemini"
                    },
                    default_model,
                    self.config_path.display()
                ),
                timestamp: current_timestamp(),
            });
        }

        self.login_modal = None;
    }

    pub fn open_provider_modal(&mut self) {
        self.provider_modal = Some(ProviderConfigModal {
            step: ProviderConfigStep::SelectProvider,
            selected_provider_idx: 0,
        });
    }

    fn open_provider_key_modal(&mut self, provider: &str) {
        let provider = provider.to_lowercase();
        let selected = AVAILABLE_PROVIDERS.iter().find(|choice| {
            choice.id == provider || (provider == "chatgpt" && choice.id == "openai")
        });
        if let Some(choice) = selected {
            self.provider_modal = Some(ProviderConfigModal {
                step: ProviderConfigStep::EnterApiKey {
                    provider_id: choice.id.to_string(),
                    provider_name: choice.name.to_string(),
                    input_key: String::new(),
                },
                selected_provider_idx: 0,
            });
        } else {
            self.open_provider_modal();
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::Error,
                content: format!(
                    "Unknown provider '{}'. Choose openai, gemini, openrouter, or mistral.",
                    provider
                ),
                timestamp: current_timestamp(),
            });
        }
    }

    pub fn apply_provider_key(&mut self, provider_id: &str, key_val: &str) {
        let key = key_val.trim().to_string();
        if key.is_empty() {
            return;
        }

        let p_lower = provider_id.to_lowercase();
        let p_canonical = match p_lower.as_str() {
            "openai" | "chatgpt" => "openai",
            "gemini" => "gemini",
            "openrouter" => "openrouter",
            "mistral" => "mistral",
            other => other,
        };

        match p_canonical {
            "openai" => {
                self.config.openai_api_key = Some(key.clone());
            }
            "gemini" => {
                self.config.gemini_api_key = Some(key.clone());
            }
            "openrouter" => {
                self.config.openrouter_api_key = Some(key.clone());
            }
            "mistral" => {
                self.config.mistral_api_key = Some(key.clone());
            }
            _ => {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::Error,
                    content: format!("Unsupported provider: '{}'. Supported: openai, gemini, openrouter, mistral", provider_id),
                    timestamp: current_timestamp(),
                });
                return;
            }
        }

        let (new_provider, default_model): (Arc<dyn Provider>, String) = match p_canonical {
            "openai" => (Arc::new(OpenAIProvider::new(key)), "gpt-4o".to_string()),
            "gemini" => (
                Arc::new(GeminiProvider::new(key)),
                "gemini-3.1-flash-lite".to_string(),
            ),
            "openrouter" => (
                Arc::new(OpenRouterProvider::new(key)),
                "anthropic/claude-sonnet-5.5".to_string(),
            ),
            "mistral" => (
                Arc::new(MistralProvider::new(key)),
                "codestral-latest".to_string(),
            ),
            _ => return,
        };

        self.config.default_provider = Some(p_canonical.to_string());
        self.config.default_model = Some(default_model.clone());

        self.update_active_provider_and_model(
            new_provider,
            p_canonical.to_string(),
            default_model.clone(),
        );
        self.invalidate_model_catalog();

        if let Err(e) = self.save_config() {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::Error,
                content: format!("Failed to save configuration: {}", e),
                timestamp: current_timestamp(),
            });
        } else {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: format!(
                    "Successfully configured API key for '{}' and activated model '{}' (persisted to {}).",
                    p_canonical,
                    default_model,
                    self.config_path.display()
                ),
                timestamp: current_timestamp(),
            });
        }

        self.provider_modal = None;
    }

    fn toggle_model_picker(&mut self) {
        self.show_theme_picker = false;
        self.show_model_picker = !self.show_model_picker;
        if self.show_model_picker {
            self.model_filter.clear();
            if !self.model_catalog_fresh {
                self.configured_models = crate::model_picker::get_configured_models(&self.config);
                self.start_model_catalog_load();
            }
            self.sync_model_picker_index();
        }
    }

    fn invalidate_model_catalog(&mut self) {
        self.model_catalog_fresh = false;
        self.model_catalog_rx = None;
        self.model_catalog_note.clear();
        self.configured_models = crate::model_picker::get_configured_models(&self.config);
    }

    fn start_model_catalog_load(&mut self) {
        if self.model_catalog_rx.is_some() {
            return;
        }
        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let config = self.config.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        handle.spawn(async move {
            let loaded = crate::model_picker::load_configured_models(&config).await;
            let _ = tx.send(loaded);
        });
        self.model_catalog_rx = Some(rx);
    }

    fn poll_model_catalog(&mut self) {
        let pending = self.model_catalog_rx.take();
        let Some(mut rx) = pending else {
            return;
        };
        match rx.try_recv() {
            Ok(loaded) => {
                if !loaded.models.is_empty() {
                    self.configured_models = loaded.models;
                }
                self.model_catalog_note = loaded.note.unwrap_or_default();
                self.model_catalog_fresh = loaded.from_api;
                self.sync_model_picker_index();
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.model_catalog_rx = Some(rx);
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.model_catalog_note =
                    "Could not load the model list from the provider.".to_string();
            }
        }
    }

    fn visible_models(&self) -> Vec<crate::model_picker::ModelOption> {
        crate::model_picker::filter_models(&self.configured_models, &self.model_filter)
    }

    fn sync_model_picker_index(&mut self) {
        let shown = self.visible_models();
        self.model_picker_index = shown
            .iter()
            .position(|model| model.model_id == self.model && model.provider == self.provider_name)
            .unwrap_or(0);
    }

    fn open_theme_picker(&mut self) {
        self.show_model_picker = false;
        self.show_theme_picker = true;
        self.theme_picker_index = ThemeId::all()
            .iter()
            .position(|id| *id == Theme::current())
            .unwrap_or(0);
    }

    fn apply_theme(&mut self, id: ThemeId) -> String {
        Theme::activate(id);
        self.config.theme = Some(id.slug().to_string());
        match self.config.save_to(&self.config_path) {
            Ok(()) => format!("Theme switched to {}.", id.label()),
            Err(err) => format!(
                "Theme switched to {} for this session. Could not save it: {}",
                id.label(),
                err
            ),
        }
    }

    pub fn update_active_provider_and_model(
        &mut self,
        new_provider: Arc<dyn Provider>,
        new_provider_name: String,
        new_model: String,
    ) {
        self.provider = new_provider.clone();
        self.provider_name = new_provider_name.clone();
        self.model = new_model.clone();
        self.tracker = TokenTracker::for_model(&self.model);

        if let Ok(mut lock) = self.active_worker_provider.write() {
            lock.provider = new_provider;
            lock.provider_name = new_provider_name.clone();
            lock.model = new_model.clone();
        }

        self.config.default_provider = Some(new_provider_name);
        self.config.default_model = Some(new_model);
        let _ = self.save_config();
    }

    pub fn update_active_model(&mut self, new_model: String) {
        self.model = new_model.clone();
        self.tracker = TokenTracker::for_model(&self.model);

        if let Ok(mut lock) = self.active_worker_provider.write() {
            lock.model = new_model.clone();
        }

        self.config.default_model = Some(new_model);
        let _ = self.save_config();
    }

    fn switch_to_model(&mut self, chosen: &crate::model_picker::ModelOption) {
        if chosen.provider != self.provider_name {
            let new_provider_res: Option<Arc<dyn Provider>> =
                match chosen.provider.as_str() {
                    "openai" | "chatgpt" => {
                        self.config.openai_api_key.as_ref().map(|key| {
                            Arc::new(OpenAIProvider::new(key.clone())) as Arc<dyn Provider>
                        })
                    }
                    "gemini" => {
                        self.config.gemini_api_key.as_ref().map(|key| {
                            Arc::new(GeminiProvider::new(key.clone())) as Arc<dyn Provider>
                        })
                    }
                    "openrouter" => self.config.openrouter_api_key.as_ref().map(|key| {
                        Arc::new(OpenRouterProvider::new(key.clone())) as Arc<dyn Provider>
                    }),
                    "mistral" => self.config.mistral_api_key.as_ref().map(|key| {
                        Arc::new(MistralProvider::new(key.clone())) as Arc<dyn Provider>
                    }),
                    _ => None,
                };

            let Some(new_p) = new_provider_res else {
                self.chat_entries.push(ChatEntry {
                    entry_type: EntryType::Error,
                    content: format!(
                        "Cannot switch to provider '{}': API key is not configured.",
                        chosen.provider
                    ),
                    timestamp: current_timestamp(),
                });
                return;
            };

            self.update_active_provider_and_model(
                new_p,
                chosen.provider.clone(),
                chosen.model_id.clone(),
            );
        } else {
            self.update_active_model(chosen.model_id.clone());
        }

        self.chat_entries.push(ChatEntry {
            entry_type: EntryType::System,
            content: format!(
                "Switched active model to {} ({})",
                self.model, self.provider_name
            ),
            timestamp: current_timestamp(),
        });
    }

    fn set_agent_status(&mut self, status: AgentStatus) {
        let restart = match (&self.agent_status, &status) {
            (AgentStatus::ExecutingTool(prev), AgentStatus::ExecutingTool(next)) => prev != next,
            (prev, next) => std::mem::discriminant(prev) != std::mem::discriminant(next),
        };
        if restart {
            self.status_since = Instant::now();
        }
        self.agent_status = status;
    }

    fn toggle_pause(&mut self, prompt_tx: &tokio::sync::mpsc::UnboundedSender<String>) {
        let current = self.is_paused.load(Ordering::SeqCst);
        let new_state = !current;
        self.is_paused.store(new_state, Ordering::SeqCst);

        if new_state {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: "[paused] Agent paused. Incoming prompts will be held in message queue. Press Ctrl+P or /resume to resume.".to_string(),
                timestamp: current_timestamp(),
            });
        } else {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::System,
                content: "[active] Agent resumed.".to_string(),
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
                    self.set_agent_status(AgentStatus::Reasoning);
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
        if self.configured_models.is_empty() {
            self.chat_entries.push(ChatEntry {
                entry_type: EntryType::Error,
                content: "No AI provider is configured. Use /key or /login to configure one before sending a task.".to_string(),
                timestamp: current_timestamp(),
            });
            self.open_provider_modal();
            return;
        }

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
            self.set_agent_status(AgentStatus::Reasoning);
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
                    content: Theme::slash_command_help().to_string(),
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
                        out.push_str(&format!("    * {}\n", m));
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
                                "[done] Indexing complete: {} scanned, {} indexed, {} nodes, {} edges",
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
                    self.toggle_model_picker();
                } else {
                    let new_model = parts[1].to_string();
                    self.update_active_model(new_model.clone());
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!("Active model switched to {}", new_model),
                        timestamp: current_timestamp(),
                    });
                }
            }
            "/add-provider" | "/auth" | "/key" => {
                if parts.len() >= 3 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::Error,
                        content: "For privacy, API keys must be entered in the masked key dialog. Use '/key <provider>' and enter the key there.".to_string(),
                        timestamp: current_timestamp(),
                    });
                    self.open_provider_key_modal(parts[1]);
                } else if parts.len() == 2 {
                    self.open_provider_key_modal(parts[1]);
                } else {
                    self.open_provider_modal();
                }
            }
            "/provider" => {
                if parts.len() < 2 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!(
                            "Current provider: {}\nActive model:    {}\nUsage: /provider <openai|gemini|openrouter|mistral> or /provider add",
                            self.provider_name, self.model
                        ),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let p = parts[1].to_lowercase();
                    match p.as_str() {
                        "add" | "key" | "config" => {
                            self.open_provider_modal();
                        }
                        "openai" | "chatgpt" => {
                            if let Some(key) = configured_key(&self.config.openai_api_key) {
                                let prov = Arc::new(OpenAIProvider::new(key.to_string()));
                                let model = "gpt-4o".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "openai".to_string(),
                                    model,
                                );
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!(
                                        "Switched to OpenAI / ChatGPT ({})",
                                        self.model
                                    ),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "OpenAI API key not configured. Use '/key openai' to enter it securely in the masked dialog.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "gemini" => {
                            if let Some(key) = configured_key(&self.config.gemini_api_key) {
                                let prov = Arc::new(GeminiProvider::new(key.to_string()));
                                let model = "gemini-3.1-flash-lite".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "gemini".to_string(),
                                    model,
                                );
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to Gemini ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "Gemini API key not configured. Run 'cudots config set-key gemini <key>' or set GEMINI_API_KEY.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "openrouter" => {
                            if let Some(key) = configured_key(&self.config.openrouter_api_key) {
                                let prov = Arc::new(OpenRouterProvider::new(key.to_string()));
                                let model = "anthropic/claude-sonnet-5.5".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "openrouter".to_string(),
                                    model,
                                );
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to OpenRouter ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "OpenRouter API key not configured. Run 'cudots config set-key openrouter <key>' or set OPENROUTER_API_KEY.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "mistral" => {
                            if let Some(key) = configured_key(&self.config.mistral_api_key) {
                                let prov = Arc::new(MistralProvider::new(key.to_string()));
                                let model = "codestral-latest".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "mistral".to_string(),
                                    model,
                                );
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!("Switched to Mistral ({})", self.model),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "Mistral API key not configured. Run 'cudots config set-key mistral <key>' or set MISTRAL_API_KEY.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        _ => {
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::Error,
                                content: format!(
                                    "Unknown provider '{}'. Supported: openai, gemini, openrouter, mistral",
                                    p
                                ),
                                timestamp: current_timestamp(),
                            });
                        }
                    }
                }
            }
            "/agent" => {
                if parts.len() < 2 {
                    let status_str = match &self.agent_status {
                        AgentStatus::Idle => "idle",
                        AgentStatus::Reasoning => "reasoning",
                        AgentStatus::Writing => "writing",
                        AgentStatus::ExecutingTool(t) => t.as_str(),
                        AgentStatus::Paused => "paused",
                    };
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: format!(
                            "Agent Configuration:\n  Provider: {}\n  Model:    {}\n  Status:   {}\n\nCommands:\n  /provider <openai|gemini|openrouter|mistral>\n  /model <model-name>\n  /model (open model picker dropdown)",
                            self.provider_name, self.model, status_str
                        ),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let target = if parts[1].eq_ignore_ascii_case("provider") && parts.len() >= 3 {
                        parts[2].to_lowercase()
                    } else if parts[1].eq_ignore_ascii_case("model") && parts.len() >= 3 {
                        let m = parts[2].to_string();
                        self.update_active_model(m.clone());
                        self.chat_entries.push(ChatEntry {
                            entry_type: EntryType::System,
                            content: format!("Active model switched to {}", m),
                            timestamp: current_timestamp(),
                        });
                        return Ok(false);
                    } else {
                        parts[1].to_lowercase()
                    };

                    match target.as_str() {
                        "openai" | "chatgpt" => {
                            if let Some(key) = configured_key(&self.config.openai_api_key) {
                                let prov = Arc::new(OpenAIProvider::new(key.to_string()));
                                let model = "gpt-4o".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "openai".to_string(),
                                    model,
                                );
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::System,
                                    content: format!(
                                        "Switched to OpenAI / ChatGPT ({})",
                                        self.model
                                    ),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "OpenAI API key not configured. Use '/key openai' to enter it securely in the masked dialog.".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            }
                        }
                        "gemini" => {
                            if let Some(key) = configured_key(&self.config.gemini_api_key) {
                                let prov = Arc::new(GeminiProvider::new(key.to_string()));
                                let model = "gemini-3.1-flash-lite".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "gemini".to_string(),
                                    model,
                                );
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
                            if let Some(key) = configured_key(&self.config.openrouter_api_key) {
                                let prov = Arc::new(OpenRouterProvider::new(key.to_string()));
                                let model = "anthropic/claude-sonnet-5.5".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "openrouter".to_string(),
                                    model,
                                );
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
                            if let Some(key) = configured_key(&self.config.mistral_api_key) {
                                let prov = Arc::new(MistralProvider::new(key.to_string()));
                                let model = "codestral-latest".to_string();
                                self.update_active_provider_and_model(
                                    prov,
                                    "mistral".to_string(),
                                    model,
                                );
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
                        other_model => {
                            self.update_active_model(other_model.to_string());
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::System,
                                content: format!("Active model switched to {}", other_model),
                                timestamp: current_timestamp(),
                            });
                        }
                    }
                }
            }
            "/git" => {
                if parts.len() < 2 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: "Git Command Usage:\n  /git status\n  /git commit <message>\n  /git log [count]\n  /git diff [path]".to_string(),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let sub = parts[1];
                    match sub {
                        "status" => {
                            match verification::Verifier::git_status(Path::new(".")).await {
                                Ok(out) => {
                                    let content = if out.stdout.is_empty() {
                                        "Working tree clean, no modified files.".to_string()
                                    } else {
                                        format!("Git Status:\n{}", out.stdout)
                                    };
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::System,
                                        content,
                                        timestamp: current_timestamp(),
                                    });
                                }
                                Err(e) => {
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::Error,
                                        content: format!("git status error: {}", e),
                                        timestamp: current_timestamp(),
                                    });
                                }
                            }
                        }
                        "commit" => {
                            if parts.len() < 3 {
                                self.chat_entries.push(ChatEntry {
                                    entry_type: EntryType::Error,
                                    content: "Usage: /git commit <message>".to_string(),
                                    timestamp: current_timestamp(),
                                });
                            } else {
                                let commit_msg = parts[2..].join(" ");
                                match verification::Verifier::git_commit(
                                    Path::new("."),
                                    &commit_msg,
                                    None,
                                    true,
                                )
                                .await
                                {
                                    Ok(out) => {
                                        let content = if out.success {
                                            format!(
                                                "[done] Committed successfully:\n{}",
                                                out.stdout
                                            )
                                        } else {
                                            format!(
                                                "Git commit failed (exit code {:?}):\n{}",
                                                out.exit_code, out.stderr
                                            )
                                        };
                                        self.chat_entries.push(ChatEntry {
                                            entry_type: if out.success {
                                                EntryType::System
                                            } else {
                                                EntryType::Error
                                            },
                                            content,
                                            timestamp: current_timestamp(),
                                        });
                                    }
                                    Err(e) => {
                                        self.chat_entries.push(ChatEntry {
                                            entry_type: EntryType::Error,
                                            content: format!("git commit error: {}", e),
                                            timestamp: current_timestamp(),
                                        });
                                    }
                                }
                            }
                        }
                        "log" => {
                            let count = parts
                                .get(2)
                                .and_then(|c| c.parse::<usize>().ok())
                                .unwrap_or(5);
                            match verification::Verifier::git_log(Path::new("."), count).await {
                                Ok(out) => {
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::System,
                                        content: format!(
                                            "Git Log (last {}):\n{}",
                                            count, out.stdout
                                        ),
                                        timestamp: current_timestamp(),
                                    });
                                }
                                Err(e) => {
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::Error,
                                        content: format!("git log error: {}", e),
                                        timestamp: current_timestamp(),
                                    });
                                }
                            }
                        }
                        "diff" => {
                            let path = parts.get(2).copied();
                            match verification::Verifier::git_diff(Path::new("."), path).await {
                                Ok(out) => {
                                    let content = if out.stdout.is_empty() {
                                        "No changes detected in working tree.".to_string()
                                    } else {
                                        format!("Git Diff:\n{}", out.stdout)
                                    };
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::System,
                                        content,
                                        timestamp: current_timestamp(),
                                    });
                                }
                                Err(e) => {
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::Error,
                                        content: format!("git diff error: {}", e),
                                        timestamp: current_timestamp(),
                                    });
                                }
                            }
                        }
                        other => {
                            let raw_cmd = format!("git {}", parts[1..].join(" "));
                            match verification::Verifier::run_shell_command(
                                Path::new("."),
                                &raw_cmd,
                                30,
                            )
                            .await
                            {
                                Ok(out) => {
                                    let content = if out.success { out.stdout } else { out.stderr };
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: if out.success {
                                            EntryType::System
                                        } else {
                                            EntryType::Error
                                        },
                                        content,
                                        timestamp: current_timestamp(),
                                    });
                                }
                                Err(e) => {
                                    self.chat_entries.push(ChatEntry {
                                        entry_type: EntryType::Error,
                                        content: format!("git {} failed: {}", other, e),
                                        timestamp: current_timestamp(),
                                    });
                                }
                            }
                        }
                    }
                }
            }
            "/run" | "/sh" => {
                if parts.len() < 2 {
                    self.chat_entries.push(ChatEntry {
                        entry_type: EntryType::System,
                        content: "Usage: /run <command> (e.g. /run cargo check, /run git status)"
                            .to_string(),
                        timestamp: current_timestamp(),
                    });
                } else {
                    let raw_cmd = parts[1..].join(" ");
                    match verification::Verifier::run_shell_command(Path::new("."), &raw_cmd, 60)
                        .await
                    {
                        Ok(out) => {
                            let text = if out.stdout.is_empty() {
                                out.stderr
                            } else {
                                out.stdout
                            };
                            self.chat_entries.push(ChatEntry {
                                entry_type: if out.success {
                                    EntryType::System
                                } else {
                                    EntryType::Error
                                },
                                content: format!("$ {}\n{}", raw_cmd, text),
                                timestamp: current_timestamp(),
                            });
                        }
                        Err(e) => {
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::Error,
                                content: format!("Execution failed: {}", e),
                                timestamp: current_timestamp(),
                            });
                        }
                    }
                }
            }
            "/dashboard" => {
                let _ = crate::dashboard::run_dashboard(self.storage.clone(), self.graph.clone());
            }
            "/themes" | "/theme" => {
                if parts.len() < 2 {
                    self.open_theme_picker();
                } else {
                    let requested = parts[1..].join(" ");
                    match ThemeId::parse(&requested) {
                        Some(id) => {
                            let content = self.apply_theme(id);
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::System,
                                content,
                                timestamp: current_timestamp(),
                            });
                        }
                        None => {
                            self.chat_entries.push(ChatEntry {
                                entry_type: EntryType::Error,
                                content: format!(
                                    "Unknown theme '{}'.\n{}",
                                    requested,
                                    Theme::theme_list()
                                ),
                                timestamp: current_timestamp(),
                            });
                        }
                    }
                }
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
        frame.render_widget(
            Block::default().style(Style::default().bg(Theme::dark_bg())),
            area,
        );

        // Check if queue has pending items
        let queue_height = if !self.message_queue.is_empty() { 3 } else { 0 };

        // Check if slash command popup should be shown
        let matching_cmds = self.get_matching_commands();
        let cmd_popup_height = if !matching_cmds.is_empty() {
            (matching_cmds.len().min(4) + 2) as u16
        } else {
            0
        };

        // Compute input prompt height dynamically based on line count (clamped between 3 and 8)
        let prompt_line_count = if self.input_buffer.is_empty() {
            1
        } else {
            self.input_buffer.split('\n').count()
        };
        let input_box_height = ((prompt_line_count as u16) + 2).clamp(3, 8);

        // Dynamically build layout constraints so only visible components get assigned heights
        let mut constraints = vec![
            Constraint::Length(1), // Header Bar
            Constraint::Min(4),    // Messages Viewport
            Constraint::Length(1), // Status Bar
        ];

        if queue_height > 0 {
            constraints.push(Constraint::Length(queue_height));
        }

        if cmd_popup_height > 0 {
            constraints.push(Constraint::Length(cmd_popup_height));
        }

        // Input Prompt: dynamically sized to fit multi-line pasted text
        constraints.push(Constraint::Length(input_box_height));

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints(constraints)
            .split(area);

        self.render_header(frame, layout[0]);
        self.render_messages(frame, layout[1]);
        self.render_statusbar(frame, layout[2]);

        let mut idx = 3;
        if queue_height > 0 {
            self.render_queue(frame, layout[idx]);
            idx += 1;
        }

        if cmd_popup_height > 0 {
            self.render_command_popup(frame, layout[idx], &matching_cmds);
            idx += 1;
        }

        self.render_input(frame, layout[idx]);

        if self.show_model_picker {
            self.render_model_picker_modal(frame, area);
        }

        if self.show_theme_picker {
            self.render_theme_picker_modal(frame, area);
        }

        if let Some(ref modal) = self.provider_modal {
            self.render_provider_modal(frame, area, modal);
        }

        if let Some(ref modal) = self.login_modal {
            self.render_login_modal(frame, area, modal);
        }
    }

    fn get_matching_commands(&self) -> Vec<&'static SlashCmd> {
        let trimmed = self.input_buffer.trim();
        if trimmed.starts_with('/') && !trimmed.contains(' ') {
            SLASH_COMMANDS
                .iter()
                .filter(|c| c.name.starts_with(trimmed))
                .collect()
        } else {
            Vec::new()
        }
    }

    // Claude Code style Header Bar: Model, Status, Token & Context Window usage bar
    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let is_paused = self.is_paused.load(Ordering::SeqCst);
        let summary = self.tracker.summary();
        let total_toks = summary.prompt_tokens + summary.completion_tokens;

        let (status_label, status_color, shimmer) = if is_paused {
            ("paused", Theme::warning(), false)
        } else {
            match &self.agent_status {
                AgentStatus::Idle => ("ready", Theme::text_dim(), false),
                AgentStatus::Reasoning => ("thinking", Theme::primary(), true),
                AgentStatus::Writing => ("writing", Theme::primary_light(), true),
                AgentStatus::ExecutingTool(_) => ("running", Theme::info(), true),
                AgentStatus::Paused => ("paused", Theme::warning(), false),
            }
        };

        let queue_badge = if !self.message_queue.is_empty() {
            format!("  {} queued", self.message_queue.len())
        } else {
            String::new()
        };

        let mut header_spans = vec![
            Span::styled(" ", Style::default().bg(Theme::panel_bg())),
            Span::styled(
                format!("{}  {}", self.provider_name, self.model),
                Style::default()
                    .fg(Theme::text_muted())
                    .bg(Theme::panel_bg()),
            ),
            Span::styled("  ", Style::default().bg(Theme::panel_bg())),
        ];
        if shimmer {
            header_spans.extend(shimmer_spans(
                status_label,
                self.status_since.elapsed().as_millis(),
                Theme::text_dim(),
                status_color,
                Some(Theme::panel_bg()),
                true,
            ));
        } else {
            header_spans.push(Span::styled(
                status_label,
                Style::default()
                    .fg(status_color)
                    .bg(Theme::panel_bg())
                    .add_modifier(Modifier::BOLD),
            ));
        }
        header_spans.push(Span::styled(
            queue_badge,
            Style::default().fg(Theme::warning()).bg(Theme::panel_bg()),
        ));
        header_spans.push(Span::styled(
            format!(
                "  {}k  ${:.4}",
                total_toks / 1000,
                summary.estimated_cost_usd
            ),
            Style::default().fg(Theme::text_dim()).bg(Theme::panel_bg()),
        ));

        let line = Line::from(header_spans);

        let paragraph = Paragraph::new(line).style(Style::default().bg(Theme::panel_bg()));
        frame.render_widget(paragraph, area);
    }

    fn render_messages(&mut self, frame: &mut Frame, area: Rect) {
        let mut lines: Vec<Line<'static>> = Vec::new();

        // 1. Render all committed chat entries
        for entry in &self.chat_entries {
            match &entry.entry_type {
                EntryType::User => {
                    lines.push(Line::raw(""));
                    for (idx, l) in entry.content.lines().enumerate() {
                        let marker = if idx == 0 { " ❯ " } else { "   " };
                        lines.push(Line::from(vec![
                            Span::styled(
                                marker,
                                Style::default()
                                    .fg(Theme::primary())
                                    .bg(Theme::hover_bg())
                                    .add_modifier(Modifier::BOLD),
                            ),
                            Span::styled(
                                l.to_string(),
                                Style::default()
                                    .fg(Theme::text_bright())
                                    .bg(Theme::hover_bg())
                                    .add_modifier(Modifier::BOLD),
                            ),
                        ]));
                    }
                    lines.push(Line::raw(""));
                }
                EntryType::Assistant => {
                    let md_lines = MarkdownRenderer::render(&entry.content);
                    lines.extend(md_lines);
                    lines.push(Line::raw(""));
                }
                EntryType::ToolCall { name, args } => {
                    let desc = if args.is_empty() {
                        name.clone()
                    } else {
                        format!("{name}({args})")
                    };
                    lines.push(Line::from(vec![
                        Span::styled("  ◆ ", Style::default().fg(Theme::text_dim())),
                        Span::styled(desc, Style::default().fg(Theme::text_dim())),
                    ]));
                }
                EntryType::System => {
                    for l in entry.content.lines() {
                        lines.push(Line::from(vec![
                            Span::styled("  ", Style::default()),
                            Span::styled(l.to_string(), Style::default().fg(Theme::text_dim())),
                        ]));
                    }
                    lines.push(Line::raw(""));
                }
                EntryType::Queued => {
                    lines.push(Line::from(vec![
                        Span::styled("  ~ queued  ", Style::default().fg(Theme::warning())),
                        Span::styled(entry.content.clone(), Style::default().fg(Theme::warning())),
                    ]));
                }
                EntryType::Error => {
                    lines.push(Line::from(vec![
                        Span::styled(
                            "  ! error  ",
                            Style::default()
                                .fg(Theme::error())
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::styled(entry.content.clone(), Style::default().fg(Theme::error())),
                    ]));
                    lines.push(Line::raw(""));
                }
            }
        }

        // 2. Active Animations in Conversation Viewport
        if let Some(ref stream) = self.streaming_response {
            let end = snap_to_char_boundary(&stream.full_content, stream.displayed_chars);
            let current_slice = &stream.full_content[..end];
            let mut md_lines = MarkdownRenderer::render(current_slice);
            let caret = writing_caret(self.status_since.elapsed().as_millis());

            if let Some(last) = md_lines.last_mut() {
                last.spans.push(caret);
            } else {
                md_lines.push(Line::from(vec![Span::raw("  "), caret]));
            }
            lines.extend(md_lines);
            lines.push(Line::raw(""));
        } else if self.agent_status == AgentStatus::Reasoning {
            let phase = self.status_since.elapsed().as_millis();
            push_thinking_line(
                &mut lines,
                phase,
                format_elapsed(self.status_since.elapsed()).as_deref(),
            );
        } else if let AgentStatus::ExecutingTool(ref tool_name) = self.agent_status {
            let phase = self.status_since.elapsed().as_millis();
            push_tool_line(
                &mut lines,
                tool_name,
                phase,
                format_elapsed(self.status_since.elapsed()).as_deref(),
            );
        }

        let inner_height = area.height as usize;
        let inner_width = area.width.saturating_sub(2) as usize;

        // Pre-wrap all lines to exact viewport width so total line count matches screen rows
        let mut wrapped_lines: Vec<Line<'static>> = Vec::new();
        for line in lines {
            wrapped_lines.extend(wrap_line(line, inner_width));
        }

        let total_lines = wrapped_lines.len();
        let max_scroll = total_lines.saturating_sub(inner_height);

        let current_scroll = if self.auto_scroll {
            self.scroll_offset = max_scroll;
            max_scroll
        } else if self.scroll_offset >= max_scroll {
            self.auto_scroll = true;
            self.scroll_offset = max_scroll;
            max_scroll
        } else {
            self.scroll_offset
        };

        let block = Block::default().style(Style::default().bg(Theme::dark_bg()));

        let paragraph = Paragraph::new(wrapped_lines)
            .block(block)
            .scroll((current_scroll as u16, 0));

        frame.render_widget(paragraph, area);

        // Vertical Scrollbar with clean border style
        if max_scroll > 0 {
            let mut scrollbar_state = ScrollbarState::new(max_scroll).position(current_scroll);
            let scrollbar = Scrollbar::default()
                .orientation(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .thumb_symbol("┃")
                .track_symbol(Some("│"))
                .style(Style::default().fg(Theme::border_muted()));

            frame.render_stateful_widget(scrollbar, area, &mut scrollbar_state);
        }
    }

    fn render_statusbar(&self, frame: &mut Frame, area: Rect) {
        let is_paused = self.is_paused.load(Ordering::SeqCst);

        let (mode_label, mode_color) = if is_paused {
            (" PAUSED ", Theme::warning())
        } else {
            match &self.agent_status {
                AgentStatus::Idle => (" ready ", Theme::text_dim()),
                AgentStatus::Reasoning => (" thinking ", Theme::primary_dark()),
                AgentStatus::Writing => (" writing ", Theme::primary_light()),
                AgentStatus::ExecutingTool(_) => (" running ", Theme::info()),
                AgentStatus::Paused => (" paused ", Theme::warning()),
            }
        };

        let queue_info = if !self.message_queue.is_empty() {
            format!("  {} queued ", self.message_queue.len())
        } else {
            String::new()
        };

        let line = Line::from(vec![
            Span::styled(" ", Style::default().bg(Theme::panel_bg())),
            Span::styled(
                mode_label,
                Style::default()
                    .fg(mode_color)
                    .bg(Theme::panel_bg())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                queue_info,
                Style::default().fg(Theme::warning()).bg(Theme::panel_bg()),
            ),
            Span::styled(
                "  enter send   /themes   ctrl-p pause",
                Style::default().fg(Theme::text_dim()).bg(Theme::panel_bg()),
            ),
        ]);

        let paragraph = Paragraph::new(line).style(Style::default().bg(Theme::panel_bg()));
        frame.render_widget(paragraph, area);
    }

    fn render_queue(&self, frame: &mut Frame, area: Rect) {
        let mut queue_spans = vec![Span::styled(
            " Pending Queue: ",
            Style::default()
                .fg(Theme::warning())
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
                Style::default().fg(Theme::text_main()),
            ));
        }

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::warning()))
            .style(Style::default().bg(Theme::dark_bg()))
            .title(Span::styled(
                " Message Queue ",
                Style::default()
                    .fg(Theme::warning())
                    .add_modifier(Modifier::BOLD),
            ));

        let p = Paragraph::new(Line::from(queue_spans)).block(block);
        frame.render_widget(p, area);
    }

    // Slash command autocomplete popup (Claude Code feature)
    fn render_command_popup(&self, frame: &mut Frame, area: Rect, matches: &[&SlashCmd]) {
        let lines: Vec<Line> = matches
            .iter()
            .take(4)
            .map(|cmd| {
                Line::from(vec![
                    Span::styled(
                        format!("  {:<14} ", cmd.name),
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        format!("- {}", cmd.description),
                        Style::default().fg(Theme::text_muted()),
                    ),
                ])
            })
            .collect();

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::border()))
            .style(Style::default().bg(Theme::dark_bg()))
            .title(Span::styled(
                " Commands [Tab to Complete] ",
                Style::default()
                    .fg(Theme::text_bright())
                    .add_modifier(Modifier::BOLD),
            ));

        let p = Paragraph::new(lines).block(block);
        frame.render_widget(p, area);
    }

    fn render_login_modal(&self, frame: &mut Frame, area: Rect, modal: &AccountLoginModal) {
        let width = 74.min(area.width.saturating_sub(4));
        let height = match &modal.step {
            AccountLoginStep::SelectProvider => 12.min(area.height.saturating_sub(4)),
            AccountLoginStep::BrowserWaiting { .. } => 13.min(area.height.saturating_sub(4)),
        };

        let x = (area.width.saturating_sub(width)) / 2;
        let y = (area.height.saturating_sub(height)) / 2;
        let modal_area = Rect::new(x, y, width, height);

        frame.render_widget(Clear, modal_area);

        match &modal.step {
            AccountLoginStep::SelectProvider => {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Theme::primary_dark()))
                    .style(Style::default().bg(Theme::dark_bg()))
                    .title(Span::styled(
                        " Configure Provider API Key ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ))
                    .title_bottom(Span::styled(
                        " [Up/Down/j/k] Navigate | [Enter] Open Key Page | [Esc/q] Close ",
                        Style::default().fg(Theme::text_dim()),
                    ));

                let mut lines = Vec::new();
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    "  Select a provider to configure an API key:",
                    Style::default().fg(Theme::text_muted()),
                )]));
                lines.push(Line::raw(""));

                for (idx, prov) in ACCOUNT_LOGIN_PROVIDERS.iter().enumerate() {
                    let is_focused = idx == modal.selected_idx;
                    let cursor = if is_focused { " > " } else { "   " };
                    let is_configured = match prov.id {
                        "openai" => configured_key(&self.config.openai_api_key).is_some(),
                        "gemini" => configured_key(&self.config.gemini_api_key).is_some(),
                        _ => false,
                    };
                    let status_badge = if is_configured {
                        Span::styled(" [configured]", Style::default().fg(Theme::success()))
                    } else {
                        Span::styled(" [not configured]", Style::default().fg(Theme::text_dim()))
                    };

                    let row_style = if is_focused {
                        Style::default()
                            .fg(Theme::text_bright())
                            .bg(Theme::hover_bg())
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Theme::text_main())
                    };

                    lines.push(Line::from(vec![
                        Span::styled(
                            cursor,
                            if is_focused {
                                Style::default()
                                    .fg(Theme::primary_dark())
                                    .bg(Theme::hover_bg())
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(Theme::text_dim())
                            },
                        ),
                        Span::styled(format!("{:<26}", prov.name), row_style),
                        status_badge,
                        Span::styled(
                            format!("  (default: {})", prov.default_model),
                            if is_focused {
                                Style::default()
                                    .fg(Theme::text_bright())
                                    .bg(Theme::hover_bg())
                            } else {
                                Style::default().fg(Theme::text_muted())
                            },
                        ),
                    ]));
                    lines.push(Line::from(vec![Span::styled(
                        format!("      {}", prov.description),
                        Style::default().fg(Theme::text_dim()),
                    )]));
                }

                let p = Paragraph::new(lines).block(block);
                frame.render_widget(p, modal_area);
            }
            AccountLoginStep::BrowserWaiting {
                provider_id: _,
                provider_name,
                auth_url,
                token_input,
            } => {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Theme::primary_dark()))
                    .style(Style::default().bg(Theme::dark_bg()))
                    .title(Span::styled(
                        format!(" Get API Key: {} ", provider_name),
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ))
                    .title_bottom(Span::styled(
                        " [Enter] Save & Activate | [Esc] Back ",
                        Style::default().fg(Theme::text_dim()),
                    ));

                let mut lines = Vec::new();
                let masked_token = "•".repeat(token_input.chars().count());
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    format!("  Open this provider key page for {}:", provider_name),
                    Style::default().fg(Theme::text_bright()),
                )]));
                lines.push(Line::from(vec![Span::styled(
                    format!("  {}", auth_url),
                    Style::default().fg(Theme::primary_dark()),
                )]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    "  Create an API key in the browser, then copy & paste",
                    Style::default().fg(Theme::text_muted()),
                )]));
                lines.push(Line::from(vec![Span::styled(
                    "  the API key below:",
                    Style::default().fg(Theme::text_muted()),
                )]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::styled(
                        "  API Key: ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        if token_input.is_empty() {
                            "(paste or type API key here...)"
                        } else {
                            masked_token.as_str()
                        },
                        if token_input.is_empty() {
                            Style::default().fg(Theme::text_dim())
                        } else {
                            Style::default()
                                .fg(Theme::text_bright())
                                .add_modifier(Modifier::BOLD)
                        },
                    ),
                    Span::styled(
                        "_",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::RAPID_BLINK),
                    ),
                ]));

                let p = Paragraph::new(lines).block(block);
                frame.render_widget(p, modal_area);
            }
        }
    }

    fn render_provider_modal(&self, frame: &mut Frame, area: Rect, modal: &ProviderConfigModal) {
        let width = 74.min(area.width.saturating_sub(4));
        let height = match &modal.step {
            ProviderConfigStep::SelectProvider => 13.min(area.height.saturating_sub(4)),
            ProviderConfigStep::EnterApiKey { .. } => 12.min(area.height.saturating_sub(4)),
        };

        let x = (area.width.saturating_sub(width)) / 2;
        let y = (area.height.saturating_sub(height)) / 2;
        let modal_area = Rect::new(x, y, width, height);

        frame.render_widget(Clear, modal_area);

        match &modal.step {
            ProviderConfigStep::SelectProvider => {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Theme::primary_dark()))
                    .style(Style::default().bg(Theme::dark_bg()))
                    .title(Span::styled(
                        " Add / Configure Provider Key ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ))
                    .title_bottom(Span::styled(
                        " [Up/Down/j/k] Select | [Enter] Enter Key | [Esc/q] Close ",
                        Style::default().fg(Theme::text_dim()),
                    ));

                let mut lines = Vec::new();
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    "  Select a provider to configure and activate immediately:",
                    Style::default().fg(Theme::text_muted()),
                )]));
                lines.push(Line::raw(""));

                for (idx, prov) in AVAILABLE_PROVIDERS.iter().enumerate() {
                    let is_focused = idx == modal.selected_provider_idx;
                    let cursor = if is_focused { " > " } else { "   " };
                    let is_configured = match prov.id {
                        "openai" => configured_key(&self.config.openai_api_key).is_some(),
                        "gemini" => configured_key(&self.config.gemini_api_key).is_some(),
                        "openrouter" => configured_key(&self.config.openrouter_api_key).is_some(),
                        "mistral" => configured_key(&self.config.mistral_api_key).is_some(),
                        _ => false,
                    };
                    let status_badge = if is_configured {
                        Span::styled(" [configured]", Style::default().fg(Theme::success()))
                    } else {
                        Span::styled(" [not configured]", Style::default().fg(Theme::text_dim()))
                    };

                    let row_style = if is_focused {
                        Style::default()
                            .fg(Theme::text_bright())
                            .bg(Theme::hover_bg())
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(Theme::text_main())
                    };

                    lines.push(Line::from(vec![
                        Span::styled(
                            cursor,
                            if is_focused {
                                Style::default()
                                    .fg(Theme::primary_dark())
                                    .bg(Theme::hover_bg())
                                    .add_modifier(Modifier::BOLD)
                            } else {
                                Style::default().fg(Theme::text_dim())
                            },
                        ),
                        Span::styled(format!("{:<22}", prov.name), row_style),
                        status_badge,
                        Span::styled(
                            format!("  (default: {})", prov.default_model),
                            if is_focused {
                                Style::default()
                                    .fg(Theme::text_bright())
                                    .bg(Theme::hover_bg())
                            } else {
                                Style::default().fg(Theme::text_muted())
                            },
                        ),
                    ]));
                }

                let p = Paragraph::new(lines).block(block);
                frame.render_widget(p, modal_area);
            }
            ProviderConfigStep::EnterApiKey {
                provider_id,
                provider_name,
                input_key,
            } => {
                let block = Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(Theme::primary_dark()))
                    .style(Style::default().bg(Theme::dark_bg()))
                    .title(Span::styled(
                        format!(" Configure API Key: {} ", provider_name),
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ))
                    .title_bottom(Span::styled(
                        " [Enter] Save & Apply Immediately | [Esc] Back ",
                        Style::default().fg(Theme::text_dim()),
                    ));

                let env_name = match provider_id.as_str() {
                    "openai" => "OPENAI_API_KEY",
                    "gemini" => "GEMINI_API_KEY",
                    "openrouter" => "OPENROUTER_API_KEY",
                    "mistral" => "MISTRAL_API_KEY",
                    _ => "API_KEY",
                };

                let mut lines = Vec::new();
                let masked_key = "•".repeat(input_key.chars().count());
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    format!("  Provider:              {}", provider_name),
                    Style::default().fg(Theme::text_main()),
                )]));
                lines.push(Line::from(vec![Span::styled(
                    format!("  Environment variable:  {}", env_name),
                    Style::default().fg(Theme::text_muted()),
                )]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![
                    Span::styled(
                        "  API Key: ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        if input_key.is_empty() {
                            "(paste or type key here...)"
                        } else {
                            masked_key.as_str()
                        },
                        if input_key.is_empty() {
                            Style::default().fg(Theme::text_dim())
                        } else {
                            Style::default()
                                .fg(Theme::text_bright())
                                .add_modifier(Modifier::BOLD)
                        },
                    ),
                    Span::styled(
                        "_",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::RAPID_BLINK),
                    ),
                ]));
                lines.push(Line::raw(""));
                lines.push(Line::from(vec![Span::styled(
                    "  Press Enter to save to config and immediately activate in session.",
                    Style::default().fg(Theme::text_muted()),
                )]));

                let p = Paragraph::new(lines).block(block);
                frame.render_widget(p, modal_area);
            }
        }
    }

    fn render_model_picker_modal(&self, frame: &mut Frame, area: Rect) {
        let shown = self.visible_models();
        let content_rows = if self.configured_models.is_empty() {
            8
        } else {
            shown.len() as u16 + 6
        };
        let modal_area = crate::model_picker::picker_bounds(area, content_rows);

        frame.render_widget(Clear, modal_area);

        let loading = self.model_catalog_rx.is_some();
        let help = if self.model_filter.is_empty() {
            " [Up/Down/j/k] Move | Type to filter | [Enter] Use | [l] Login | [a] Key | [Esc] Close "
        } else {
            " [Up/Down] Move | Type to filter | [Backspace] Edit | [Enter] Use | [Esc] Clear "
        };
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::primary_dark()))
            .style(Style::default().bg(Theme::dark_bg()))
            .title(Span::styled(
                crate::model_picker::picker_title(
                    self.configured_models.len(),
                    shown.len(),
                    &self.model_filter,
                    loading,
                ),
                Style::default()
                    .fg(Theme::primary_dark())
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Span::styled(help, Style::default().fg(Theme::text_dim())));

        if self.configured_models.is_empty() {
            let empty_text = vec![
                Line::raw(""),
                Line::from(vec![Span::styled(
                    "  No configured providers available.",
                    Style::default().fg(Theme::warning()),
                )]),
                Line::from(vec![Span::styled(
                    "  Configure an API key with /key, then reopen this list.",
                    Style::default().fg(Theme::text_muted()),
                )]),
            ];
            let paragraph = Paragraph::new(empty_text).block(block);
            frame.render_widget(paragraph, modal_area);
            return;
        }

        if shown.is_empty() {
            let text = vec![
                Line::raw(""),
                Line::from(vec![Span::styled(
                    format!("  No models match \"{}\".", self.model_filter),
                    Style::default().fg(Theme::warning()),
                )]),
            ];
            let paragraph = Paragraph::new(text).block(block);
            frame.render_widget(paragraph, modal_area);
            return;
        }

        let (lines, selected_line) = crate::model_picker::model_picker_lines(
            &shown,
            self.model_picker_index,
            &self.provider_name,
            &self.model,
            &self.model_catalog_note,
        );
        let viewport = modal_area.height.saturating_sub(2) as usize;
        let scroll = crate::model_picker::model_list_scroll(selected_line, lines.len(), viewport);
        let paragraph = Paragraph::new(lines).block(block).scroll((scroll, 0));
        frame.render_widget(paragraph, modal_area);
    }

    fn render_theme_picker_modal(&self, frame: &mut Frame, area: Rect) {
        let themes = ThemeId::all();
        let width = 56.min(area.width.saturating_sub(4)).max(24);
        let height = (themes.len() as u16 + 5)
            .min(area.height.saturating_sub(2))
            .max(6);
        let x = (area.width.saturating_sub(width)) / 2;
        let y = (area.height.saturating_sub(height)) / 2;
        let modal_area = Rect::new(x, y, width, height);

        frame.render_widget(Clear, modal_area);

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::primary_dark()))
            .style(Style::default().bg(Theme::dark_bg()))
            .title(Span::styled(
                " Select Theme ",
                Style::default()
                    .fg(Theme::text_bright())
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Span::styled(
                " [Up/Down/j/k] Navigate | [Enter] Apply | [Esc] Close ",
                Style::default().fg(Theme::text_dim()),
            ));

        let mut lines = vec![Line::raw("")];
        for (idx, id) in themes.iter().copied().enumerate() {
            let is_focused = idx == self.theme_picker_index;
            let is_active = id == Theme::current();
            let cursor = if is_focused { " > " } else { "   " };
            let badge = if is_active { " [active]" } else { "" };
            let row_bg = if is_focused {
                Theme::hover_bg()
            } else {
                Theme::dark_bg()
            };
            lines.push(Line::from(vec![
                Span::styled(
                    cursor,
                    Style::default()
                        .fg(Theme::preview_primary(id))
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    format!("{:<14}", id.label()),
                    Style::default()
                        .fg(if is_focused {
                            Theme::text_bright()
                        } else {
                            Theme::text_main()
                        })
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    id.slug(),
                    Style::default().fg(Theme::preview_primary(id)).bg(row_bg),
                ),
                Span::styled(
                    badge,
                    Style::default()
                        .fg(Theme::success())
                        .bg(row_bg)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));
        }

        let paragraph = Paragraph::new(lines).block(block);
        frame.render_widget(paragraph, modal_area);
    }

    fn render_input(&self, frame: &mut Frame, area: Rect) {
        let is_paused = self.is_paused.load(Ordering::SeqCst);

        let border_color = if is_paused {
            Theme::warning()
        } else if self.agent_status != AgentStatus::Idle {
            Theme::border_muted()
        } else {
            Theme::border_active()
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color))
            .style(Style::default().bg(Theme::input_bg()));

        // Build display lines for input
        let mut display_lines: Vec<Line> = Vec::new();
        let raw_lines: Vec<&str> = if self.input_buffer.is_empty() {
            vec![""]
        } else {
            self.input_buffer.split('\n').collect()
        };

        for (idx, line_str) in raw_lines.iter().enumerate() {
            let prefix = if idx == 0 {
                Span::styled(
                    " ❯ ",
                    Style::default()
                        .fg(Theme::primary())
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Span::styled("   ", Style::default().fg(Theme::text_dim()))
            };
            display_lines.push(Line::from(vec![
                prefix,
                Span::styled(
                    mask_inline_key_command(line_str),
                    Style::default().fg(Theme::text_bright()),
                ),
            ]));
        }

        let paragraph = Paragraph::new(display_lines).block(block);
        frame.render_widget(paragraph, area);

        // Set visual terminal cursor
        let (curr_line, curr_col, _) = self.cursor_to_line_col();
        let max_inner_height = area.height.saturating_sub(2);
        let visible_line = (curr_line as u16).min(max_inner_height.saturating_sub(1));
        let cursor_x = (area.x + 4 + curr_col as u16).min(area.x + area.width.saturating_sub(2));
        let cursor_y = area.y + 1 + visible_line;

        if cursor_x < area.x + area.width - 1 && cursor_y < area.y + area.height - 1 {
            frame.set_cursor_position((cursor_x, cursor_y));
        }
    }
}

/// Accurately wrap a ratatui Line into multiple Lines that each fit within max_width.
/// Preserves span styles, splits words cleanly, and breaks extra long tokens without loss.
pub fn wrap_line(line: Line<'static>, max_width: usize) -> Vec<Line<'static>> {
    if max_width <= 2 || line.spans.is_empty() {
        return vec![line];
    }

    let total_width: usize = line
        .spans
        .iter()
        .map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
        .sum();
    if total_width <= max_width {
        return vec![line];
    }

    let mut result: Vec<Line<'static>> = Vec::new();
    let mut current_spans: Vec<Span<'static>> = Vec::new();
    let mut current_width: usize = 0;

    for span in line.spans {
        let style = span.style;
        let text = span.content.into_owned();

        let chars: Vec<char> = text.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let is_space = chars[i].is_whitespace();
            let mut j = i;
            while j < chars.len() && chars[j].is_whitespace() == is_space {
                j += 1;
            }
            let chunk: String = chars[i..j].iter().collect();
            let chunk_width = unicode_width::UnicodeWidthStr::width(chunk.as_str());

            if current_width + chunk_width <= max_width {
                current_spans.push(Span::styled(chunk, style));
                current_width += chunk_width;
            } else if !is_space && current_width > 0 {
                result.push(Line::from(std::mem::take(&mut current_spans)));
                current_width = 0;

                if chunk_width <= max_width {
                    current_spans.push(Span::styled(chunk, style));
                    current_width = chunk_width;
                } else {
                    for ch in chunk.chars() {
                        let ch_w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                        if current_width + ch_w > max_width && !current_spans.is_empty() {
                            result.push(Line::from(std::mem::take(&mut current_spans)));
                            current_width = 0;
                        }
                        current_spans.push(Span::styled(ch.to_string(), style));
                        current_width += ch_w;
                    }
                }
            } else if is_space {
                if !current_spans.is_empty() {
                    result.push(Line::from(std::mem::take(&mut current_spans)));
                    current_width = 0;
                }
            } else {
                for ch in chunk.chars() {
                    let ch_w = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
                    if current_width + ch_w > max_width && !current_spans.is_empty() {
                        result.push(Line::from(std::mem::take(&mut current_spans)));
                        current_width = 0;
                    }
                    current_spans.push(Span::styled(ch.to_string(), style));
                    current_width += ch_w;
                }
            }
            i = j;
        }
    }

    if !current_spans.is_empty() {
        result.push(Line::from(current_spans));
    }

    if result.is_empty() {
        vec![Line::raw("")]
    } else {
        result
    }
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn blend_rgb(from: Color, to: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let (Color::Rgb(r1, g1, b1), Color::Rgb(r2, g2, b2)) = (from, to) else {
        return if t >= 0.5 { to } else { from };
    };
    let mix = |a: u8, b: u8| -> u8 { (a as f32 + (b as f32 - a as f32) * t).round() as u8 };
    Color::Rgb(mix(r1, r2), mix(g1, g2), mix(b1, b2))
}

/// Brightness of one glyph under a highlight that travels across `len` characters.
fn shimmer_amount(index: usize, len: usize, phase_ms: u128) -> f32 {
    let len = len.max(1) as f32;
    let travel = len + 3.0;
    let head = ((phase_ms % SHIMMER_PERIOD_MS) as f32 / SHIMMER_PERIOD_MS as f32) * travel - 1.5;
    let dist = (index as f32 - head).abs();
    smoothstep(1.0 - dist / 2.2)
}

fn shimmer_spans(
    text: &str,
    phase_ms: u128,
    dim: Color,
    bright: Color,
    bg: Option<Color>,
    bold: bool,
) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    chars
        .into_iter()
        .enumerate()
        .map(|(index, ch)| {
            let mut style =
                Style::default().fg(blend_rgb(dim, bright, shimmer_amount(index, len, phase_ms)));
            if let Some(bg) = bg {
                style = style.bg(bg);
            }
            if bold {
                style = style.add_modifier(Modifier::BOLD);
            }
            Span::styled(ch.to_string(), style)
        })
        .collect()
}

fn pulse_level(phase_ms: u128, index: usize) -> (char, f32) {
    let wave = ((phase_ms as f32 / 160.0) + index as f32 * 0.85).sin();
    let height = (wave + 1.0) * 0.5;
    let idx = (height * (BAR_LEVELS.len() - 1) as f32).round() as usize;
    (BAR_LEVELS[idx.min(BAR_LEVELS.len() - 1)], height)
}

fn pulse_chars(phase_ms: u128, cells: usize) -> String {
    (0..cells)
        .map(|index| pulse_level(phase_ms, index).0)
        .collect()
}

fn pulse_spans(phase_ms: u128, cells: usize, dim: Color, bright: Color) -> Vec<Span<'static>> {
    (0..cells)
        .map(|index| {
            let (ch, height) = pulse_level(phase_ms, index);
            Span::styled(
                ch.to_string(),
                Style::default().fg(blend_rgb(dim, bright, 0.25 + height * 0.75)),
            )
        })
        .collect()
}

fn format_elapsed(elapsed: Duration) -> Option<String> {
    let secs = elapsed.as_secs();
    if secs == 0 {
        None
    } else if secs < 60 {
        Some(format!("{secs}s"))
    } else {
        Some(format!("{}m {:02}s", secs / 60, secs % 60))
    }
}

fn push_thinking_line(lines: &mut Vec<Line<'static>>, phase_ms: u128, elapsed: Option<&str>) {
    let mut spans = vec![Span::raw("  ")];
    spans.extend(pulse_spans(
        phase_ms,
        5,
        Theme::text_dim(),
        Theme::primary_light(),
    ));
    spans.push(Span::raw("  "));
    spans.extend(shimmer_spans(
        "Thinking",
        phase_ms,
        Theme::text_dim(),
        Theme::primary_light(),
        None,
        false,
    ));
    if let Some(elapsed) = elapsed {
        spans.push(Span::styled(
            format!("  {elapsed}"),
            Style::default().fg(Theme::text_dim()),
        ));
    }
    lines.push(Line::from(spans));
    lines.push(Line::raw(""));
}

fn push_tool_line(
    lines: &mut Vec<Line<'static>>,
    name: &str,
    phase_ms: u128,
    elapsed: Option<&str>,
) {
    let mut spans = vec![Span::styled("  ◆ ", Style::default().fg(Theme::primary()))];
    spans.extend(shimmer_spans(
        name,
        phase_ms,
        Theme::text_dim(),
        Theme::text_bright(),
        None,
        false,
    ));
    spans.push(Span::raw("  "));
    spans.extend(pulse_spans(phase_ms, 4, Theme::text_dim(), Theme::info()));
    if let Some(elapsed) = elapsed {
        spans.push(Span::styled(
            format!("  {elapsed}"),
            Style::default().fg(Theme::text_dim()),
        ));
    }
    lines.push(Line::from(spans));
    lines.push(Line::raw(""));
}

/// Caret that stays one cell wide and dims instead of disappearing.
fn writing_caret(phase_ms: u128) -> Span<'static> {
    let bright = (phase_ms / 420) % 2 == 0;
    let color = if bright {
        Theme::primary_light()
    } else {
        Theme::text_dim()
    };
    Span::styled("▌", Style::default().fg(color).add_modifier(Modifier::BOLD))
}

fn snap_to_char_boundary(content: &str, index: usize) -> usize {
    if index >= content.len() {
        return content.len();
    }
    if content.is_char_boundary(index) {
        return index;
    }
    content
        .char_indices()
        .map(|(i, _)| i)
        .find(|i| *i >= index)
        .unwrap_or(content.len())
}

struct RevealPace {
    chars_per_sec: u128,
    cap_chars: usize,
}

/// Short replies step a few characters at a time. Long replies catch up.
fn reveal_pace(remaining_bytes: usize) -> RevealPace {
    if remaining_bytes > 1_800 {
        RevealPace {
            chars_per_sec: 2_200,
            cap_chars: 48,
        }
    } else if remaining_bytes > 600 {
        RevealPace {
            chars_per_sec: 900,
            cap_chars: 18,
        }
    } else {
        RevealPace {
            chars_per_sec: 280,
            cap_chars: 6,
        }
    }
}

fn advance_displayed(content: &str, displayed: usize, elapsed_ms: u128) -> usize {
    let displayed = snap_to_char_boundary(content, displayed);
    if displayed >= content.len() || elapsed_ms == 0 {
        return displayed;
    }
    let pace = reveal_pace(content.len() - displayed);
    let mut count = (elapsed_ms.saturating_mul(pace.chars_per_sec) / 1_000) as usize;
    if count == 0 {
        count = 1;
    }
    count = count.min(pace.cap_chars);

    let mut target = displayed;
    let mut taken = 0;
    for ch in content[displayed..].chars() {
        if taken >= count {
            break;
        }
        target += ch.len_utf8();
        taken += 1;
    }

    let mut word_chars = 0;
    let mut word_bytes = 0;
    for ch in content[target..].chars() {
        if ch.is_whitespace() {
            break;
        }
        word_chars += 1;
        word_bytes += ch.len_utf8();
        if word_chars > WORD_SNAP_CHARS {
            word_bytes = 0;
            break;
        }
    }
    if (1..=WORD_SNAP_CHARS).contains(&word_chars) {
        target += word_bytes;
    }
    target.min(content.len())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bracketed_paste_and_multiline_cursor() {
        let storage = Arc::new(storage::Storage::open(":memory:").unwrap());
        let graph = Arc::new(graph::CodebaseGraph::new(storage.clone()));
        let mut session = ReplSession {
            config: cudots_core::Config::default(),
            config_path: std::env::temp_dir().join("cudots_test_repl_paste.json"),
            storage,
            graph,
            provider_name: "test".to_string(),
            model: "test".to_string(),
            provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
            tools: Vec::new(),
            guard: Arc::new(
                safety::WorkspaceGuard::new(
                    std::path::PathBuf::from("."),
                    safety::PermissionLevel::WorkspaceWrite,
                )
                .unwrap(),
            ),
            tracker: observability::TokenTracker::new(0.0, 0.0),
            messages: Vec::new(),
            chat_entries: Vec::new(),
            message_queue: VecDeque::new(),
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index: 0,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models: Vec::new(),
            provider_modal: None,
            login_modal: None,
            active_worker_provider: Arc::new(RwLock::new(ActiveWorkerProvider {
                provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
                provider_name: "test".to_string(),
                model: "test".to_string(),
            })),
        };

        // 1. Test multi-line bracketed paste
        let pasted_text = "fn example() {\n    let a = 1;\n    println!(\"{}\", a);\n}".to_string();
        session.handle_paste(pasted_text);

        // Verify buffer has complete pasted code intact with newlines
        assert_eq!(
            session.input_buffer,
            "fn example() {\n    let a = 1;\n    println!(\"{}\", a);\n}"
        );
        assert_eq!(
            session.cursor_position,
            session.input_buffer.chars().count()
        );

        // 2. Test cursor_to_line_col
        let (line, col, line_starts) = session.cursor_to_line_col();
        assert_eq!(line, 3);
        assert_eq!(col, 1);
        assert_eq!(line_starts.len(), 4);

        // 3. Test cursor positioning at start of second line
        session.cursor_position = line_starts[1];
        let (line2, col2, _) = session.cursor_to_line_col();
        assert_eq!(line2, 1);
        assert_eq!(col2, 0);

        // 4. Test paste with Windows CRLF newlines
        session.input_buffer.clear();
        session.cursor_position = 0;
        session.handle_paste("line1\r\nline2\r\nline3".to_string());
        assert_eq!(session.input_buffer, "line1\nline2\nline3");
        assert_eq!(session.cursor_position, 17);
    }

    #[test]
    fn test_active_worker_provider_sync_on_switch() {
        std::env::set_var("CUDOTS_CONFIG_PATH", "/tmp/cudots_test_repl_config.json");
        let storage = Arc::new(storage::Storage::open(":memory:").unwrap());
        let graph = Arc::new(graph::CodebaseGraph::new(storage.clone()));
        let mut session = ReplSession {
            config: cudots_core::Config {
                gemini_api_key: Some("key-gemini".to_string()),
                openrouter_api_key: Some("key-openrouter".to_string()),
                ..Default::default()
            },
            config_path: std::env::temp_dir().join("cudots_test_repl_sync.json"),
            storage,
            graph,
            provider_name: "gemini".to_string(),
            model: "gemini-3.1-flash-lite".to_string(),
            provider: Arc::new(providers::gemini::GeminiProvider::new(
                "key-gemini".to_string(),
            )),
            tools: Vec::new(),
            guard: Arc::new(
                safety::WorkspaceGuard::new(
                    std::path::PathBuf::from("."),
                    safety::PermissionLevel::WorkspaceWrite,
                )
                .unwrap(),
            ),
            tracker: observability::TokenTracker::new(0.0, 0.0),
            messages: Vec::new(),
            chat_entries: Vec::new(),
            message_queue: VecDeque::new(),
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index: 0,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models: Vec::new(),
            provider_modal: None,
            login_modal: None,
            active_worker_provider: Arc::new(RwLock::new(ActiveWorkerProvider {
                provider: Arc::new(providers::gemini::GeminiProvider::new(
                    "key-gemini".to_string(),
                )),
                provider_name: "gemini".to_string(),
                model: "gemini-3.1-flash-lite".to_string(),
            })),
        };

        // 1. Initial state
        {
            let lock = session.active_worker_provider.read().unwrap();
            assert_eq!(lock.provider_name, "gemini");
            assert_eq!(lock.model, "gemini-3.1-flash-lite");
        }

        // 2. Switch model
        session.update_active_model("gemini-2.5-pro".to_string());
        assert_eq!(session.model, "gemini-2.5-pro");
        {
            let lock = session.active_worker_provider.read().unwrap();
            assert_eq!(lock.model, "gemini-2.5-pro");
        }

        // 3. Switch provider via switch_to_model
        let chosen = crate::model_picker::ModelOption {
            provider: "openrouter".to_string(),
            model_id: "anthropic/claude-sonnet-5.5".to_string(),
            description: "Coding model".to_string(),
            is_configured: true,
        };
        session.switch_to_model(&chosen);
        assert_eq!(session.provider_name, "openrouter");
        assert_eq!(session.model, "anthropic/claude-sonnet-5.5");
        {
            let lock = session.active_worker_provider.read().unwrap();
            assert_eq!(lock.provider_name, "openrouter");
            assert_eq!(lock.model, "anthropic/claude-sonnet-5.5");
        }
    }

    #[test]
    fn test_wrap_line_behavior() {
        use ratatui::style::Style;

        // 1. Line shorter than max_width stays 1 line
        let short_line = Line::from(vec![
            Span::styled("Hello ", Style::default()),
            Span::styled("world!", Style::default()),
        ]);
        let wrapped = wrap_line(short_line, 40);
        assert_eq!(wrapped.len(), 1);

        // 2. Line exceeding max_width wraps cleanly
        let long_line = Line::from(vec![Span::styled(
            "The quick brown fox jumps over the lazy dog and runs through the forest.",
            Style::default(),
        )]);
        let wrapped2 = wrap_line(long_line, 20);
        assert!(wrapped2.len() >= 4);
        for l in &wrapped2 {
            let width: usize = l
                .spans
                .iter()
                .map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
                .sum();
            assert!(width <= 20, "Line width {} exceeded max_width 20", width);
        }

        // 3. Very long single token (e.g. long URL or filepath) gets split without truncation
        let token_line = Line::from(vec![Span::styled(
            "https://github.com/very/long/repository/path/with/lots/of/slashes/and/segments",
            Style::default(),
        )]);
        let wrapped3 = wrap_line(token_line, 25);
        assert!(wrapped3.len() >= 3);
        for l in &wrapped3 {
            let width: usize = l
                .spans
                .iter()
                .map(|s| unicode_width::UnicodeWidthStr::width(s.content.as_ref()))
                .sum();
            assert!(
                width <= 25,
                "Token line width {} exceeded max_width 25",
                width
            );
        }

        // 4. Empty line returns single empty line
        let empty_line = Line::raw("");
        let wrapped4 = wrap_line(empty_line, 40);
        assert_eq!(wrapped4.len(), 1);
    }

    #[test]
    fn test_viewport_scrolling_math() {
        let lines_count: usize = 50;
        let inner_height: usize = 20;
        let max_scroll = lines_count - inner_height; // 30

        // Auto-scroll on: should lock to max_scroll
        let mut auto_scroll = true;
        let mut scroll_offset: usize = 0;
        let current_scroll = if auto_scroll {
            scroll_offset = max_scroll;
            max_scroll
        } else {
            scroll_offset
        };
        assert_eq!(current_scroll, 30);
        assert_eq!(scroll_offset, 30);

        // Scroll up by 5: auto-scroll turns off
        auto_scroll = false;
        scroll_offset = scroll_offset.saturating_sub(5); // 25
        let current_scroll_up = if auto_scroll {
            max_scroll
        } else {
            scroll_offset
        };
        assert_eq!(current_scroll_up, 25);

        // Scroll down past max_scroll: auto-scroll re-engages
        scroll_offset = scroll_offset.saturating_add(10); // 35 >= 30
        let current_scroll_down = if auto_scroll {
            max_scroll
        } else if scroll_offset >= max_scroll {
            auto_scroll = true;
            scroll_offset = max_scroll;
            max_scroll
        } else {
            scroll_offset
        };
        assert_eq!(current_scroll_down, 30);
        assert_eq!(auto_scroll, true);
        assert_eq!(scroll_offset, 30);
    }
    #[test]
    fn test_apply_provider_key_openai() {
        let test_config_path = std::env::temp_dir().join("cudots_test_apply_key_config.json");
        let storage = Arc::new(storage::Storage::open(":memory:").unwrap());
        let graph = Arc::new(graph::CodebaseGraph::new(storage.clone()));
        let mut session = ReplSession {
            config: cudots_core::Config::default(),
            config_path: test_config_path.clone(),
            storage,
            graph,
            provider_name: "gemini".to_string(),
            model: "gemini-3.1-flash-lite".to_string(),
            provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
            tools: Vec::new(),
            guard: Arc::new(
                safety::WorkspaceGuard::new(
                    std::path::PathBuf::from("."),
                    safety::PermissionLevel::WorkspaceWrite,
                )
                .unwrap(),
            ),
            tracker: observability::TokenTracker::new(0.0, 0.0),
            messages: Vec::new(),
            chat_entries: Vec::new(),
            message_queue: VecDeque::new(),
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index: 0,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models: Vec::new(),
            provider_modal: None,
            login_modal: None,
            active_worker_provider: Arc::new(RwLock::new(ActiveWorkerProvider {
                provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
                provider_name: "gemini".to_string(),
                model: "gemini-3.1-flash-lite".to_string(),
            })),
        };

        // Open modal
        session.open_provider_modal();
        assert!(session.provider_modal.is_some());
        assert_eq!(
            session.provider_modal.as_ref().unwrap().step,
            ProviderConfigStep::SelectProvider
        );

        // Apply OpenAI key directly
        session.apply_provider_key("openai", "sk-test-secret-key-12345");
        assert_eq!(
            session.config.openai_api_key.as_deref(),
            Some("sk-test-secret-key-12345")
        );
        assert_eq!(session.provider_name, "openai");
        assert_eq!(session.model, "gpt-4o");
        assert!(session.provider_modal.is_none());

        {
            let lock = session.active_worker_provider.read().unwrap();
            assert_eq!(lock.provider_name, "openai");
            assert_eq!(lock.model, "gpt-4o");
        }
    }
    #[test]
    fn test_apply_account_login_flow() {
        let test_config_path = std::env::temp_dir().join("cudots_test_account_login_config.json");
        let storage = Arc::new(storage::Storage::open(":memory:").unwrap());
        let graph = Arc::new(graph::CodebaseGraph::new(storage.clone()));
        let mut session = ReplSession {
            config: cudots_core::Config::default(),
            config_path: test_config_path.clone(),
            storage,
            graph,
            provider_name: "gemini".to_string(),
            model: "gemini-3.1-flash-lite".to_string(),
            provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
            tools: Vec::new(),
            guard: Arc::new(
                safety::WorkspaceGuard::new(
                    std::path::PathBuf::from("."),
                    safety::PermissionLevel::WorkspaceWrite,
                )
                .unwrap(),
            ),
            tracker: observability::TokenTracker::new(0.0, 0.0),
            messages: Vec::new(),
            chat_entries: Vec::new(),
            message_queue: VecDeque::new(),
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index: 0,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models: Vec::new(),
            provider_modal: None,
            login_modal: None,
            active_worker_provider: Arc::new(RwLock::new(ActiveWorkerProvider {
                provider: Arc::new(providers::gemini::GeminiProvider::new("test".to_string())),
                provider_name: "gemini".to_string(),
                model: "gemini-3.1-flash-lite".to_string(),
            })),
        };

        // 1. Open account login modal
        session.open_login_modal();
        assert!(session.login_modal.is_some());
        assert_eq!(
            session.login_modal.as_ref().unwrap().step,
            AccountLoginStep::SelectProvider
        );

        // 2. Sign in with ChatGPT / OpenAI account
        session.apply_account_login("openai", "chatgpt_oauth_access_token_abc");
        assert_eq!(
            session.config.openai_api_key.as_deref(),
            Some("chatgpt_oauth_access_token_abc")
        );
        assert_eq!(session.config.openai_auth_type.as_deref(), Some("oauth"));
        assert_eq!(session.provider_name, "openai");
        assert_eq!(session.model, "gpt-4o");
        assert!(session.login_modal.is_none());

        {
            let lock = session.active_worker_provider.read().unwrap();
            assert_eq!(lock.provider_name, "openai");
            assert_eq!(lock.model, "gpt-4o");
        }
    }
    #[test]
    fn test_key_persists_across_sessions_and_merges() {
        let test_config_path = std::env::temp_dir().join("cudots_test_key_persists.json");
        std::env::set_var("CUDOTS_CONFIG_PATH", &test_config_path);

        // Pre-populate with existing mistral key
        let mut initial_config = cudots_core::Config::default();
        initial_config.mistral_api_key = Some("existing_mistral_key".to_string());
        initial_config.default_provider = Some("mistral".to_string());
        initial_config.save_to(&test_config_path).unwrap();

        let storage = Arc::new(storage::Storage::open(":memory:").unwrap());
        let graph = Arc::new(graph::CodebaseGraph::new(storage.clone()));
        let mut session = ReplSession {
            config: cudots_core::Config::load_from_file(&test_config_path).unwrap(),
            config_path: test_config_path.clone(),
            storage,
            graph,
            provider_name: "mistral".to_string(),
            model: "codestral-latest".to_string(),
            provider: Arc::new(providers::mistral::MistralProvider::new(
                "existing_mistral_key".to_string(),
            )),
            tools: Vec::new(),
            guard: Arc::new(
                safety::WorkspaceGuard::new(
                    std::path::PathBuf::from("."),
                    safety::PermissionLevel::WorkspaceWrite,
                )
                .unwrap(),
            ),
            tracker: observability::TokenTracker::new(0.0, 0.0),
            messages: Vec::new(),
            chat_entries: Vec::new(),
            message_queue: VecDeque::new(),
            streaming_response: None,
            input_buffer: String::new(),
            cursor_position: 0,
            history: Vec::new(),
            history_index: None,
            agent_status: AgentStatus::Idle,
            is_paused: Arc::new(AtomicBool::new(false)),
            scroll_offset: 0,
            auto_scroll: true,
            status_since: Instant::now(),
            show_model_picker: false,
            model_picker_index: 0,
            model_filter: String::new(),
            model_catalog_rx: None,
            model_catalog_note: String::new(),
            model_catalog_fresh: false,
            show_theme_picker: false,
            theme_picker_index: 0,
            configured_models: Vec::new(),
            provider_modal: None,
            login_modal: None,
            active_worker_provider: Arc::new(RwLock::new(ActiveWorkerProvider {
                provider: Arc::new(providers::mistral::MistralProvider::new(
                    "existing_mistral_key".to_string(),
                )),
                provider_name: "mistral".to_string(),
                model: "codestral-latest".to_string(),
            })),
        };

        // User provides openrouter key inside TUI
        session.apply_provider_key("openrouter", "sk-or-new-test-key-555");
        assert_eq!(
            session.config.openrouter_api_key.as_deref(),
            Some("sk-or-new-test-key-555")
        );
        assert_eq!(session.provider_name, "openrouter");
        assert_eq!(session.model, "anthropic/claude-sonnet-5.5");

        // Simulate next session starting up from scratch
        let next_session_config = cudots_core::Config::load_from_file(&test_config_path).unwrap();
        // 1. The new key is persisted
        assert_eq!(
            next_session_config.openrouter_api_key.as_deref(),
            Some("sk-or-new-test-key-555")
        );
        // 2. The existing key was NOT deleted or overwritten
        assert_eq!(
            next_session_config.mistral_api_key.as_deref(),
            Some("existing_mistral_key")
        );
        // 3. The newly activated provider and model are preserved as defaults
        assert_eq!(
            next_session_config.default_provider.as_deref(),
            Some("openrouter")
        );
        assert_eq!(
            next_session_config.default_model.as_deref(),
            Some("anthropic/claude-sonnet-5.5")
        );
    }

    #[test]
    fn pulse_bar_keeps_its_width_and_moves() {
        let start = pulse_chars(0, 5);
        let later = pulse_chars(500, 5);
        assert_eq!(start.chars().count(), 5);
        assert_eq!(later.chars().count(), 5);
        assert_ne!(start, later);
        for ch in start.chars().chain(later.chars()) {
            assert!(BAR_LEVELS.contains(&ch), "unexpected pulse glyph {ch}");
        }
    }

    #[test]
    fn shimmer_highlight_travels_across_the_label() {
        assert!(shimmer_amount(6, 12, 700) > 0.95);
        assert_eq!(shimmer_amount(0, 12, 700), 0.0);
        assert!(shimmer_amount(0, 12, 0) > shimmer_amount(8, 12, 0));
    }

    #[test]
    fn blend_rgb_midpoint_mixes_each_channel() {
        assert_eq!(
            blend_rgb(Color::Rgb(0, 0, 0), Color::Rgb(100, 50, 0), 0.5),
            Color::Rgb(50, 25, 0)
        );
    }

    #[test]
    fn elapsed_label_stays_quiet_until_a_full_second() {
        assert_eq!(format_elapsed(Duration::from_millis(900)), None);
        assert_eq!(
            format_elapsed(Duration::from_secs(4)),
            Some("4s".to_string())
        );
        assert_eq!(
            format_elapsed(Duration::from_secs(75)),
            Some("1m 15s".to_string())
        );
    }

    #[test]
    fn reveal_steps_on_char_boundaries_and_catches_up() {
        assert_eq!(advance_displayed("hello", 2, 0), 2);

        let word = "héllo world";
        let snapped = advance_displayed(word, 0, 8);
        assert!(word.is_char_boundary(snapped));
        assert_eq!(&word[..snapped], "héllo");

        let token = "abcdefghij rest";
        assert_eq!(&token[..advance_displayed(token, 0, 20)], "abcde");

        let long = "a".repeat(3_000);
        let short = "a".repeat(80);
        assert!(advance_displayed(&long, 0, 40) > advance_displayed(&short, 0, 40));
        assert_eq!(advance_displayed("hi", 0, 10_000), 2);
    }
}

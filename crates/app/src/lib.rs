//! Application logic with no user interface in it.
//!
//! The window (`crates/gui`) only talks to [`Session`]. This file is the
//! contract between the two. Public signatures may be extended, but not
//! removed or changed.

mod commands;
mod models;
mod provider_setup;
mod recents;
mod secrets;
mod theme;
mod worker;

use cudots_core::Config;
use graph::CodebaseGraph;
use indexer::{IndexStats, Indexer};
use provider_setup::{ActiveProvider, ConfigSource, NOT_CONFIGURED, NO_MODEL};
use safety::{PermissionLevel, WorkspaceGuard};
use secrets::Secrets;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use storage::Storage;
use tokio::runtime::Runtime;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use worker::{crash_message, Controls, Event, PendingApproval, Worker};

pub use observability::UsageSummary;
pub use recents::{forget_project, recent_projects, remember_project};

/// The saved theme slug, for use before a session is open.
pub fn saved_theme() -> String {
    theme::from_saved(ConfigSource::User.load().theme.as_deref()).to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    User,
    /// The model's reply, written in Markdown.
    Assistant,
    Tool,
    System,
    Queued,
    Error,
}

/// One item in the conversation view.
#[derive(Debug, Clone)]
pub struct Entry {
    pub kind: EntryKind,
    pub content: String,
    /// Local time, `HH:MM:SS`.
    pub timestamp: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Idle,
    Reasoning,
    ExecutingTool(String),
    /// A command waits for [`Session::answer_approval`].
    AwaitingApproval,
    Paused,
}

/// A shell command the agent wants to run, shown to the user for a decision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalRequest {
    pub command: String,
    /// Why the safety policy did not let it run on its own.
    pub reason: String,
}

pub struct ProviderChoice {
    pub id: &'static str,
    pub name: &'static str,
    pub default_model: &'static str,
    /// Web page where the user creates an API key.
    pub key_url: &'static str,
}

pub const PROVIDERS: &[ProviderChoice] = &[
    ProviderChoice {
        id: "openai",
        name: "OpenAI / ChatGPT",
        default_model: "gpt-4o",
        key_url: "https://platform.openai.com/api-keys",
    },
    ProviderChoice {
        id: "gemini",
        name: "Google Gemini",
        default_model: "gemini-3.1-flash-lite",
        key_url: "https://aistudio.google.com/apikey",
    },
    ProviderChoice {
        id: "openrouter",
        name: "OpenRouter",
        default_model: "anthropic/claude-sonnet-5.5",
        key_url: "https://openrouter.ai/keys",
    },
    ProviderChoice {
        id: "mistral",
        name: "Mistral AI",
        default_model: "codestral-latest",
        key_url: "https://console.mistral.ai/api-keys",
    },
];

#[derive(Debug, Clone, PartialEq)]
pub struct ModelOption {
    pub provider: String,
    pub model_id: String,
    pub label: String,
}

/// A slash command the user can type.
pub struct Command {
    pub name: &'static str,
    pub description: &'static str,
}

/// One user session in one project folder. It runs the agent on its own
/// background runtime, so the caller needs no async code. Call [`Session::poll`]
/// regularly to receive results.
pub struct Session {
    entries: Vec<Entry>,
    models: Vec<ModelOption>,
    usage: UsageSummary,

    /// Absolute path of the workspace folder.
    root: String,
    config_source: ConfigSource,
    config: Config,
    secrets: Secrets,
    storage: Arc<Storage>,
    graph: Arc<CodebaseGraph>,

    provider_name: String,
    model: String,
    active: Arc<RwLock<Option<ActiveProvider>>>,

    /// Prompts waiting for the agent.
    queue: VecDeque<String>,
    /// What the running turn is doing. `None` when no turn is running.
    turn: Option<Status>,
    /// The command the running turn waits on, if any.
    approval: Option<PendingApproval>,
    controls: Arc<Controls>,

    indexing: Arc<watch::Sender<bool>>,
    loading_models: bool,
    /// Increases when keys change, so that an older model list is ignored.
    models_generation: u64,
    models_note: String,
    /// Set by direct calls, so that the next poll reports a change.
    changed: bool,

    prompt_tx: mpsc::UnboundedSender<String>,
    events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    worker: JoinHandle<()>,
    /// Present until the session is dropped.
    runtime: Option<Runtime>,
}

/// How long to wait for the providers to list their models.
const MODEL_LIST_TIMEOUT: Duration = Duration::from_secs(30);

impl Session {
    /// Makes `workspace` the current directory, opens its graph and loads settings.
    pub fn open(workspace: &Path) -> anyhow::Result<Self> {
        std::env::set_current_dir(workspace)
            .map_err(|e| anyhow::anyhow!("Could not open folder {}: {}", workspace.display(), e))?;
        // Absolute, so that background work of this session stays in this folder
        // even if another project is opened later.
        let root = std::env::current_dir()?;
        let root = root.to_str().ok_or_else(|| {
            anyhow::anyhow!("The folder path is not valid UTF-8: {}", root.display())
        })?;
        Self::start(root.to_string(), ConfigSource::User)
    }

    fn start(root: String, config_source: ConfigSource) -> anyhow::Result<Self> {
        let config = config_source.load();

        let cudots_dir = Path::new(&root).join(".cudots");
        std::fs::create_dir_all(&cudots_dir)?;
        let storage = Arc::new(Storage::open(cudots_dir.join("graph.db"))?);
        let graph = Arc::new(CodebaseGraph::new(storage.clone()));
        // Commands outside the read-only allowlist ask the user first.
        let guard = Arc::new(WorkspaceGuard::new(&root, PermissionLevel::WorkspaceWrite)?);

        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let active = Arc::new(RwLock::new(None));
        let controls = Arc::new(Controls::default());
        let indexing = Arc::new(watch::Sender::new(false));
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let (prompt_tx, prompt_rx) = mpsc::unbounded_channel();

        let worker = Worker {
            root: root.clone(),
            config: config_source.clone(),
            active: active.clone(),
            tools: tools::default_tools(),
            graph: graph.clone(),
            storage: storage.clone(),
            guard,
            controls: controls.clone(),
            indexing: indexing.subscribe(),
            events: events_tx.clone(),
        };
        let worker = runtime.spawn(worker.run(prompt_rx));

        let mut secrets = Secrets::default();
        for choice in PROVIDERS {
            if let Some(key) = provider_setup::configured_key(&config, choice.id) {
                secrets.remember(key);
            }
        }

        let mut session = Self {
            entries: Vec::new(),
            models: models::configured_models(&config),
            usage: UsageSummary::default(),
            root,
            config_source,
            config,
            secrets,
            storage,
            graph,
            provider_name: NOT_CONFIGURED.to_string(),
            model: NO_MODEL.to_string(),
            active,
            queue: VecDeque::new(),
            turn: None,
            approval: None,
            controls,
            indexing,
            loading_models: false,
            models_generation: 0,
            models_note: String::new(),
            changed: true,
            prompt_tx,
            events_tx,
            events_rx,
            worker,
            runtime: Some(runtime),
        };

        let startup_problem = session.resolve_startup_provider().err();
        let welcome = format!(
            "AI Coding Assistant | Provider: {} | Model: {}\nType your coding task or /help for options.",
            session.provider_name, session.model
        );
        session.system(welcome);
        if let Some(problem) = startup_problem {
            session.error(problem);
        }
        session.start_index(true);

        Ok(session)
    }

    fn resolve_startup_provider(&mut self) -> Result<(), String> {
        if !self.is_configured() {
            return Ok(());
        }
        let (id, model) = provider_setup::resolve_startup(&self.config)?;
        let key = provider_setup::configured_key(&self.config, id)
            .unwrap_or_default()
            .to_string();
        if let Some(provider) = provider_setup::build_provider(id, key) {
            self.set_active(Some(ActiveProvider {
                provider,
                model: model.clone(),
            }));
            self.provider_name = id.to_string();
            self.model = model;
        }
        Ok(())
    }

    /// Applies finished background work. Returns true if anything visible changed.
    pub fn poll(&mut self) -> bool {
        // Checked before draining, so a result sent just before the worker
        // ended is not mistaken for a lost turn.
        let worker_ended = self.worker.is_finished();
        while let Ok(event) = self.events_rx.try_recv() {
            self.apply(event);
        }
        if worker_ended && self.turn.is_some() {
            self.turn = None;
            self.error("Error: The agent worker stopped. Reopen the project to continue.".into());
        }
        std::mem::take(&mut self.changed)
    }

    fn apply(&mut self, event: Event) {
        self.changed = true;
        match event {
            Event::ToolStart(name) => {
                let name = self.secrets.redact(name);
                self.turn = Some(Status::ExecutingTool(name.clone()));
                self.push(EntryKind::Tool, name);
            }
            Event::ToolDone(failure) => {
                self.turn = Some(Status::Reasoning);
                if let Some(failure) = failure {
                    self.push(EntryKind::Tool, format!("failed: {failure}"));
                }
            }
            Event::Verification { message, running } => {
                self.turn = Some(if running {
                    Status::ExecutingTool("verification".to_string())
                } else {
                    Status::Reasoning
                });
                self.system(format!("Verification: {message}"));
            }
            Event::TurnComplete {
                content,
                usage,
                duration_ms,
            } => {
                self.add_usage(&usage);
                self.push(
                    EntryKind::Assistant,
                    format!(
                        "{}\n\n  [metrics] tokens: {} | cost: ${:.5} USD | time: {:.2}s",
                        content.trim(),
                        usage.prompt_tokens + usage.completion_tokens,
                        usage.estimated_cost_usd,
                        duration_ms as f64 / 1000.0
                    ),
                );
                self.turn = None;
                self.start_next_queued();
            }
            Event::TurnFailed(message) => {
                self.error(format!("Error: {}", message));
                self.turn = None;
                self.start_next_queued();
            }
            Event::Indexed { startup, result } => self.report_index(startup, result),
            Event::ModelsLoaded { generation, result } => {
                if generation != self.models_generation {
                    return;
                }
                self.loading_models = false;
                match result {
                    Ok(loaded) => {
                        if !loaded.models.is_empty() {
                            self.models = loaded.models;
                        }
                        self.models_note = self.secrets.redact(loaded.note.unwrap_or_default());
                    }
                    Err(note) => self.models_note = self.secrets.redact(note),
                }
            }
            Event::CommandOutput(kind, content) => self.push(kind, content),
            Event::ApprovalRequested(request) => {
                self.system(format!(
                    "Approval needed: `{}` ({})",
                    request.command, request.reason
                ));
                self.turn = Some(Status::AwaitingApproval);
                // A turn runs one tool at a time, so a previous request is
                // already answered; replacing it would deny it.
                self.approval = Some(request);
            }
        }
    }

    /// The command waiting for the user's decision, if any.
    pub fn pending_approval(&self) -> Option<ApprovalRequest> {
        self.approval.as_ref().map(|request| ApprovalRequest {
            command: self.secrets.redact(request.command.clone()),
            reason: request.reason.clone(),
        })
    }

    /// Approves or denies the pending command. Does nothing if none is pending.
    pub fn answer_approval(&mut self, approved: bool) {
        let Some(request) = self.approval.take() else {
            return;
        };
        // An error means the turn already ended, so nobody is waiting.
        let _ = request.reply.send(approved);
        self.system(if approved { "Approved." } else { "Denied." }.to_string());
        self.turn = Some(if approved {
            Status::ExecutingTool("execute_command".to_string())
        } else {
            Status::Reasoning
        });
    }

    /// Sends a prompt or slash command. Prompts are queued while the agent is busy.
    pub fn submit(&mut self, text: &str) {
        let line = text.trim();
        if line.is_empty() {
            return;
        }
        if line.starts_with('/') {
            self.run_command_line(line);
        } else {
            self.dispatch_prompt(line.to_string());
        }
    }

    fn dispatch_prompt(&mut self, prompt: String) {
        if !self.is_configured() || self.active_provider().is_none() {
            self.error(
                "No AI provider is configured. Use /key or the settings of this window to add an API key before sending a task."
                    .to_string(),
            );
            return;
        }

        if self.turn.is_some() || self.is_paused() {
            self.queue.push_back(prompt.clone());
            let notice = format!("Queued in buffer (#{}): \"{}\"", self.queue.len(), prompt);
            self.push(EntryKind::Queued, notice);
        } else {
            self.start_turn(prompt);
        }
    }

    fn start_turn(&mut self, prompt: String) {
        self.push(EntryKind::User, prompt.clone());
        if self.prompt_tx.send(prompt).is_ok() {
            self.turn = Some(Status::Reasoning);
        } else {
            self.error("Error: The agent worker stopped. Reopen the project to continue.".into());
        }
    }

    fn start_next_queued(&mut self) {
        if self.turn.is_none() && !self.is_paused() {
            if let Some(prompt) = self.queue.pop_front() {
                self.start_turn(prompt);
            }
        }
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn status(&self) -> Status {
        match &self.turn {
            Some(status) => status.clone(),
            None if self.is_paused() => Status::Paused,
            None => Status::Idle,
        }
    }

    /// Prompts waiting for the agent, oldest first.
    pub fn queue(&self) -> Vec<String> {
        self.queue.iter().cloned().collect()
    }

    pub fn set_paused(&mut self, paused: bool) {
        if self.controls.paused.swap(paused, Ordering::SeqCst) == paused {
            return;
        }
        if paused {
            self.system("[paused] Agent paused. Incoming prompts will be held in message queue. Resume or use /resume to continue.".to_string());
        } else {
            self.system("[active] Agent resumed.".to_string());
            self.start_next_queued();
        }
    }

    pub fn is_paused(&self) -> bool {
        self.controls.paused.load(Ordering::SeqCst)
    }

    /// Clears the conversation view.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.changed = true;
    }

    pub fn commands(&self) -> &'static [Command] {
        commands::COMMANDS
    }

    /// False until at least one API key is saved.
    pub fn is_configured(&self) -> bool {
        PROVIDERS
            .iter()
            .any(|choice| provider_setup::configured_key(&self.config, choice.id).is_some())
    }

    /// The id of the active provider, such as `openai`, or `Not configured`.
    pub fn provider_name(&self) -> &str {
        &self.provider_name
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    /// Saves a key and switches to that provider. The key is never shown in entries.
    ///
    /// If the key cannot be saved, it is still used for this session and the
    /// error is returned.
    pub fn set_api_key(&mut self, provider_id: &str, key: &str) -> Result<(), String> {
        let key = key.trim().to_string();
        if key.is_empty() {
            return Err("API key cannot be empty or whitespace".to_string());
        }
        let Some(choice) = provider_setup::find_provider(provider_id) else {
            // Not repeated, in case a key was passed in the wrong place.
            return Err(
                "Unsupported provider. Supported: openai, gemini, openrouter, mistral".to_string(),
            );
        };

        self.secrets.remember(&key);
        provider_setup::store_key(&mut self.config, choice.id, key.clone());
        let saved = self.activate_provider(choice.id, key, choice.default_model.to_string());
        self.invalidate_model_catalog();
        saved?;

        let notice = format!(
            "Successfully configured API key for '{}' and activated model '{}' (persisted to {}).",
            choice.id,
            choice.default_model,
            self.config_source.path().display()
        );
        self.system(notice);
        Ok(())
    }

    fn invalidate_model_catalog(&mut self) {
        self.models_generation += 1;
        self.loading_models = false;
        self.models_note.clear();
        self.models = models::configured_models(&self.config);
    }

    /// Starts loading the model list in the background.
    pub fn refresh_models(&mut self) {
        if self.loading_models || !self.is_configured() {
            return;
        }
        self.loading_models = true;
        self.changed = true;
        let config = self.config.clone();
        let access_cache = self
            .config_source
            .path()
            .with_file_name("model_access.json");
        let generation = self.models_generation;
        let events = self.events_tx.clone();
        let load = self.runtime().spawn(async move {
            tokio::time::timeout(
                MODEL_LIST_TIMEOUT,
                models::load_configured_models(&config, &access_cache),
            )
            .await
        });
        self.runtime().spawn(async move {
            let result = match load.await {
                Ok(Ok(loaded)) => Ok(loaded),
                Ok(Err(_)) => Err(
                    "Could not load the model list from the provider: the request timed out."
                        .to_string(),
                ),
                Err(e) => Err(format!(
                    "Could not load the model list from the provider. {}",
                    crash_message("The request", e)
                )),
            };
            let _ = events.send(Event::ModelsLoaded { generation, result });
        });
    }

    pub fn models(&self) -> &[ModelOption] {
        &self.models
    }

    pub fn is_loading_models(&self) -> bool {
        self.loading_models
    }

    /// A message about the model list, such as why it could not load.
    pub fn models_note(&self) -> &str {
        &self.models_note
    }

    pub fn select_model(&mut self, provider: &str, model_id: &str) -> Result<(), String> {
        let model_id = model_id.trim();
        if model_id.is_empty() {
            return Err("Model name cannot be empty".to_string());
        }
        let Some(choice) = provider_setup::find_provider(provider) else {
            let message = format!("Unsupported provider: '{provider}'");
            self.error(message.clone());
            return Err(message);
        };

        if choice.id == self.provider_name {
            self.update_active_model(model_id)?;
        } else {
            let Some(key) =
                provider_setup::configured_key(&self.config, choice.id).map(str::to_string)
            else {
                let message = format!(
                    "Cannot switch to provider '{}': API key is not configured.",
                    choice.id
                );
                self.error(message.clone());
                return Err(message);
            };
            self.activate_provider(choice.id, key, model_id.to_string())?;
        }

        let notice = format!(
            "Switched active model to {} ({})",
            self.model, self.provider_name
        );
        self.system(notice);
        Ok(())
    }

    /// Uses this provider and model from the next turn on, and saves the choice.
    fn activate_provider(&mut self, id: &str, key: String, model: String) -> Result<(), String> {
        let Some(provider) = provider_setup::build_provider(id, key) else {
            return Err(format!("Unsupported provider: '{id}'"));
        };
        self.set_active(Some(ActiveProvider {
            provider,
            model: model.clone(),
        }));
        self.provider_name = id.to_string();
        self.model = model.clone();
        self.config.default_provider = Some(id.to_string());
        self.config.default_model = Some(model);
        self.save_config()
    }

    fn update_active_model(&mut self, model: &str) -> Result<(), String> {
        if let Some(mut active) = self.active_provider() {
            active.model = model.to_string();
            self.set_active(Some(active));
        }
        self.model = model.to_string();
        // The saved model belongs to the active provider, which may differ
        // from the saved one if that one had no key at startup.
        if provider_setup::find_provider(&self.provider_name).is_some() {
            self.config.default_provider = Some(self.provider_name.clone());
        }
        self.config.default_model = Some(model.to_string());
        self.save_config()
    }

    fn active_provider(&self) -> Option<ActiveProvider> {
        self.active
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_active(&mut self, active: Option<ActiveProvider>) {
        *self
            .active
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = active;
        self.changed = true;
    }

    /// Saves settings. A failure is also shown in the entries.
    fn save_config(&mut self) -> Result<(), String> {
        self.config
            .save_to(&self.config_source.path())
            .map_err(|e| {
                let message = format!("Failed to save configuration: {}", e);
                self.error(message.clone());
                message
            })
    }

    pub fn usage(&self) -> &UsageSummary {
        &self.usage
    }

    fn add_usage(&mut self, turn: &UsageSummary) {
        let total = &mut self.usage;
        total.prompt_tokens = total.prompt_tokens.saturating_add(turn.prompt_tokens);
        total.completion_tokens = total
            .completion_tokens
            .saturating_add(turn.completion_tokens);
        total.cached_tokens = total.cached_tokens.saturating_add(turn.cached_tokens);
        total.estimated_cost_usd += turn.estimated_cost_usd;
        total.total_turns += turn.total_turns;
        total.tool_calls_executed += turn.tool_calls_executed;
    }

    fn usage_report(&self) -> String {
        let usage = &self.usage;
        format!(
            "Total turns:       {}\n\
             Tools executed:    {}\n\
             Input tokens:      {}\n\
             Output tokens:     {}\n\
             Cached tokens:     {}\n\
             Total tokens:      {}\n\
             Estimated cost:    ${:.5} USD",
            usage.total_turns,
            usage.tool_calls_executed,
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            u64::from(usage.prompt_tokens) + u64::from(usage.completion_tokens),
            usage.estimated_cost_usd
        )
    }

    /// The code graph of the open project. Always `Some` for an open session.
    pub fn graph(&self) -> Option<Arc<CodebaseGraph>> {
        Some(self.graph.clone())
    }

    /// Re-reads the project in the background and reports in the entries.
    pub fn reindex(&mut self) {
        if *self.indexing.borrow() {
            self.system("Indexing is already running.".to_string());
            return;
        }
        self.system("Re-indexing workspace...".to_string());
        self.start_index(false);
    }

    fn start_index(&mut self, startup: bool) {
        self.indexing.send_replace(true);
        let indexer = Indexer::new(self.storage.clone(), self.graph.clone());
        let root = self.root.clone();
        let running = self.indexing.clone();
        let events = self.events_tx.clone();
        let work = self
            .runtime()
            .spawn_blocking(move || indexer.index_workspace(Path::new(&root)));
        self.runtime().spawn(async move {
            let result = match work.await {
                Ok(result) => result.map_err(|e| e.to_string()),
                Err(e) => Err(crash_message("The indexer", e)),
            };
            running.send_replace(false);
            let _ = events.send(Event::Indexed { startup, result });
        });
    }

    fn report_index(&mut self, startup: bool, result: Result<IndexStats, String>) {
        match result {
            Ok(stats) if startup => match self.graph.get_project_overview() {
                Ok(overview) => self.system(format!(
                    "Graph: {} nodes ({} files), {} files updated.",
                    overview.total_nodes, overview.total_files, stats.files_indexed
                )),
                Err(e) => self.error(format!("Could not read the codebase graph: {}", e)),
            },
            Ok(stats) => self.system(format!(
                "[done] Indexing complete: {} scanned, {} indexed, {} nodes, {} edges",
                stats.files_scanned, stats.files_indexed, stats.nodes_created, stats.edges_created
            )),
            Err(e) => self.error(format!("Indexing failed: {}", e)),
        }
    }

    /// Saved theme slug: `night`, `day` or `taffy`.
    pub fn theme(&self) -> &str {
        theme::from_saved(self.config.theme.as_deref())
    }

    pub fn set_theme(&mut self, slug: &str) {
        let Some((slug, label)) = theme::parse(slug) else {
            let message = format!("Unknown theme '{}'.\n{}", slug, theme::list(self.theme()));
            self.error(message);
            return;
        };
        self.config.theme = Some(slug.to_string());
        match self.config.save_to(&self.config_source.path()) {
            Ok(()) => self.system(format!("Theme switched to {}.", label)),
            Err(e) => self.system(format!(
                "Theme switched to {} for this session. Could not save it: {}",
                label, e
            )),
        }
    }

    fn system(&mut self, content: String) {
        self.push(EntryKind::System, content);
    }

    fn error(&mut self, content: String) {
        self.push(EntryKind::Error, content);
    }

    /// Adds an entry, with any known API key masked.
    fn push(&mut self, kind: EntryKind, content: String) {
        self.entries.push(Entry {
            kind,
            content: self.secrets.redact(content),
            timestamp: chrono::Local::now().format("%H:%M:%S").to_string(),
        });
        self.changed = true;
    }

    fn runtime(&self) -> &Runtime {
        self.runtime
            .as_ref()
            .expect("the runtime lives as long as the session")
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.controls.closed.store(true, Ordering::SeqCst);
        // Never wait for background work on the caller's thread.
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
mod tests;

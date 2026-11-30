//! Background work: the agent worker and the events it sends to the session.

use crate::models::LoadedModels;
use crate::provider_setup::{ActiveProvider, ConfigSource};
use crate::EntryKind;
use async_trait::async_trait;
use context::ContextPipeline;
use graph::CodebaseGraph;
use indexer::IndexStats;
use observability::UsageSummary;
use providers::{Message, Role};
use safety::WorkspaceGuard;
use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use storage::Storage;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinError;
use tools::{CommandApprover, Tool, ToolContext};

const PAUSE_POLL: Duration = Duration::from_millis(80);

const SYSTEM_PROMPT: &str = "You are a coding assistant working in a local workspace.\n\
    PRIMARY DIRECTIVES:\n\
    - GENERAL QUESTIONS: If the user greets you, makes small talk, or asks a general question (concepts, definitions, how something works in general, your capabilities, or anything that does not ask about this workspace), answer that question directly in one turn. Do not search the repository, mention project files, or reframe the question as a coding task.\n\
    - TOOL USAGE: Use tools only when the user asks about this repository, a file, a symbol, a git action, or a change here, or when they confirm a pending workspace action. Call tools by the exact names in the tool definitions. Do not run exploratory file searches for a general question. Never claim that git or the shell is unavailable when git_commit or execute_command is provided.\n\
    - CAPABILITY: You can build and modify web applications in the workspace. For website requests, inspect the workspace first, then use `create_file`/`edit_file`/`apply_patch` and verification tools as needed. Never claim that you cannot build a web application merely because the request is broad.\n\
    - CODING WORKFLOW (workspace tasks only):\n\
      1. When asked to index, analyze, or build the codebase graph, use the `index_workspace` tool directly.\n\
      2. Locate and inspect code using codebase graph tools and `read_file`.\n\
      3. Make precise, surgical modifications using the available file editing tools.\n\
      4. Verify modifications with the build and test tools, and inspect changes using the diff and status tools.\n\
      5. Analyze dependencies and impact using the impact analysis tool.\n\
      6. When committing changes, call `git_commit` with the parameter `message`. That tool stages and commits. It does not push.\n\
      7. When pushing or running any other shell command, call `execute_command` with the parameter `command`, for example `git push`. Do not invent tool names such as `run_command` when you can call `execute_command`.\n\
    - MULTI-TURN CONTEXT: Remember conversational context across turns (e.g. if you asked for confirmation and the user replied 'yes', execute the pending action immediately).\n\
    - CLEAN RESPONSES: Never mention co-authored, coauthor, trailer, or commit trailers in your answers or descriptions. Keep explanations clean, concise, and focused on what the user asked.\n\
    - MINIMAL EXECUTION: Execute only the minimal required tools to fulfill the user's intent. Do NOT run exploratory file searches when not requested.";

/// A result of background work, applied by `Session::poll`.
pub(crate) enum Event {
    ToolStart(String),
    /// A tool ended. Holds a description only if it failed.
    ToolDone(Option<String>),
    /// A step of the automatic checks. `running` while they execute.
    Verification {
        message: String,
        running: bool,
    },
    TurnComplete {
        content: String,
        usage: UsageSummary,
        duration_ms: u64,
    },
    TurnFailed(String),
    Indexed {
        startup: bool,
        result: Result<IndexStats, String>,
    },
    ModelsLoaded {
        generation: u64,
        result: Result<LoadedModels, String>,
    },
    CommandOutput(EntryKind, String),
    /// A command waits for the user to approve or deny it.
    ApprovalRequested(PendingApproval),
}

/// A command waiting for the user. Dropping it without an answer denies it.
pub(crate) struct PendingApproval {
    pub(crate) command: String,
    pub(crate) reason: String,
    pub(crate) reply: oneshot::Sender<bool>,
}

/// Forwards approval requests from tools to the session and waits for the
/// user's answer.
struct SessionApprover {
    events: Sender<Event>,
}

#[async_trait]
impl CommandApprover for SessionApprover {
    async fn approve(&self, command: &str, reason: &str) -> bool {
        let (reply, answer) = oneshot::channel();
        let request = PendingApproval {
            command: command.to_string(),
            reason: reason.to_string(),
            reply,
        };
        if self.events.send(Event::ApprovalRequested(request)).is_err() {
            return false;
        }
        // An error means the session dropped the request: deny.
        answer.await.unwrap_or(false)
    }
}

/// Flags shared between the session and its running turn.
#[derive(Default)]
pub(crate) struct Controls {
    pub(crate) paused: AtomicBool,
    /// Set when the session is dropped, so that no further tool runs.
    pub(crate) closed: AtomicBool,
}

pub(crate) struct Worker {
    /// The workspace folder, as given to the tools.
    pub(crate) root: String,
    pub(crate) config: ConfigSource,
    pub(crate) active: Arc<RwLock<Option<ActiveProvider>>>,
    pub(crate) tools: Vec<Arc<dyn Tool>>,
    pub(crate) graph: Arc<CodebaseGraph>,
    pub(crate) storage: Arc<Storage>,
    pub(crate) guard: Arc<WorkspaceGuard>,
    pub(crate) controls: Arc<Controls>,
    /// True while the session is indexing the workspace.
    pub(crate) indexing: watch::Receiver<bool>,
    pub(crate) events: Sender<Event>,
}

impl Worker {
    /// Runs one turn per prompt until the session is dropped.
    pub(crate) async fn run(mut self, mut prompts: UnboundedReceiver<String>) {
        let mut messages = vec![message(Role::System, SYSTEM_PROMPT.to_string())];

        while let Some(prompt) = prompts.recv().await {
            // Pause check before turn starts
            while self.controls.paused.load(Ordering::SeqCst) {
                tokio::time::sleep(PAUSE_POLL).await;
            }
            let event = self.turn(prompt, &mut messages).await;
            if self.events.send(event).is_err() {
                break;
            }
        }
    }

    /// Both stages run as separate tasks, so a panic in either one is reported
    /// and the worker stays alive.
    async fn turn(&mut self, prompt: String, messages: &mut Vec<Message>) -> Event {
        // A turn sees a complete graph, so wait for indexing to finish. An
        // error means the session is gone, and then there is nothing to wait for.
        let _ = self.indexing.wait_for(|running| !running).await;

        let active = match self.active.read() {
            Ok(lock) => lock.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        };
        let Some(active) = active else {
            return Event::TurnFailed("No AI provider is configured.".to_string());
        };

        let start_time = Instant::now();
        let turn_kind = ContextPipeline::classify_turn(&prompt);

        // Context is preloaded only for workspace tasks. General questions
        // stay as the user wrote them, with no project snippets attached.
        let graph = self.graph.clone();
        let root = self.root.clone();
        let retrieval = tokio::task::spawn_blocking(move || {
            let assembled = ContextPipeline::new(graph, root).retrieve(&prompt, 3000)?;
            let context_prefix = assembled.to_prompt_text();
            Ok::<_, cudots_core::CudotsError>(if context_prefix.is_empty() {
                prompt
            } else {
                format!("{}\n\nTask:\n{}", context_prefix, prompt)
            })
        });
        let user_content = match retrieval.await {
            Ok(Ok(content)) => content,
            Ok(Err(e)) => return Event::TurnFailed(format!("Context retrieval error: {}", e)),
            Err(e) => return Event::TurnFailed(crash_message("Context retrieval", e)),
        };
        messages.push(message(Role::User, user_content));

        let active_tools = if turn_kind.enables_tools() {
            self.tools.clone()
        } else {
            Vec::new()
        };
        let require_tool = matches!(
            turn_kind,
            context::TurnKind::Command | context::TurnKind::Continuation
        );

        let events = self.events.clone();
        let controls = self.controls.clone();
        let agent = agent::Agent::new(active.provider, active_tools, active.model)
            .with_require_tool(require_tool)
            .with_progress_hook(Arc::new(move |msg: &str| {
                let _ = events.send(progress_event(msg));
                hold_while_paused(&controls);
            }));

        let context = self.tool_context();
        let history = messages.clone();
        let run = tokio::spawn(async move { agent.run_conversation(history, &context).await });

        match run.await {
            Ok(Ok((output, updated_messages))) => {
                *messages = updated_messages;
                Event::TurnComplete {
                    content: output.content,
                    usage: output.summary,
                    duration_ms: start_time.elapsed().as_millis() as u64,
                }
            }
            Ok(Err(e)) => Event::TurnFailed(e.to_string()),
            Err(e) => Event::TurnFailed(crash_message("The agent", e)),
        }
    }

    /// Verification settings are read again for every turn.
    fn tool_context(&self) -> ToolContext {
        let cfg = self.config.load();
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
        let verifier = cfg.verification_enabled.unwrap_or(true).then(|| {
            Arc::new(tokio::sync::Mutex::new(
                verification::VerificationEngine::new(self.root.as_str(), limits, sandbox_mode),
            ))
        });

        ToolContext {
            workspace_dir: self.root.clone(),
            storage: Some(self.storage.clone()),
            graph: Some(self.graph.clone()),
            guard: Some(self.guard.clone()),
            verifier,
            approver: Some(Arc::new(SessionApprover {
                events: self.events.clone(),
            })),
        }
    }
}

/// Reads one of the agent's progress messages.
fn progress_event(message: &str) -> Event {
    if let Some(done) = message.strip_prefix("[tool_done] ") {
        // `name in 5ms: summary`, where a failure's summary starts with ERROR.
        let failed = done
            .split_once("ms: ")
            .is_some_and(|(_, summary)| summary.starts_with("ERROR: "));
        return Event::ToolDone(failed.then(|| done.to_string()));
    }
    if let Some(step) = message.strip_prefix("[verification] ") {
        return Event::Verification {
            message: step.to_string(),
            running: step.ends_with("..."),
        };
    }
    let name = message.strip_prefix("[tool] ").unwrap_or(message);
    Event::ToolStart(name.to_string())
}

/// Called from the agent's progress hook, which is synchronous, so pausing
/// blocks the thread. Unwinds the turn if the session has been closed.
fn hold_while_paused(controls: &Controls) {
    let closed = || controls.closed.load(Ordering::SeqCst);
    if controls.paused.load(Ordering::SeqCst) && !closed() {
        tokio::task::block_in_place(|| {
            while controls.paused.load(Ordering::SeqCst) && !closed() {
                std::thread::sleep(PAUSE_POLL);
            }
        });
    }
    if closed() {
        // Unlike `panic!`, this does not print a panic report.
        std::panic::resume_unwind(Box::new("session closed"));
    }
}

fn message(role: Role, content: String) -> Message {
    Message {
        role,
        content,
        tool_calls: None,
        tool_results: None,
    }
}

/// Describes a background task that panicked or was cancelled.
pub(crate) fn crash_message(what: &str, error: JoinError) -> String {
    if !error.is_panic() {
        return format!("{what} was cancelled.");
    }
    let payload: Box<dyn Any + Send> = error.into_panic();
    let detail = payload
        .downcast_ref::<&str>()
        .map(|text| text.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown cause".to_string());
    format!("{what} stopped unexpectedly: {detail}")
}

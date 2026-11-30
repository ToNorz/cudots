//! Slash commands.

use crate::provider_setup::{configured_key, find_provider};
use crate::secrets::{is_key_command, mask_key_command};
use crate::theme;
use crate::worker::{crash_message, Event};
use crate::{Command, EntryKind, Session, Status};
use std::future::Future;
use std::path::PathBuf;
use verification::{CommandOutput, Verifier};

const KEY_USAGE: &str = "Usage: /key <openai|gemini|openrouter|mistral> <api-key>\nYou can also add a key in the settings of this window.";

pub(crate) const COMMANDS: &[Command] = &[
    Command {
        name: "/help",
        description: "Show available commands",
    },
    Command {
        name: "/key",
        description: "Save an API key (/key <provider> <key>)",
    },
    Command {
        name: "/git",
        description: "Git commands & commit (/git status, /git commit <msg>, /git log)",
    },
    Command {
        name: "/run",
        description: "Run raw terminal command in workspace (/run <cmd>)",
    },
    Command {
        name: "/clear",
        description: "Clear conversation viewport",
    },
    Command {
        name: "/model",
        description: "Switch active AI model (/model <name>)",
    },
    Command {
        name: "/provider",
        description: "Switch provider (/provider openai|gemini|openrouter|mistral)",
    },
    Command {
        name: "/agent",
        description: "View or configure active agent provider and model",
    },
    Command {
        name: "/stats",
        description: "Show token and cost statistics",
    },
    Command {
        name: "/cost",
        description: "Show detailed session cost metrics",
    },
    Command {
        name: "/graph",
        description: "Show codebase graph metrics",
    },
    Command {
        name: "/themes",
        description: "List themes, or switch with /themes <night|day|taffy>",
    },
    Command {
        name: "/index",
        description: "Re-index workspace files and graph",
    },
    Command {
        name: "/pause",
        description: "Pause agent (queue incoming prompts)",
    },
    Command {
        name: "/resume",
        description: "Resume agent and process queue",
    },
    Command {
        name: "/queue",
        description: "List pending queued prompts",
    },
    Command {
        name: "/clear-queue",
        description: "Clear all pending queued prompts",
    },
];

fn help_text() -> String {
    let mut out = String::from("Available commands:");
    for command in COMMANDS {
        out.push_str(&format!("\n  {:<14} {}", command.name, command.description));
    }
    out
}

impl Session {
    pub(crate) fn run_command_line(&mut self, line: &str) {
        // Handled first, so that no other branch can repeat a key.
        if is_key_command(line) {
            self.key_command(line);
            return;
        }

        let parts: Vec<&str> = line.split_whitespace().collect();
        let Some(&cmd) = parts.first() else {
            return;
        };

        match cmd {
            "/help" | "/h" => self.system(help_text()),
            "/pause" => self.set_paused(true),
            "/resume" => self.set_paused(false),
            "/clear" => self.clear(),
            "/stats" | "/cost" => {
                let report = self.usage_report();
                self.system(format!("Session Observability Metrics:\n{}", report));
            }
            "/queue" => self.show_queue(),
            "/clear-queue" => {
                let count = self.queue.len();
                self.queue.clear();
                self.system(format!("Cleared {} items from message queue.", count));
            }
            "/graph" => self.show_graph(),
            "/index" => self.reindex(),
            "/model" => match parts.get(1) {
                Some(model) => self.switch_model_by_name(model),
                None => self.show_models(),
            },
            "/provider" => match parts.get(1).map(|p| p.to_lowercase()) {
                None => {
                    let text = format!(
                        "Current provider: {}\nActive model:    {}\nUsage: /provider <openai|gemini|openrouter|mistral>",
                        self.provider_name(),
                        self.model()
                    );
                    self.system(text);
                }
                Some(p) if matches!(p.as_str(), "add" | "key" | "config") => {
                    self.system(KEY_USAGE.to_string())
                }
                Some(p) => self.switch_provider(&p),
            },
            "/agent" => self.agent_command(&parts),
            "/git" => self.git_command(&parts),
            "/run" | "/sh" => {
                if parts.len() < 2 {
                    self.system(
                        "Usage: /run <command> (e.g. /run cargo check, /run git status)"
                            .to_string(),
                    );
                } else {
                    self.shell_command(parts[1..].join(" "));
                }
            }
            "/themes" | "/theme" => {
                if parts.len() < 2 {
                    let list = theme::list(self.theme());
                    self.system(list);
                } else {
                    self.set_theme(&parts[1..].join(" "));
                }
            }
            other => self.error(format!(
                "Unknown command '{}'. Type /help for command list.",
                other
            )),
        }
    }

    fn key_command(&mut self, line: &str) {
        let parts: Vec<&str> = line.split_whitespace().collect();
        // Remember the arguments before anything can be displayed.
        for argument in parts.iter().skip(1) {
            if find_provider(argument).is_none() {
                self.secrets.remember(argument);
            }
        }
        self.push(EntryKind::User, mask_key_command(line));

        let exact = parts
            .first()
            .is_some_and(|c| crate::secrets::KEY_COMMANDS.contains(&c.to_lowercase().as_str()));
        if !exact || parts.len() > 3 {
            self.error(KEY_USAGE.to_string());
            return;
        }
        match (parts.get(1), parts.get(2)) {
            (Some(provider), Some(key)) => {
                if find_provider(provider).is_none() {
                    // The first argument may itself be a key, so do not repeat it.
                    self.error(format!("Unknown provider.\n{KEY_USAGE}"));
                } else if let Err(message) = self.set_api_key(provider, key) {
                    // A failed save has already been reported.
                    if !self.entries.last().is_some_and(|e| e.content == message) {
                        self.error(message);
                    }
                }
            }
            _ => self.system(KEY_USAGE.to_string()),
        }
    }

    fn show_queue(&mut self) {
        if self.queue.is_empty() {
            self.system("Message queue is currently empty.".to_string());
            return;
        }
        let mut out = format!("Message Queue ({} pending):\n", self.queue.len());
        for (i, msg) in self.queue.iter().enumerate() {
            out.push_str(&format!("  {}. \"{}\"\n", i + 1, msg));
        }
        self.system(out);
    }

    fn show_graph(&mut self) {
        match self.graph.get_project_overview() {
            Ok(overview) => {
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
                self.system(out);
            }
            Err(e) => self.error(format!("Could not read the codebase graph: {}", e)),
        }
    }

    fn show_models(&mut self) {
        let mut out = format!(
            "Active model: {} ({})\nUsage: /model <model-name>",
            self.model(),
            self.provider_name()
        );
        if !self.models.is_empty() {
            out.push_str("\nAvailable models:");
            for option in &self.models {
                out.push_str(&format!("\n  {:<12} {}", option.provider, option.model_id));
            }
        }
        self.system(out);
    }

    /// Changes the model and keeps the current provider.
    fn switch_model_by_name(&mut self, model: &str) {
        if self.active_provider().is_none() {
            self.error(
                "No AI provider is configured. Add an API key before choosing a model.".to_string(),
            );
            return;
        }
        if self.update_active_model(model).is_ok() {
            self.system(format!("Active model switched to {}", model));
        }
    }

    /// Switches to a provider and its default model.
    fn switch_provider(&mut self, name: &str) {
        let Some(choice) = find_provider(name) else {
            self.error(format!(
                "Unknown provider '{}'. Supported: openai, gemini, openrouter, mistral",
                name
            ));
            return;
        };
        let Some(key) = configured_key(&self.config, choice.id).map(str::to_string) else {
            self.error(format!(
                "{} API key not configured. Use '/key {} <api-key>' or the settings of this window.",
                choice.name, choice.id
            ));
            return;
        };
        if self
            .activate_provider(choice.id, key, choice.default_model.to_string())
            .is_ok()
        {
            self.system(format!(
                "Switched to {} ({})",
                choice.name, choice.default_model
            ));
        }
    }

    fn agent_command(&mut self, parts: &[&str]) {
        let Some(&first) = parts.get(1) else {
            let status = match self.status() {
                Status::Idle => "idle".to_string(),
                Status::Reasoning => "reasoning".to_string(),
                Status::ExecutingTool(tool) => tool,
                Status::AwaitingApproval => "awaiting approval".to_string(),
                Status::Paused => "paused".to_string(),
            };
            let text = format!(
                "Agent Configuration:\n  Provider: {}\n  Model:    {}\n  Status:   {}\n\nCommands:\n  /provider <openai|gemini|openrouter|mistral>\n  /model <model-name>\n  /model (list models)",
                self.provider_name(),
                self.model(),
                status
            );
            self.system(text);
            return;
        };

        match parts.get(2) {
            Some(provider) if first.eq_ignore_ascii_case("provider") => {
                self.switch_provider(&provider.to_lowercase())
            }
            Some(model) if first.eq_ignore_ascii_case("model") => self.switch_model_by_name(model),
            _ if find_provider(first).is_some() => self.switch_provider(first),
            _ => self.switch_model_by_name(first),
        }
    }

    fn git_command(&mut self, parts: &[&str]) {
        let Some(&sub) = parts.get(1) else {
            self.system("Git Command Usage:\n  /git status\n  /git commit <message>\n  /git log [count]\n  /git diff [path]".to_string());
            return;
        };
        let dir = PathBuf::from(&self.root);
        match sub {
            "status" => self.spawn_command(async move {
                git_report("git status", Verifier::git_status(&dir).await, |out| {
                    if out.is_empty() {
                        "Working tree clean, no modified files.".to_string()
                    } else {
                        format!("Git Status:\n{}", out)
                    }
                })
            }),
            "commit" => {
                if parts.len() < 3 {
                    self.error("Usage: /git commit <message>".to_string());
                    return;
                }
                let message = parts[2..].join(" ");
                self.spawn_command(async move {
                    match Verifier::git_commit(&dir, &message, None, true).await {
                        Ok(out) if out.success => (
                            EntryKind::System,
                            format!("[done] Committed successfully:\n{}", out.stdout),
                        ),
                        Ok(out) => {
                            let code = out.exit_code;
                            let text = format!(
                                "Git commit failed (exit code {:?}):\n{}",
                                code,
                                failure_text(out)
                            );
                            (EntryKind::Error, text)
                        }
                        Err(e) => (EntryKind::Error, format!("git commit error: {}", e)),
                    }
                });
            }
            "log" => {
                let count = parts
                    .get(2)
                    .and_then(|c| c.parse::<usize>().ok())
                    .unwrap_or(5);
                self.spawn_command(async move {
                    git_report("git log", Verifier::git_log(&dir, count).await, |out| {
                        format!("Git Log (last {}):\n{}", count, out)
                    })
                });
            }
            "diff" => {
                let path = parts.get(2).map(|p| p.to_string());
                self.spawn_command(async move {
                    let result = Verifier::git_diff(&dir, path.as_deref()).await;
                    git_report("git diff", result, |out| {
                        if out.is_empty() {
                            "No changes detected in working tree.".to_string()
                        } else {
                            format!("Git Diff:\n{}", out)
                        }
                    })
                });
            }
            other => {
                let other = other.to_string();
                let raw_cmd = format!("git {}", parts[1..].join(" "));
                self.spawn_command(async move {
                    match Verifier::run_shell_command(&dir, &raw_cmd, 30).await {
                        Ok(out) if out.success => (EntryKind::System, out.stdout),
                        Ok(out) => (EntryKind::Error, failure_text(out)),
                        Err(e) => (EntryKind::Error, format!("git {} failed: {}", other, e)),
                    }
                });
            }
        }
    }

    fn shell_command(&mut self, raw_cmd: String) {
        let dir = PathBuf::from(&self.root);
        self.spawn_command(async move {
            match Verifier::run_shell_command(&dir, &raw_cmd, 60).await {
                Ok(out) => {
                    let kind = if out.success {
                        EntryKind::System
                    } else {
                        EntryKind::Error
                    };
                    let text = if out.stdout.is_empty() {
                        out.stderr
                    } else {
                        out.stdout
                    };
                    (kind, format!("$ {}\n{}", raw_cmd, text))
                }
                Err(e) => (EntryKind::Error, format!("Execution failed: {}", e)),
            }
        });
    }

    /// Runs a command in the background and shows its result when it ends.
    pub(crate) fn spawn_command(
        &self,
        work: impl Future<Output = (EntryKind, String)> + Send + 'static,
    ) {
        let events = self.events_tx.clone();
        let handle = self.runtime().spawn(work);
        self.runtime().spawn(async move {
            let (kind, content) = handle
                .await
                .unwrap_or_else(|e| (EntryKind::Error, crash_message("The command", e)));
            let _ = events.send(Event::CommandOutput(kind, content));
        });
    }
}

fn failure_text(out: CommandOutput) -> String {
    if out.stderr.is_empty() {
        out.stdout
    } else {
        out.stderr
    }
}

fn git_report(
    name: &str,
    result: Result<CommandOutput, cudots_core::CudotsError>,
    on_success: impl FnOnce(&str) -> String,
) -> (EntryKind, String) {
    match result {
        Ok(out) if out.success => (EntryKind::System, on_success(&out.stdout)),
        Ok(out) => (
            EntryKind::Error,
            format!("{} error: {}", name, failure_text(out)),
        ),
        Err(e) => (EntryKind::Error, format!("{} error: {}", name, e)),
    }
}

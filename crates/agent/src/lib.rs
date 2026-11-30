pub mod progress;

use cudots_core::errors::CudotsError;
use observability::{DevLogger, TokenTracker, UsageSummary};
use progress::ProgressController;
use providers::{CompletionRequest, FinishReason, Message, Provider, Role, ToolResult};
use std::sync::Arc;
use tools::{Tool, ToolContext};
use tracing::{info, warn};

pub type ProgressHook = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, Clone)]
pub struct AgentOutput {
    pub content: String,
    pub report: String,
    pub summary: UsageSummary,
}

pub struct Agent {
    provider: Arc<dyn Provider>,
    tools: Vec<Arc<dyn Tool>>,
    model: String,
    max_turns: usize,
    system_prompt: Option<String>,
    progress_hook: Option<ProgressHook>,
    require_tool: bool,
}

impl Agent {
    pub fn new(provider: Arc<dyn Provider>, tools: Vec<Arc<dyn Tool>>, model: String) -> Self {
        Self {
            provider,
            tools,
            model,
            max_turns: 25,
            system_prompt: None,
            progress_hook: None,
            require_tool: false,
        }
    }

    pub fn with_max_turns(mut self, max_turns: usize) -> Self {
        self.max_turns = max_turns;
        self
    }

    pub fn with_system_prompt(mut self, system_prompt: String) -> Self {
        self.system_prompt = Some(system_prompt);
        self
    }

    pub fn with_progress_hook(mut self, hook: ProgressHook) -> Self {
        self.progress_hook = Some(hook);
        self
    }

    /// When set, a prose answer is not completion until a tool has run.
    pub fn with_require_tool(mut self, require_tool: bool) -> Self {
        self.require_tool = require_tool;
        self
    }

    pub async fn run(
        &self,
        prompt: String,
        tool_context: &ToolContext,
    ) -> Result<AgentOutput, CudotsError> {
        let mut messages = Vec::new();
        if let Some(sys) = &self.system_prompt {
            messages.push(Message {
                role: Role::System,
                content: sys.clone(),
                tool_calls: None,
                tool_results: None,
            });
        }
        messages.push(Message {
            role: Role::User,
            content: prompt,
            tool_calls: None,
            tool_results: None,
        });

        let (output, _) = self.run_conversation(messages, tool_context).await?;
        Ok(output)
    }

    pub async fn run_conversation(
        &self,
        mut messages: Vec<Message>,
        tool_context: &ToolContext,
    ) -> Result<(AgentOutput, Vec<Message>), CudotsError> {
        let tool_defs: Vec<_> = self.tools.iter().map(|t| t.definition()).collect();
        let mut progress = ProgressController::new(self.max_turns, 3);
        let mut tracker = TokenTracker::for_model(&self.model);
        let mut turn = 0;
        let mut has_modified_files = false;
        let mut repair_rounds: usize = 0;
        let mut executed_tool = false;
        let mut tool_nudges = 0;
        let mut malformed_retries = 0;

        loop {
            if turn >= self.max_turns {
                return Err(CudotsError::ProviderError(format!(
                    "Turn limit reached: task exceeded max allowed turns ({}) without terminating.",
                    self.max_turns
                )));
            }
            turn += 1;

            let request = CompletionRequest {
                model: self.model.clone(),
                messages: messages.clone(),
                tools: tool_defs.clone(),
                temperature: None,
                tool_choice: if self.require_tool && !executed_tool {
                    providers::ToolChoice::Required
                } else {
                    providers::ToolChoice::Auto
                },
            };

            info!("Agent turn {}: sending request to provider...", turn);
            let turn_start = std::time::Instant::now();
            let response = self.provider.complete(request).await?;
            let turn_duration = turn_start.elapsed().as_millis() as u64;

            tracker.record_turn(
                response.usage.input_tokens,
                response.usage.output_tokens,
                response.usage.cached_tokens.unwrap_or(0),
                response.tool_calls.len(),
                turn_duration,
            );

            if let Some(content) = &response.content {
                messages.push(Message {
                    role: Role::Assistant,
                    content: content.clone(),
                    tool_calls: if response.tool_calls.is_empty() {
                        None
                    } else {
                        Some(response.tool_calls.clone())
                    },
                    tool_results: None,
                });
            } else if !response.tool_calls.is_empty() {
                messages.push(Message {
                    role: Role::Assistant,
                    content: "".to_string(),
                    tool_calls: Some(response.tool_calls.clone()),
                    tool_results: None,
                });
            }

            // Some models report `stop` on a reply that asks for tools.
            let finish_reason = match response.finish_reason {
                FinishReason::Stop if !response.tool_calls.is_empty() => FinishReason::ToolCalls,
                other => other,
            };

            // Providers reject a history with unanswered tool calls, so calls
            // that will not run are answered too.
            if finish_reason != FinishReason::ToolCalls && !response.tool_calls.is_empty() {
                let skipped = response
                    .tool_calls
                    .iter()
                    .map(|call| ToolResult {
                        tool_call_id: call.id.clone(),
                        name: call.name.clone(),
                        result: serde_json::json!({
                            "error": "Not executed: the reply did not finish normally."
                        }),
                    })
                    .collect();
                messages.push(Message {
                    role: Role::Tool,
                    content: "".to_string(),
                    tool_calls: None,
                    tool_results: Some(skipped),
                });
            }

            match finish_reason {
                FinishReason::Stop => {
                    if self.require_tool && !executed_tool && tool_nudges < 2 {
                        tool_nudges += 1;
                        messages.push(Message {
                            role: Role::User,
                            content: tool_nudge(
                                self.tools.iter().map(|tool| tool.name()).collect(),
                                "No tool was called, so nothing was executed.",
                            ),
                            tool_calls: None,
                            tool_results: None,
                        });
                        continue;
                    }

                    let mut content = response
                        .content
                        .unwrap_or_else(|| "Task complete".to_string());

                    if has_modified_files {
                        if let Some(verifier_arc) = &tool_context.verifier {
                            let mut verifier = verifier_arc.lock().await;
                            let max_rounds = verifier.limits().max_repair_rounds;
                            if let Some(hook) = &self.progress_hook {
                                hook("[verification] Verifying final working tree revision...");
                            }
                            if let Ok(suite) = verifier.verify_all().await {
                                if !suite.passed {
                                    if repair_rounds < max_rounds {
                                        repair_rounds += 1;
                                        let feedback =
                                            verification::VerificationEngine::format_agent_feedback(
                                                &suite,
                                            );
                                        if let Some(hook) = &self.progress_hook {
                                            hook(&format!("[verification] Final check failed (repair round {}/{})", repair_rounds, max_rounds));
                                        }
                                        messages.push(Message {
                                            role: Role::User,
                                            content: format!(
                                                "[Automatic Verification Failed Before Completion - Repair Round {}/{}]
{}
Please fix these errors before declaring the task verified and complete.",
                                                repair_rounds, max_rounds, feedback
                                            ),
                                            tool_calls: None,
                                            tool_results: None,
                                        });
                                        continue;
                                    } else {
                                        let failure_note = format!(
                                            "

---
[Verification Warning] Code verification failed and maximum repair rounds ({}) were reached.
{}",
                                            max_rounds,
                                            suite
                                                .failure_summary
                                                .as_deref()
                                                .unwrap_or("Verification checks did not pass.")
                                        );
                                        content.push_str(&failure_note);
                                    }
                                }
                            }
                        }
                    }

                    return Ok((
                        AgentOutput {
                            content,
                            report: tracker.format_report(),
                            summary: tracker.summary().clone(),
                        },
                        messages,
                    ));
                }
                FinishReason::ToolCalls => {
                    executed_tool = true;
                    let mut tool_results = Vec::new();

                    for call in &response.tool_calls {
                        let arg_summary =
                            DevLogger::log_tool_start(turn, &call.name, &call.arguments);
                        if let Some(hook) = &self.progress_hook {
                            if arg_summary.is_empty() {
                                hook(&format!("[tool] {}", call.name));
                            } else {
                                hook(&format!("[tool] {}({})", call.name, arg_summary));
                            }
                        }

                        let tool_start = std::time::Instant::now();
                        let mut result_value = if let Some(tool) = self.tools.iter().find(|t| {
                            t.name() == call.name
                                || (t.name() == "execute_command"
                                    && (call.name == "bash"
                                        || call.name == "run_command"
                                        || call.name == "sh"
                                        || call.name == "terminal"
                                        || call.name == "execute_bash"))
                                || (t.name() == "git_commit"
                                    && (call.name == "commit" || call.name == "git_commit_tool"))
                                || (t.name() == "edit_file"
                                    && (call.name == "write_file"
                                        || call.name == "str_replace_editor"))
                        }) {
                            match tool.execute(call.arguments.clone(), tool_context).await {
                                Ok(res) => res,
                                Err(e) => serde_json::json!({ "error": e.to_string() }),
                            }
                        } else {
                            let available: Vec<&str> =
                                self.tools.iter().map(|t| t.name()).collect();
                            serde_json::json!({
                                "error": format!(
                                    "Unknown tool: '{}'. Available tools: {}.",
                                    call.name,
                                    if available.is_empty() {
                                        "(none for this turn)".to_string()
                                    } else {
                                        available.join(", ")
                                    }
                                )
                            })
                        };

                        let tool_duration_ms = tool_start.elapsed().as_millis() as u64;
                        let res_summary = DevLogger::log_tool_end(
                            turn,
                            &call.name,
                            tool_duration_ms,
                            &result_value,
                        );

                        if let Some(hook) = &self.progress_hook {
                            hook(&format!(
                                "[tool_done] {} in {}ms: {}",
                                call.name, tool_duration_ms, res_summary
                            ));
                        }

                        // Progress control & loop detection
                        if let Err(loop_err) =
                            progress.record(&call.name, &call.arguments, &result_value)
                        {
                            result_value = serde_json::json!({
                                "error": loop_err.to_string(),
                                "instruction": "You called the identical tool with identical parameters multiple times without new progress. Please choose an alternate approach, execute a different tool, or formulate your final answer."
                            });
                        }

                        tool_results.push(ToolResult {
                            tool_call_id: call.id.clone(),
                            name: call.name.clone(),
                            result: result_value,
                        });
                    }

                    messages.push(Message {
                        role: Role::Tool,
                        content: "".to_string(),
                        tool_calls: None,
                        tool_results: Some(tool_results),
                    });

                    let batch_modified_files = response.tool_calls.iter().any(|call| {
                        call.name == "create_file"
                            || call.name == "edit_file"
                            || call.name == "apply_patch"
                            || call.name == "write_file"
                            || call.name == "str_replace_editor"
                    });

                    if batch_modified_files {
                        has_modified_files = true;
                        if let Some(verifier_arc) = &tool_context.verifier {
                            let mut verifier = verifier_arc.lock().await;
                            let max_rounds = verifier.limits().max_repair_rounds;
                            if let Some(hook) = &self.progress_hook {
                                hook("[verification] Running automatic verification checks...");
                            }
                            if let Ok(suite) = verifier.verify_all().await {
                                DevLogger::log_verification(
                                    turn,
                                    if suite.passed { "PASSED" } else { "FAILED" },
                                    suite.total_duration_ms,
                                    suite
                                        .failure_summary
                                        .as_deref()
                                        .unwrap_or("All checks passed"),
                                );
                                if suite.passed {
                                    if let Some(hook) = &self.progress_hook {
                                        hook(&format!(
                                            "[verification] All checks passed ({}ms)",
                                            suite.total_duration_ms
                                        ));
                                    }
                                } else {
                                    repair_rounds += 1;
                                    let feedback =
                                        verification::VerificationEngine::format_agent_feedback(
                                            &suite,
                                        );
                                    if repair_rounds <= max_rounds {
                                        if let Some(hook) = &self.progress_hook {
                                            hook(&format!(
                                                "[verification] Checks failed (repair round {}/{})",
                                                repair_rounds, max_rounds
                                            ));
                                        }
                                        messages.push(Message {
                                            role: Role::User,
                                            content: format!(
                                                "[Automatic Verification Feedback - Repair Round {}/{}]
{}
Please review and fix the issues identified above.",
                                                repair_rounds, max_rounds, feedback
                                            ),
                                            tool_calls: None,
                                            tool_results: None,
                                        });
                                    } else {
                                        if let Some(hook) = &self.progress_hook {
                                            hook(&format!(
                                                "[verification] Maximum repair rounds ({}) reached",
                                                max_rounds
                                            ));
                                        }
                                        messages.push(Message {
                                            role: Role::User,
                                            content: format!(
                                                "[Automatic Verification Halt]
Maximum repair rounds ({}) reached. Please halt further automated modification attempts and summarize current state and remaining errors.",
                                                max_rounds
                                            ),
                                            tool_calls: None,
                                            tool_results: None,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                FinishReason::Length => {
                    warn!("Response reached length limit.");
                    let mut content = response.content.unwrap_or_default();
                    content.push_str(
                        "\n\n---\nStopped: the reply reached the model's length limit, so the task may be unfinished.",
                    );
                    return Ok((
                        AgentOutput {
                            content: content.trim_start().to_string(),
                            report: tracker.format_report(),
                            summary: tracker.summary().clone(),
                        },
                        messages,
                    ));
                }
                FinishReason::Error(e) => {
                    let malformed = e.contains("MALFORMED_FUNCTION_CALL")
                        || e.to_ascii_lowercase().contains("malformed function call");
                    if malformed && !self.tools.is_empty() && malformed_retries < 2 {
                        malformed_retries += 1;
                        messages.push(Message {
                            role: Role::User,
                            content: tool_nudge(
                                self.tools.iter().map(|tool| tool.name()).collect(),
                                &format!(
                                    "The previous function call was malformed and was not executed. {e}"
                                ),
                            ),
                            tool_calls: None,
                            tool_results: None,
                        });
                        continue;
                    }
                    return Err(CudotsError::ProviderError(e));
                }
            }
        }
    }
}

fn tool_nudge(names: Vec<&str>, reason: &str) -> String {
    format!(
        "{reason} Call one of these tools now: {}. Use the function-call API with valid JSON arguments. Do not describe the plan and do not write code instead of a tool call.",
        names.join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use providers::{ModelInfo, ProviderCapabilities, ToolDefinition, UsageMetrics};
    use serde_json::json;

    struct MockProvider {
        responses: std::sync::Mutex<Vec<providers::CompletionResponse>>,
    }

    #[async_trait]
    impl Provider for MockProvider {
        fn capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                supports_tool_calling: true,
                supports_streaming: false,
                native_context_caching: false,
            }
        }

        async fn complete(
            &self,
            _request: CompletionRequest,
        ) -> Result<providers::CompletionResponse, CudotsError> {
            let mut list = self.responses.lock().unwrap();
            if list.is_empty() {
                return Err(CudotsError::ProviderError("No response left".to_string()));
            }
            Ok(list.remove(0))
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
            Ok(vec![])
        }
    }

    struct EchoTool;
    #[async_trait]
    impl Tool for EchoTool {
        fn name(&self) -> &'static str {
            "echo"
        }
        fn definition(&self) -> ToolDefinition {
            ToolDefinition {
                name: "echo".to_string(),
                description: "echo tool".to_string(),
                parameters: json!({}),
            }
        }
        async fn execute(
            &self,
            args: serde_json::Value,
            _ctx: &ToolContext,
        ) -> Result<serde_json::Value, CudotsError> {
            Ok(args)
        }
    }

    #[tokio::test]
    async fn test_agent_single_turn_finish() {
        let resp = providers::CompletionResponse {
            id: "1".to_string(),
            content: Some("Hello there".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![resp]),
        });

        let agent = Agent::new(provider, vec![Arc::new(EchoTool)], "test-model".to_string());
        let ctx = ToolContext {
            workspace_dir: ".".to_string(),
            storage: None,
            graph: None,
            guard: None,
            verifier: None,
            approver: None,
        };

        let out = agent.run("hi".to_string(), &ctx).await.unwrap();
        assert_eq!(out.content, "Hello there");
    }

    #[tokio::test]
    async fn prose_does_not_finish_a_turn_that_must_call_a_tool() {
        let talk = providers::CompletionResponse {
            id: "1".to_string(),
            content: Some("I will use the echo tool.".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };
        let call = providers::CompletionResponse {
            id: "2".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_1".to_string(),
                name: "echo".to_string(),
                arguments: json!({ "text": "done" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };
        let done = providers::CompletionResponse {
            id: "3".to_string(),
            content: Some("Pushed".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![talk, call, done]),
        });
        let agent = Agent::new(provider, vec![Arc::new(EchoTool)], "test-model".to_string())
            .with_require_tool(true);
        let ctx = ToolContext {
            workspace_dir: ".".to_string(),
            storage: None,
            graph: None,
            guard: None,
            verifier: None,
            approver: None,
        };

        let out = agent
            .run("push my local changes".to_string(), &ctx)
            .await
            .unwrap();
        assert_eq!(out.content, "Pushed");
    }

    #[tokio::test]
    async fn malformed_function_call_is_retried_instead_of_aborting() {
        let broken = providers::CompletionResponse {
            id: "1".to_string(),
            content: None,
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 1,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Error("MALFORMED_FUNCTION_CALL".to_string()),
        };
        let call = providers::CompletionResponse {
            id: "2".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_1".to_string(),
                name: "echo".to_string(),
                arguments: json!({ "text": "ok" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };
        let done = providers::CompletionResponse {
            id: "3".to_string(),
            content: Some("Committed".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![broken, call, done]),
        });
        let agent = Agent::new(provider, vec![Arc::new(EchoTool)], "test-model".to_string())
            .with_require_tool(true);
        let ctx = ToolContext {
            workspace_dir: ".".to_string(),
            storage: None,
            graph: None,
            guard: None,
            verifier: None,
            approver: None,
        };

        let out = agent.run("commit this".to_string(), &ctx).await.unwrap();
        assert_eq!(out.content, "Committed");
    }

    #[tokio::test]
    async fn test_agent_tool_calling_alias_resolution() {
        let resp1 = providers::CompletionResponse {
            id: "1".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_1".to_string(),
                name: "bash".to_string(),
                arguments: json!({ "command": "echo test_alias" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 10,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };

        let resp2 = providers::CompletionResponse {
            id: "2".to_string(),
            content: Some("Tool succeeded".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 15,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![resp1, resp2]),
        });

        let agent = Agent::new(
            provider,
            vec![Arc::new(tools::ExecuteCommandTool)],
            "test-model".to_string(),
        );
        let ctx = ToolContext {
            workspace_dir: ".".to_string(),
            storage: None,
            graph: None,
            guard: None,
            verifier: None,
            approver: None,
        };

        let out = agent.run("run echo".to_string(), &ctx).await.unwrap();
        assert_eq!(out.content, "Tool succeeded");
    }

    #[tokio::test]
    async fn test_agent_verification_triggered_on_file_modification() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(
            safety::WorkspaceGuard::new(temp_dir.path(), safety::PermissionLevel::WorkspaceWrite)
                .unwrap(),
        );

        let limits = verification::VerificationLimits {
            max_repair_rounds: 3,
            command_timeout_secs: 5,
            total_timeout_secs: 15,
            max_output_bytes: 1000,
            network_enabled: false,
        };
        let verifier = Arc::new(tokio::sync::Mutex::new(
            verification::VerificationEngine::new(
                temp_dir.path(),
                limits,
                verification::SandboxMode::RestrictedSubprocess,
            ),
        ));

        let resp1 = providers::CompletionResponse {
            id: "1".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_1".to_string(),
                name: "create_file".to_string(),
                arguments: json!({ "path": "test.txt", "content": "hello" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 10,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };

        let resp2 = providers::CompletionResponse {
            id: "2".to_string(),
            content: Some("Task done after edit".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 15,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![resp1, resp2]),
        });

        let agent = Agent::new(
            provider,
            vec![Arc::new(tools::CreateFileTool)],
            "test-model".to_string(),
        );

        let ctx = ToolContext {
            workspace_dir: temp_dir.path().to_string_lossy().to_string(),
            storage: None,
            graph: None,
            guard: Some(guard),
            verifier: Some(verifier.clone()),
            approver: None,
        };

        let out = agent.run("write file".to_string(), &ctx).await.unwrap();
        assert!(out.content.contains("Task done after edit"));
    }

    #[tokio::test]
    async fn test_agent_bounded_repair_rounds_limit() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(
            safety::WorkspaceGuard::new(temp_dir.path(), safety::PermissionLevel::WorkspaceWrite)
                .unwrap(),
        );

        // Limits with max_repair_rounds = 1
        let limits = verification::VerificationLimits {
            max_repair_rounds: 1,
            command_timeout_secs: 5,
            total_timeout_secs: 15,
            max_output_bytes: 1000,
            network_enabled: false,
        };
        let verifier = Arc::new(tokio::sync::Mutex::new(
            verification::VerificationEngine::new(
                temp_dir.path(),
                limits,
                verification::SandboxMode::RestrictedSubprocess,
            ),
        ));

        // Create a failing check in profile by setting up broken cargo project
        std::fs::write(
            temp_dir.path().join("Cargo.toml"),
            r#"[package]
name = "broken"
version = "0.1.0"
edition = "2021"
"#,
        )
        .unwrap();
        std::fs::create_dir_all(temp_dir.path().join("src")).unwrap();
        std::fs::write(
            temp_dir.path().join("src/lib.rs"),
            "this is invalid syntax and won't compile!",
        )
        .unwrap();

        // Turn 1: create file
        let resp1 = providers::CompletionResponse {
            id: "1".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_1".to_string(),
                name: "create_file".to_string(),
                arguments: json!({ "path": "foo.txt", "content": "123" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 10,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };

        // Turn 2: attempt another file edit (round 2 -> exceeds max_repair_rounds = 1)
        let resp2 = providers::CompletionResponse {
            id: "2".to_string(),
            content: None,
            tool_calls: vec![providers::ToolCall {
                id: "call_2".to_string(),
                name: "create_file".to_string(),
                arguments: json!({ "path": "bar.txt", "content": "456" }),
                thought_signature: None,
            }],
            usage: UsageMetrics {
                input_tokens: 20,
                output_tokens: 10,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::ToolCalls,
        };

        // Turn 3: stops
        let resp3 = providers::CompletionResponse {
            id: "3".to_string(),
            content: Some("Stopped after repair limit".to_string()),
            tool_calls: vec![],
            usage: UsageMetrics {
                input_tokens: 30,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason: FinishReason::Stop,
        };

        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(vec![resp1, resp2, resp3]),
        });

        let agent = Agent::new(
            provider,
            vec![Arc::new(tools::CreateFileTool)],
            "test-model".to_string(),
        );

        let ctx = ToolContext {
            workspace_dir: temp_dir.path().to_string_lossy().to_string(),
            storage: None,
            graph: None,
            guard: Some(guard),
            verifier: Some(verifier.clone()),
            approver: None,
        };

        let (out, messages) = agent.run_conversation(vec![], &ctx).await.unwrap();
        // Check that automatic verification feedback or halt was injected in conversation
        let has_halt_or_feedback = messages.iter().any(|m| {
            m.content.contains("Automatic Verification Feedback")
                || m.content.contains("Automatic Verification Halt")
        });
        assert!(has_halt_or_feedback);
        assert!(out.content.contains("Stopped after repair limit"));
    }

    fn reply(finish_reason: FinishReason, with_call: bool) -> providers::CompletionResponse {
        providers::CompletionResponse {
            id: "r".to_string(),
            content: Some("text".to_string()),
            tool_calls: with_call
                .then(|| providers::ToolCall {
                    id: "call_1".to_string(),
                    name: "echo".to_string(),
                    arguments: json!({ "value": 1 }),
                    thought_signature: None,
                })
                .into_iter()
                .collect(),
            usage: UsageMetrics {
                input_tokens: 1,
                output_tokens: 1,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason,
        }
    }

    async fn converse(
        responses: Vec<providers::CompletionResponse>,
    ) -> (AgentOutput, Vec<Message>) {
        let provider = Arc::new(MockProvider {
            responses: std::sync::Mutex::new(responses),
        });
        let agent = Agent::new(provider, vec![Arc::new(EchoTool)], "test-model".to_string());
        let context = ToolContext {
            workspace_dir: ".".to_string(),
            storage: None,
            graph: None,
            guard: None,
            verifier: None,
            approver: None,
        };
        agent.run_conversation(Vec::new(), &context).await.unwrap()
    }

    fn results(messages: &[Message]) -> Vec<&ToolResult> {
        messages
            .iter()
            .filter_map(|message| message.tool_results.as_ref())
            .flatten()
            .collect()
    }

    #[tokio::test]
    async fn tool_calls_run_even_when_the_finish_reason_is_stop() {
        let (_, messages) = converse(vec![
            reply(FinishReason::Stop, true),
            reply(FinishReason::Stop, false),
        ])
        .await;

        assert_eq!(results(&messages).len(), 1);
        assert_eq!(results(&messages)[0].result, json!({ "value": 1 }));
    }

    #[tokio::test]
    async fn a_cut_off_reply_answers_its_tool_calls_and_says_so() {
        let (output, messages) = converse(vec![reply(FinishReason::Length, true)]).await;

        assert!(output.content.contains("length limit"));
        let results = results(&messages);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].tool_call_id, "call_1");
        assert!(results[0].result.get("error").is_some());
    }
}

pub mod progress;

use conets_core::errors::ConetsError;
use observability::{TokenTracker, UsageSummary};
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

    pub async fn run(
        &self,
        prompt: String,
        tool_context: &ToolContext,
    ) -> Result<AgentOutput, ConetsError> {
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
    ) -> Result<(AgentOutput, Vec<Message>), ConetsError> {
        let tool_defs: Vec<_> = self.tools.iter().map(|t| t.definition()).collect();
        let mut progress = ProgressController::new(self.max_turns, 3);
        let mut tracker = TokenTracker::for_model(&self.model);
        let mut turn = 0;

        loop {
            if turn >= self.max_turns {
                return Err(ConetsError::ProviderError(format!(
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

            match response.finish_reason {
                FinishReason::Stop => {
                    let content = response
                        .content
                        .unwrap_or_else(|| "Task complete".to_string());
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
                    let mut tool_results = Vec::new();

                    for call in response.tool_calls {
                        info!("Executing tool: {}", call.name);
                        if let Some(hook) = &self.progress_hook {
                            hook(&format!("[tool] {}", call.name));
                        }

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
                            serde_json::json!({ "error": format!("Tool '{}' not found. Available tools: {}", call.name, self.tools.iter().map(|t| t.name()).collect::<Vec<_>>().join(", ")) })
                        };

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
                }
                FinishReason::Length => {
                    warn!("Response reached length limit.");
                    return Ok((
                        AgentOutput {
                            content: response.content.unwrap_or_default(),
                            report: tracker.format_report(),
                            summary: tracker.summary().clone(),
                        },
                        messages,
                    ));
                }
                FinishReason::Error(e) => {
                    return Err(ConetsError::ProviderError(format!("Provider error: {}", e)));
                }
            }
        }
    }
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
        ) -> Result<providers::CompletionResponse, ConetsError> {
            let mut list = self.responses.lock().unwrap();
            if list.is_empty() {
                return Err(ConetsError::ProviderError("No response left".to_string()));
            }
            Ok(list.remove(0))
        }

        async fn list_models(&self) -> Result<Vec<ModelInfo>, ConetsError> {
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
        ) -> Result<serde_json::Value, ConetsError> {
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
        };

        let out = agent.run("hi".to_string(), &ctx).await.unwrap();
        assert_eq!(out.content, "Hello there");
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
        };

        let out = agent.run("run echo".to_string(), &ctx).await.unwrap();
        assert_eq!(out.content, "Tool succeeded");
    }
}

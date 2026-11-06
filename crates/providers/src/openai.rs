use crate::{
    CompletionRequest, CompletionResponse, FinishReason, Message, ModelInfo, Provider,
    ProviderCapabilities, Role, ToolCall, UsageMetrics,
};
use async_trait::async_trait;
use cudots_core::errors::CudotsError;
use reqwest::Client;
use serde::{Deserialize, Serialize};

pub struct OpenAIProvider {
    client: Client,
    api_key: String,
    base_url: String,
    max_tokens: Option<u32>,
}

impl OpenAIProvider {
    pub fn new(api_key: String) -> Self {
        Self {
            client: Client::new(),
            api_key,
            base_url: "https://api.openai.com/v1/chat/completions".to_string(),
            max_tokens: Some(4096),
        }
    }

    pub fn with_base_url(mut self, url: String) -> Self {
        self.base_url = url;
        self
    }

    pub fn with_max_tokens(mut self, max: u32) -> Self {
        self.max_tokens = Some(max);
        self
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ChatToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChatToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub call_type: String,
    pub function: ChatFunctionCall,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ChatFunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Serialize, Debug)]
pub struct ChatTool {
    #[serde(rename = "type")]
    pub tool_type: String,
    pub function: ChatFunctionDefinition,
}

#[derive(Serialize, Debug)]
pub struct ChatFunctionDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Serialize, Debug)]
pub struct ChatRequest {
    pub model: String,
    pub messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<ChatTool>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_choice: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_completion_tokens: Option<u32>,
}

#[derive(Deserialize, Debug)]
pub struct ChatResponse {
    pub id: Option<String>,
    pub choices: Option<Vec<ChatChoice>>,
    pub usage: Option<ChatUsage>,
    pub error: Option<ChatError>,
}

#[derive(Deserialize, Debug)]
pub struct ChatChoice {
    pub message: ChatChoiceMessage,
    pub finish_reason: Option<String>,
}

#[allow(dead_code)]
#[derive(Deserialize, Debug)]
pub struct ChatChoiceMessage {
    pub role: String,
    pub content: Option<String>,
    pub tool_calls: Option<Vec<ChatToolCall>>,
}

#[allow(dead_code)]
#[derive(Deserialize, Debug)]
pub struct ChatUsage {
    pub prompt_tokens: Option<u32>,
    pub completion_tokens: Option<u32>,
    pub total_tokens: Option<u32>,
}

#[allow(dead_code)]
#[derive(Deserialize, Debug)]
pub struct ChatError {
    pub message: String,
    pub code: Option<serde_json::Value>,
}

pub fn convert_messages_to_chat_messages(messages: Vec<Message>) -> Vec<ChatMessage> {
    let mut out = Vec::new();
    for msg in messages {
        match msg.role {
            Role::System => {
                out.push(ChatMessage {
                    role: "system".to_string(),
                    content: Some(msg.content),
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                });
            }
            Role::User => {
                out.push(ChatMessage {
                    role: "user".to_string(),
                    content: Some(msg.content),
                    tool_calls: None,
                    tool_call_id: None,
                    name: None,
                });
            }
            Role::Assistant => {
                let tool_calls = msg.tool_calls.map(|tcs| {
                    tcs.into_iter()
                        .map(|tc| ChatToolCall {
                            id: tc.id,
                            call_type: "function".to_string(),
                            function: ChatFunctionCall {
                                name: tc.name,
                                arguments: tc.arguments.to_string(),
                            },
                        })
                        .collect()
                });
                out.push(ChatMessage {
                    role: "assistant".to_string(),
                    content: if msg.content.is_empty() {
                        None
                    } else {
                        Some(msg.content)
                    },
                    tool_calls,
                    tool_call_id: None,
                    name: None,
                });
            }
            Role::Tool => {
                if let Some(results) = msg.tool_results {
                    for res in results {
                        out.push(ChatMessage {
                            role: "tool".to_string(),
                            content: Some(res.result.to_string()),
                            tool_calls: None,
                            tool_call_id: Some(res.tool_call_id),
                            name: Some(res.name),
                        });
                    }
                }
            }
        }
    }
    out
}

pub fn parse_chat_response(
    data: ChatResponse,
    default_id: &str,
) -> Result<CompletionResponse, CudotsError> {
    if let Some(err) = data.error {
        return Err(CudotsError::ProviderError(format!(
            "OpenAI API error: {}",
            err.message
        )));
    }

    let mut choices = data.choices.unwrap_or_default();
    let choice = choices.pop().ok_or_else(|| {
        CudotsError::ProviderError("No choices returned in OpenAI response".to_string())
    })?;

    let mut tool_calls = Vec::new();
    if let Some(tcs) = choice.message.tool_calls {
        for tc in tcs {
            let parsed_args: serde_json::Value = serde_json::from_str(&tc.function.arguments)
                .unwrap_or(serde_json::Value::String(tc.function.arguments));
            tool_calls.push(ToolCall {
                id: tc.id,
                name: tc.function.name,
                arguments: parsed_args,
                thought_signature: None,
            });
        }
    }

    let finish_reason = match choice.finish_reason.as_deref() {
        Some("stop") => FinishReason::Stop,
        Some("tool_calls") | Some("function_call") => FinishReason::ToolCalls,
        Some("length") => FinishReason::Length,
        Some(other) => {
            if !tool_calls.is_empty() {
                FinishReason::ToolCalls
            } else {
                FinishReason::Error(other.to_string())
            }
        }
        None => {
            if !tool_calls.is_empty() {
                FinishReason::ToolCalls
            } else {
                FinishReason::Stop
            }
        }
    };

    let usage = UsageMetrics {
        input_tokens: data
            .usage
            .as_ref()
            .and_then(|u| u.prompt_tokens)
            .unwrap_or(0),
        output_tokens: data
            .usage
            .as_ref()
            .and_then(|u| u.completion_tokens)
            .unwrap_or(0),
        cached_tokens: None,
        total_cost_estimate: None,
    };

    Ok(CompletionResponse {
        id: data.id.unwrap_or_else(|| default_id.to_string()),
        content: choice.message.content,
        tool_calls,
        usage,
        finish_reason,
    })
}

#[async_trait]
impl Provider for OpenAIProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            supports_tool_calling: true,
            supports_streaming: true,
            native_context_caching: false,
        }
    }

    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> Result<CompletionResponse, CudotsError> {
        let chat_messages = convert_messages_to_chat_messages(request.messages);

        let tools = if request.tools.is_empty() {
            None
        } else {
            Some(
                request
                    .tools
                    .into_iter()
                    .map(|t| ChatTool {
                        tool_type: "function".to_string(),
                        function: ChatFunctionDefinition {
                            name: t.name,
                            description: t.description,
                            parameters: t.parameters,
                        },
                    })
                    .collect(),
            )
        };

        let is_reasoning_model = request.model.starts_with("o1") || request.model.starts_with("o3");

        let (temperature, max_tokens, max_completion_tokens) = if is_reasoning_model {
            // Reasoning models (o1, o3-mini) do not accept temperature and use max_completion_tokens
            (None, None, self.max_tokens)
        } else {
            (request.temperature, self.max_tokens, None)
        };

        let tool_choice = tools.as_ref().map(|_| match request.tool_choice {
            crate::ToolChoice::Required => "required".to_string(),
            crate::ToolChoice::Auto => "auto".to_string(),
        });
        let chat_req = ChatRequest {
            model: request.model.clone(),
            messages: chat_messages,
            tools,
            tool_choice,
            temperature,
            max_tokens,
            max_completion_tokens,
        };

        let res = self
            .client
            .post(&self.base_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(&chat_req)
            .send()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        let status = res.status();
        let body_text = res
            .text()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        if !status.is_success() {
            if let Ok(err_data) = serde_json::from_str::<ChatResponse>(&body_text) {
                if let Some(err) = err_data.error {
                    return Err(CudotsError::ProviderError(format!(
                        "OpenAI API error (HTTP {}): {}",
                        status.as_u16(),
                        err.message
                    )));
                }
            }
            return Err(CudotsError::ProviderError(format!(
                "OpenAI API request failed (HTTP {}): {}",
                status.as_u16(),
                body_text
            )));
        }

        let chat_resp: ChatResponse = serde_json::from_str(&body_text).map_err(|e| {
            CudotsError::ProviderError(format!(
                "Failed to deserialize OpenAI response: {}. Body: {}",
                e, body_text
            ))
        })?;

        parse_chat_response(chat_resp, &request.model)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
        Ok(vec![
            ModelInfo {
                id: "gpt-4o".to_string(),
                name: Some("GPT-4o (ChatGPT)".to_string()),
                description: Some("Flagship multimodal omni reasoning model".to_string()),
                context_length: Some(128_000),
            },
            ModelInfo {
                id: "gpt-4o-mini".to_string(),
                name: Some("GPT-4o Mini".to_string()),
                description: Some("Fast, affordable lightweight model".to_string()),
                context_length: Some(128_000),
            },
            ModelInfo {
                id: "o3-mini".to_string(),
                name: Some("o3-mini".to_string()),
                description: Some("High-intelligence reasoning for coding & math".to_string()),
                context_length: Some(200_000),
            },
            ModelInfo {
                id: "o1".to_string(),
                name: Some("o1".to_string()),
                description: Some("Deep reasoning flagship model".to_string()),
                context_length: Some(200_000),
            },
            ModelInfo {
                id: "o1-mini".to_string(),
                name: Some("o1-mini".to_string()),
                description: Some("Fast STEM & coding reasoning model".to_string()),
                context_length: Some(128_000),
            },
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ToolResult;

    #[test]
    fn test_convert_messages_with_tool_call() {
        let msgs = vec![
            Message {
                role: Role::User,
                content: "Run test".to_string(),
                tool_calls: None,
                tool_results: None,
            },
            Message {
                role: Role::Assistant,
                content: "".to_string(),
                tool_calls: Some(vec![ToolCall {
                    id: "call_abc".to_string(),
                    name: "execute_cmd".to_string(),
                    arguments: serde_json::json!({"command": "ls"}),
                    thought_signature: None,
                }]),
                tool_results: None,
            },
            Message {
                role: Role::Tool,
                content: "".to_string(),
                tool_calls: None,
                tool_results: Some(vec![ToolResult {
                    tool_call_id: "call_abc".to_string(),
                    name: "execute_cmd".to_string(),
                    result: serde_json::json!({"status": 0}),
                }]),
            },
        ];

        let converted = convert_messages_to_chat_messages(msgs);
        assert_eq!(converted.len(), 3);
        assert_eq!(converted[0].role, "user");
        assert_eq!(converted[1].role, "assistant");
        assert!(converted[1].tool_calls.is_some());
        assert_eq!(converted[2].role, "tool");
        assert_eq!(converted[2].tool_call_id.as_deref(), Some("call_abc"));
    }

    #[test]
    fn test_parse_chat_response_content() {
        let json = r#"{
            "id": "chatcmpl-123",
            "choices": [{
                "message": {
                    "role": "assistant",
                    "content": "Hello, human!"
                },
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 10,
                "completion_tokens": 5,
                "total_tokens": 15
            }
        }"#;

        let chat_resp: ChatResponse = serde_json::from_str(json).unwrap();
        let resp = parse_chat_response(chat_resp, "default").unwrap();
        assert_eq!(resp.id, "chatcmpl-123");
        assert_eq!(resp.content.as_deref(), Some("Hello, human!"));
        assert_eq!(resp.finish_reason, FinishReason::Stop);
        assert_eq!(resp.usage.input_tokens, 10);
        assert_eq!(resp.usage.output_tokens, 5);
    }
}

use crate::{
    CompletionRequest, CompletionResponse, FinishReason, Message, ModelInfo, Provider,
    ProviderCapabilities, Role, ToolCall, UsageMetrics,
};
use async_trait::async_trait;
use cudots_core::errors::CudotsError;
use reqwest::Client;
use serde::{Deserialize, Serialize};

pub struct OpenRouterProvider {
    client: Client,
    api_key: String,
    base_url: String,
    max_tokens: Option<u32>,
}

impl OpenRouterProvider {
    pub fn new(api_key: String) -> Self {
        Self {
            client: Client::new(),
            api_key,
            base_url: "https://openrouter.ai/api/v1/chat/completions".to_string(),
            max_tokens: Some(3000),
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
            "API error: {}",
            err.message
        )));
    }

    let mut choices = data.choices.unwrap_or_default();
    let choice = choices
        .pop()
        .ok_or_else(|| CudotsError::ProviderError("No choices returned in response".to_string()))?;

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
impl Provider for OpenRouterProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            supports_tool_calling: true,
            supports_streaming: false,
            native_context_caching: true,
        }
    }

    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> Result<CompletionResponse, CudotsError> {
        let messages = convert_messages_to_chat_messages(request.messages);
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

        let model = match request.model.as_str() {
            "anthropic/claude-3.5-sonnet"
            | "claude-3.5-sonnet"
            | "anthropic/claude-3-5-sonnet-20241022" => "anthropic/claude-sonnet-5.5".to_string(),
            other => other.to_string(),
        };

        let tool_choice = tools.as_ref().map(|_| match request.tool_choice {
            crate::ToolChoice::Required => "required".to_string(),
            crate::ToolChoice::Auto => "auto".to_string(),
        });
        let req_body = ChatRequest {
            model,
            messages,
            tools,
            tool_choice,
            temperature: request.temperature,
            max_tokens: self.max_tokens.or(Some(3000)),
        };

        let res = self
            .client
            .post(&self.base_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("HTTP-Referer", "https://github.com/norz/cudots")
            .header("X-Title", "Cudots Coding Agent")
            .json(&req_body)
            .send()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            let parsed_msg = serde_json::from_str::<serde_json::Value>(&text)
                .ok()
                .and_then(|v| {
                    v.get("error")
                        .and_then(|e| e.get("message"))
                        .and_then(|m| m.as_str().map(|s| s.to_string()))
                })
                .unwrap_or_else(|| text.clone());
            return Err(CudotsError::ProviderError(format!(
                "OpenRouter API error ({}): {}",
                status, parsed_msg
            )));
        }

        let data: ChatResponse = res
            .json()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        let fallback_id = format!("gen-{}", uuid::Uuid::new_v4());
        parse_chat_response(data, &fallback_id)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
        // `/models` is the public catalog. `/models/user` is the subset this
        // key can call. Do not fall back to the public list.
        let mut url = crate::model_list::openrouter_user_models_request_url(&self.base_url);
        let today = crate::model_list::utc_today();
        let mut models = Vec::new();
        let mut seen = std::collections::HashSet::new();

        for _ in 0..20 {
            if !seen.insert(url.clone()) {
                break;
            }
            let res = self
                .client
                .get(&url)
                .header("Authorization", format!("Bearer {}", self.api_key))
                .send()
                .await
                .map_err(|err| {
                    CudotsError::ProviderError(crate::model_list::brief_provider_message(
                        &err.to_string(),
                        &self.api_key,
                    ))
                })?;

            let status = res.status();
            let body = res.text().await.map_err(|err| {
                CudotsError::ProviderError(crate::model_list::brief_provider_message(
                    &err.to_string(),
                    &self.api_key,
                ))
            })?;
            if !status.is_success() {
                let message = format!(
                    "OpenRouter model list failed (HTTP {}): {}",
                    status.as_u16(),
                    crate::model_list::brief_provider_message(&body, &self.api_key)
                );
                if models.is_empty() {
                    return Err(CudotsError::ProviderError(message));
                }
                break;
            }
            let page = match crate::model_list::parse_openrouter_model_page(&body, &today) {
                Ok(page) => page,
                Err(err) if models.is_empty() => return Err(err),
                Err(_) => break,
            };
            models.extend(page.models);
            let Some(next) = page.next else {
                break;
            };
            let Some(next_url) = crate::model_list::resolve_next_url(&url, &next) else {
                break;
            };
            url = crate::model_list::with_text_output_modality(next_url);
        }

        Ok(crate::model_list::dedupe_models(models))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_choice_auto_is_serialized_for_tool_requests() {
        let request = ChatRequest {
            model: "codestral-latest".to_string(),
            messages: vec![ChatMessage {
                role: "user".to_string(),
                content: Some("inspect the project".to_string()),
                tool_calls: None,
                tool_call_id: None,
                name: None,
            }],
            tools: Some(vec![ChatTool {
                tool_type: "function".to_string(),
                function: ChatFunctionDefinition {
                    name: "list_files".to_string(),
                    description: "List files".to_string(),
                    parameters: serde_json::json!({"type": "object"}),
                },
            }]),
            tool_choice: Some("auto".to_string()),
            temperature: None,
            max_tokens: Some(3000),
        };

        let value = serde_json::to_value(request).unwrap();
        assert_eq!(value["tool_choice"], "auto");
        assert_eq!(value["tools"][0]["function"]["name"], "list_files");
    }
}

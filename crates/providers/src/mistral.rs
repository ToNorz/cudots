use crate::{
    openrouter::{
        convert_messages_to_chat_messages, parse_chat_response, ChatFunctionDefinition,
        ChatRequest, ChatResponse, ChatTool,
    },
    CompletionRequest, CompletionResponse, ModelInfo, Provider, ProviderCapabilities,
};
use async_trait::async_trait;
use cudots_core::errors::CudotsError;
use reqwest::Client;
use serde::Deserialize;

pub struct MistralProvider {
    client: Client,
    api_key: String,
    base_url: String,
}

impl MistralProvider {
    pub fn new(api_key: String) -> Self {
        Self {
            client: Client::new(),
            api_key,
            base_url: "https://api.mistral.ai/v1/chat/completions".to_string(),
        }
    }

    pub fn with_base_url(mut self, url: String) -> Self {
        self.base_url = url;
        self
    }
}

#[derive(Deserialize)]
struct MistralModelsResp {
    data: Option<Vec<MistralModelItem>>,
}

#[derive(Deserialize)]
struct MistralModelItem {
    id: String,
    description: Option<String>,
}

#[async_trait]
impl Provider for MistralProvider {
    fn capabilities(&self) -> ProviderCapabilities {
        ProviderCapabilities {
            supports_tool_calling: true,
            supports_streaming: false,
            native_context_caching: false,
        }
    }

    async fn complete(
        &self,
        request: CompletionRequest,
    ) -> Result<CompletionResponse, CudotsError> {
        // Codestral sometimes ignores an `auto` tool choice on the initial
        // turn and answers with a capability disclaimer instead of emitting a
        // tool call. Require one tool call initially, then return to `auto`
        // after tool results so the model can finish with a normal answer.
        let initial_turn = !request
            .messages
            .iter()
            .any(|message| matches!(message.role, crate::Role::Tool));
        let require_initial_tool = request.tool_choice == crate::ToolChoice::Required
            || (initial_turn && requires_initial_tool_call(&request.messages));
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

        let tool_choice = tools.as_ref().map(|_| {
            if require_initial_tool {
                "any".to_string()
            } else {
                "auto".to_string()
            }
        });
        let req_body = ChatRequest {
            model: request.model,
            messages,
            tools,
            tool_choice,
            temperature: request.temperature,
            max_tokens: None,
        };

        let res = self
            .client
            .post(&self.base_url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(&req_body)
            .send()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(CudotsError::ProviderError(format!(
                "Mistral API error: {}",
                text
            )));
        }

        let data: ChatResponse = res
            .json()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        let fallback_id = format!("mistral-{}", uuid::Uuid::new_v4());
        parse_chat_response(data, &fallback_id)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
        let url = "https://api.mistral.ai/v1/models";
        let res = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(CudotsError::ProviderError(format!(
                "Mistral ListModels error: {}",
                text
            )));
        }

        let data: MistralModelsResp = res
            .json()
            .await
            .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

        let mut out = Vec::new();
        for m in data.data.unwrap_or_default() {
            out.push(ModelInfo {
                id: m.id.clone(),
                name: Some(m.id),
                description: m.description,
                context_length: None,
            });
        }
        Ok(out)
    }
}

fn requires_initial_tool_call(messages: &[crate::Message]) -> bool {
    let Some(prompt) = messages
        .iter()
        .rev()
        .find(|message| matches!(message.role, crate::Role::User))
        .map(|message| message.content.to_lowercase())
    else {
        return false;
    };

    [
        "build",
        "create",
        "edit",
        "fix",
        "implement",
        "modify",
        "refactor",
        "test",
        "run",
        "inspect",
        "analyz",
        "web ui",
        "website",
        "web app",
        "file",
        "codebase",
        "project",
        "repository",
        "git",
        "commit",
        "push",
    ]
    .iter()
    .any(|keyword| prompt.contains(keyword))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, Role};

    fn user_prompt(content: &str) -> Vec<Message> {
        vec![Message {
            role: Role::User,
            content: content.to_string(),
            tool_calls: None,
            tool_results: None,
        }]
    }

    #[test]
    fn only_actionable_requests_require_an_initial_tool_call() {
        assert!(requires_initial_tool_call(&user_prompt(
            "Build me a React based web UI"
        )));
        assert!(requires_initial_tool_call(&user_prompt(
            "Inspect the project and fix the failing test"
        )));
        assert!(!requires_initial_tool_call(&user_prompt("What is Rust?")));
        assert!(!requires_initial_tool_call(&user_prompt(
            "Hello, how are you?"
        )));
        assert!(requires_initial_tool_call(&user_prompt(
            "push my local changes to git with message fixed prompt ui"
        )));
    }
}

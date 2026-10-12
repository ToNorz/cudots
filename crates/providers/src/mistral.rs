use crate::{
    openrouter::{
        convert_messages_to_chat_messages, parse_chat_response, ChatFunctionDefinition,
        ChatRequest, ChatResponse, ChatTool,
    },
    CompletionRequest, CompletionResponse, ModelInfo, Provider, ProviderCapabilities,
};
use async_trait::async_trait;
use conets_core::errors::ConetsError;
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
    ) -> Result<CompletionResponse, ConetsError> {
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

        let req_body = ChatRequest {
            model: request.model,
            messages,
            tools,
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
            .map_err(|e| ConetsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(ConetsError::ProviderError(format!(
                "Mistral API error: {}",
                text
            )));
        }

        let data: ChatResponse = res
            .json()
            .await
            .map_err(|e| ConetsError::ProviderError(e.to_string()))?;

        let fallback_id = format!("mistral-{}", uuid::Uuid::new_v4());
        parse_chat_response(data, &fallback_id)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, ConetsError> {
        let url = "https://api.mistral.ai/v1/models";
        let res = self
            .client
            .get(url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .send()
            .await
            .map_err(|e| ConetsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let text = res.text().await.unwrap_or_default();
            return Err(ConetsError::ProviderError(format!(
                "Mistral ListModels error: {}",
                text
            )));
        }

        let data: MistralModelsResp = res
            .json()
            .await
            .map_err(|e| ConetsError::ProviderError(e.to_string()))?;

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

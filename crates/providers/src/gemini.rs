use crate::{
    CompletionRequest, CompletionResponse, FinishReason, ModelInfo, Provider, ProviderCapabilities,
    Role, ToolCall, UsageMetrics,
};
use async_trait::async_trait;
use cunets_core::errors::CunetsError;
use reqwest::Client;
use serde::{Deserialize, Serialize};

pub struct GeminiProvider {
    client: Client,
    api_key: String,
    base_url: Option<String>,
}

impl GeminiProvider {
    pub fn new(api_key: String) -> Self {
        let client = Client::builder()
            .timeout(std::time::Duration::from_secs(60))
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            client,
            api_key,
            base_url: None,
        }
    }

    pub fn with_base_url(mut self, url: String) -> Self {
        self.base_url = Some(url);
        self
    }
}

// Minimal Gemini REST types
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct GeminiRequest {
    pub contents: Vec<Content>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tools: Option<Vec<Tool>>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "generationConfig")]
    pub generation_config: Option<GenerationConfig>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Content {
    pub role: String,
    pub parts: Vec<Part>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Default, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Part {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_call: Option<GeminiFunctionCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub function_response: Option<GeminiFunctionResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct GeminiFunctionCall {
    pub name: String,
    #[serde(default)]
    pub args: serde_json::Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone)]
pub struct GeminiFunctionResponse {
    pub name: String,
    pub response: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Tool {
    pub function_declarations: Vec<FunctionDeclaration>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct FunctionDeclaration {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct GenerationConfig {
    pub temperature: Option<f32>,
}

#[derive(Deserialize, Debug)]
pub struct GeminiResponse {
    pub candidates: Option<Vec<Candidate>>,
    #[serde(rename = "usageMetadata")]
    pub usage_metadata: Option<UsageMetadata>,
}

#[derive(Deserialize, Debug)]
pub struct Candidate {
    pub content: Content,
    #[serde(rename = "finishReason")]
    pub finish_reason: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UsageMetadata {
    pub prompt_token_count: Option<u32>,
    pub candidates_token_count: Option<u32>,
}

pub fn build_gemini_request(request: CompletionRequest) -> GeminiRequest {
    let mut contents = Vec::new();
    for msg in request.messages {
        let role = match msg.role {
            Role::User | Role::System | Role::Tool => "user".to_string(),
            Role::Assistant => "model".to_string(),
        };

        let mut parts = Vec::new();
        if !msg.content.is_empty() {
            parts.push(Part {
                text: Some(msg.content.clone()),
                ..Default::default()
            });
        }

        if let Some(calls) = msg.tool_calls {
            for call in calls {
                parts.push(Part {
                    function_call: Some(GeminiFunctionCall {
                        name: call.name,
                        args: call.arguments,
                        id: Some(call.id),
                    }),
                    thought_signature: call.thought_signature,
                    ..Default::default()
                });
            }
        }
        if let Some(results) = msg.tool_results {
            for result in results {
                let wrapped_response = if result.result.is_object() {
                    result.result
                } else {
                    serde_json::json!({ "output": result.result })
                };
                parts.push(Part {
                    function_response: Some(GeminiFunctionResponse {
                        name: result.name,
                        response: wrapped_response,
                    }),
                    ..Default::default()
                });
            }
        }

        if parts.is_empty() {
            parts.push(Part {
                text: Some(" ".to_string()),
                ..Default::default()
            });
        }

        contents.push(Content { role, parts });
    }

    let tools = if request.tools.is_empty() {
        None
    } else {
        let declarations: Vec<_> = request
            .tools
            .into_iter()
            .map(|t| FunctionDeclaration {
                name: t.name,
                description: t.description,
                parameters: t.parameters,
            })
            .collect();
        Some(vec![Tool {
            function_declarations: declarations,
        }])
    };

    GeminiRequest {
        contents,
        tools,
        generation_config: Some(GenerationConfig {
            temperature: request.temperature,
        }),
    }
}

pub fn parse_gemini_response(
    mut data: GeminiResponse,
    default_id: &str,
) -> Result<CompletionResponse, CunetsError> {
    let candidate = data
        .candidates
        .as_mut()
        .and_then(|c| c.pop())
        .ok_or_else(|| CunetsError::ProviderError("No candidate returned".to_string()))?;

    let mut content = String::new();
    let mut tool_calls = Vec::new();

    for part in candidate.content.parts {
        if let Some(t) = part.text {
            content.push_str(&t);
        }
        if let Some(fc) = part.function_call {
            let id = fc
                .id
                .unwrap_or_else(|| format!("call_{}", uuid::Uuid::new_v4()));
            tool_calls.push(ToolCall {
                id,
                name: fc.name,
                arguments: fc.args,
                thought_signature: part.thought_signature,
            });
        }
    }

    let finish_reason = match candidate.finish_reason.as_deref() {
        Some("STOP") => {
            if tool_calls.is_empty() {
                FinishReason::Stop
            } else {
                FinishReason::ToolCalls
            }
        }
        Some(_) if !tool_calls.is_empty() => FinishReason::ToolCalls,
        Some(other) => FinishReason::Error(other.to_string()),
        None => {
            if tool_calls.is_empty() {
                FinishReason::Stop
            } else {
                FinishReason::ToolCalls
            }
        }
    };

    let usage = UsageMetrics {
        input_tokens: data
            .usage_metadata
            .as_ref()
            .and_then(|u| u.prompt_token_count)
            .unwrap_or(0),
        output_tokens: data
            .usage_metadata
            .as_ref()
            .and_then(|u| u.candidates_token_count)
            .unwrap_or(0),
        cached_tokens: None,
        total_cost_estimate: None,
    };

    Ok(CompletionResponse {
        id: default_id.to_string(),
        content: if content.is_empty() {
            None
        } else {
            Some(content)
        },
        tool_calls,
        usage,
        finish_reason,
    })
}

#[derive(Deserialize)]
struct GeminiModelListResp {
    models: Option<Vec<GeminiModelItem>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeminiModelItem {
    name: String,
    display_name: Option<String>,
    description: Option<String>,
    input_token_limit: Option<u32>,
    supported_generation_methods: Option<Vec<String>>,
}

#[async_trait]
impl Provider for GeminiProvider {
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
    ) -> Result<CompletionResponse, CunetsError> {
        let clean_model = request
            .model
            .strip_prefix("models/")
            .unwrap_or(&request.model);

        let url = if let Some(base) = &self.base_url {
            format!(
                "{}/models/{}:generateContent?key={}",
                base, clean_model, self.api_key
            )
        } else {
            format!(
                "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent?key={}",
                clean_model, self.api_key
            )
        };

        let req_body = build_gemini_request(request);

        let mut retries = 0;
        let max_retries = 3;
        let text: String;

        loop {
            let res = self
                .client
                .post(&url)
                .json(&req_body)
                .send()
                .await
                .map_err(|e| CunetsError::ProviderError(e.to_string()))?;

            let status = res.status();
            if (status == reqwest::StatusCode::TOO_MANY_REQUESTS
                || status == reqwest::StatusCode::SERVICE_UNAVAILABLE
                || status == reqwest::StatusCode::GATEWAY_TIMEOUT)
                && retries < max_retries
            {
                retries += 1;
                let sleep_duration = std::time::Duration::from_millis(500 * (1 << retries));
                tokio::time::sleep(sleep_duration).await;
                continue;
            }

            if !status.is_success() {
                let err_text = res.text().await.unwrap_or_default();
                return Err(CunetsError::ProviderError(format!(
                    "API error: {}",
                    err_text
                )));
            }

            text = res
                .text()
                .await
                .map_err(|e| CunetsError::ProviderError(e.to_string()))?;
            break;
        }

        let data: GeminiResponse = serde_json::from_str(&text).map_err(|e| {
            CunetsError::ProviderError(format!("JSON decode error: {} - Raw: {}", e, text))
        })?;

        let id = uuid::Uuid::new_v4().to_string();
        parse_gemini_response(data, &id)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, CunetsError> {
        let url = if let Some(base) = &self.base_url {
            format!("{}/models?key={}", base, self.api_key)
        } else {
            format!(
                "https://generativelanguage.googleapis.com/v1beta/models?key={}",
                self.api_key
            )
        };

        let res = self
            .client
            .get(&url)
            .send()
            .await
            .map_err(|e| CunetsError::ProviderError(e.to_string()))?;

        if !res.status().is_success() {
            let err_text = res.text().await.unwrap_or_default();
            return Err(CunetsError::ProviderError(format!(
                "API error: {}",
                err_text
            )));
        }

        let data: GeminiModelListResp = res
            .json()
            .await
            .map_err(|e| CunetsError::ProviderError(e.to_string()))?;

        let models = data
            .models
            .unwrap_or_default()
            .into_iter()
            .filter(|m| {
                m.supported_generation_methods
                    .as_ref()
                    .map(|methods| methods.iter().any(|meth| meth == "generateContent"))
                    .unwrap_or(false)
            })
            .map(|m| ModelInfo {
                id: m
                    .name
                    .strip_prefix("models/")
                    .unwrap_or(&m.name)
                    .to_string(),
                name: m.display_name.or(Some(m.name.clone())),
                description: m.description,
                context_length: m.input_token_limit,
            })
            .collect();

        Ok(models)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Message;

    #[test]
    fn test_build_gemini_request() {
        let req = CompletionRequest {
            model: "gemini-1.5-pro".to_string(),
            messages: vec![Message {
                role: Role::User,
                content: "Hello".to_string(),
                tool_calls: None,
                tool_results: None,
            }],
            tools: vec![],
            temperature: Some(0.7),
        };

        let gemini_req = build_gemini_request(req);
        assert_eq!(gemini_req.contents.len(), 1);
        assert_eq!(gemini_req.contents[0].role, "user");
        assert_eq!(
            gemini_req.contents[0].parts[0].text,
            Some("Hello".to_string())
        );
        assert!(gemini_req.tools.is_none());
        assert_eq!(gemini_req.generation_config.unwrap().temperature, Some(0.7));
    }
}

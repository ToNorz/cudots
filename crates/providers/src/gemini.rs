use crate::{
    CompletionRequest, CompletionResponse, FinishReason, ModelAccess, ModelInfo, Provider,
    ProviderCapabilities, Role, ToolCall, UsageMetrics,
};
use async_trait::async_trait;
use cudots_core::errors::CudotsError;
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
    /// Forces a real function call when the turn must execute a tool.
    #[serde(skip_serializing_if = "Option::is_none", rename = "toolConfig")]
    pub tool_config: Option<GeminiToolConfig>,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct GeminiToolConfig {
    #[serde(rename = "functionCallingConfig")]
    pub function_calling_config: GeminiFunctionCallingConfig,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct GeminiFunctionCallingConfig {
    pub mode: String,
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
    /// Gemini Schema object. Omitted when the tool takes no arguments.
    /// Empty `properties` objects make Gemini return MALFORMED_FUNCTION_CALL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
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
    /// Present when finishReason is MALFORMED_FUNCTION_CALL. Holds the call text
    /// Gemini refused to parse.
    #[serde(default, rename = "finishMessage")]
    pub finish_message: Option<String>,
}

#[derive(Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct UsageMetadata {
    pub prompt_token_count: Option<u32>,
    pub candidates_token_count: Option<u32>,
}

/// Convert a JSON Schema tool definition into a Gemini Schema object.
///
/// Gemini's REST schema `type` is an enum (`OBJECT`, `STRING`, `INTEGER`, …).
/// Sending JSON Schema's lowercase `object` / `string` makes Gemini 3 accept
/// the request and then finish with `MALFORMED_FUNCTION_CALL`. Tools with no
/// fields omit `parameters` entirely; an empty `properties` map is the same failure.
pub fn to_gemini_parameters(schema: &serde_json::Value) -> Option<serde_json::Value> {
    let obj = schema.as_object()?;
    if let Some(props) = obj.get("properties") {
        if props.as_object().is_some_and(|props| props.is_empty()) {
            return None;
        }
    }
    Some(rewrite_gemini_schema(schema))
}

fn rewrite_gemini_schema(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, child) in map {
                if matches!(
                    key.as_str(),
                    "additionalProperties"
                        | "$schema"
                        | "$ref"
                        | "$defs"
                        | "default"
                        | "examples"
                        | "example"
                        | "anyOf"
                        | "oneOf"
                        | "allOf"
                ) {
                    continue;
                }
                if key == "type" {
                    if let Some(type_name) = child.as_str() {
                        out.insert(
                            key.clone(),
                            serde_json::Value::String(gemini_schema_type(type_name)),
                        );
                        continue;
                    }
                }
                out.insert(key.clone(), rewrite_gemini_schema(child));
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.iter().map(rewrite_gemini_schema).collect())
        }
        other => other.clone(),
    }
}

fn gemini_schema_type(type_name: &str) -> String {
    match type_name.to_ascii_lowercase().as_str() {
        "object" => "OBJECT".to_string(),
        "string" => "STRING".to_string(),
        "integer" => "INTEGER".to_string(),
        "number" => "NUMBER".to_string(),
        "boolean" => "BOOLEAN".to_string(),
        "array" => "ARRAY".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

pub fn build_gemini_request(request: CompletionRequest) -> GeminiRequest {
    let require_tool = request.tool_choice == crate::ToolChoice::Required;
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
                parameters: to_gemini_parameters(&t.parameters),
            })
            .collect();
        Some(vec![Tool {
            function_declarations: declarations,
        }])
    };

    let tool_config = if require_tool && tools.is_some() {
        Some(GeminiToolConfig {
            function_calling_config: GeminiFunctionCallingConfig {
                mode: "ANY".to_string(),
            },
        })
    } else {
        None
    };

    GeminiRequest {
        contents,
        tools,
        generation_config: Some(GenerationConfig {
            temperature: request.temperature,
        }),
        tool_config,
    }
}

pub fn parse_gemini_response(
    mut data: GeminiResponse,
    default_id: &str,
) -> Result<CompletionResponse, CudotsError> {
    let candidate = data
        .candidates
        .as_mut()
        .and_then(|c| c.pop())
        .ok_or_else(|| CudotsError::ProviderError("No candidate returned".to_string()))?;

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
        Some("MALFORMED_FUNCTION_CALL") if tool_calls.is_empty() => {
            let mut msg = "Gemini returned a malformed function call.".to_string();
            if let Some(detail) = candidate
                .finish_message
                .as_deref()
                .map(str::trim)
                .filter(|detail| !detail.is_empty())
            {
                msg.push(' ');
                msg.push_str(detail);
            }
            let text = content.trim();
            if !text.is_empty() {
                msg.push(' ');
                msg.push_str(text);
            }
            FinishReason::Error(msg)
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
    ) -> Result<CompletionResponse, CudotsError> {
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
                .map_err(|e| CudotsError::ProviderError(e.to_string()))?;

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
                return Err(CudotsError::ProviderError(format!(
                    "API error: {}",
                    err_text
                )));
            }

            text = res
                .text()
                .await
                .map_err(|e| CudotsError::ProviderError(e.to_string()))?;
            break;
        }

        let data: GeminiResponse = serde_json::from_str(&text).map_err(|e| {
            CudotsError::ProviderError(format!("JSON decode error: {} - Raw: {}", e, text))
        })?;

        let id = uuid::Uuid::new_v4().to_string();
        parse_gemini_response(data, &id)
    }

    /// Sends a one-token request. The key goes in a header, not the URL, so
    /// it cannot leak through an error message.
    ///
    /// Google refuses a model within a second, while thinking models can take
    /// half a minute to produce even one token. So a request still running
    /// after a few seconds was accepted, and counts as available.
    async fn check_model_access(&self, model: &str) -> ModelAccess {
        let model = model.strip_prefix("models/").unwrap_or(model);
        let base = self
            .base_url
            .as_deref()
            .unwrap_or("https://generativelanguage.googleapis.com/v1beta");
        let body = serde_json::json!({
            "contents": [{ "parts": [{ "text": "hi" }] }],
            "generationConfig": { "maxOutputTokens": 1 },
        });
        let response = self
            .client
            .post(format!("{base}/models/{model}:generateContent"))
            .header("x-goog-api-key", &self.api_key)
            .timeout(std::time::Duration::from_secs(8))
            .json(&body)
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) if err.is_timeout() && !err.is_connect() => return ModelAccess::Available,
            Err(_) => return ModelAccess::Unknown,
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        crate::model_list::gemini_model_access(status, &text)
    }

    async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
        let endpoint = crate::model_list::gemini_models_endpoint(self.base_url.as_deref());
        let mut page_token: Option<String> = None;
        let mut seen_tokens = std::collections::HashSet::new();
        let mut models = Vec::new();

        // The list is paged. Stop after a repeated token so a bad cursor
        // cannot loop forever.
        for _ in 0..20 {
            let url = crate::model_list::gemini_models_page_url(
                &endpoint,
                &self.api_key,
                page_token.as_deref(),
            )?;
            let res = self.client.get(&url).send().await.map_err(|err| {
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
                    "Gemini model list failed (HTTP {}): {}",
                    status.as_u16(),
                    crate::model_list::brief_provider_message(&body, &self.api_key)
                );
                if models.is_empty() {
                    return Err(CudotsError::ProviderError(message));
                }
                break;
            }
            let page = match crate::model_list::parse_gemini_models_page(&body) {
                Ok(page) => page,
                Err(err) if models.is_empty() => return Err(err),
                Err(_) => break,
            };
            models.extend(page.models);
            match page.next_page_token {
                Some(token) if !token.is_empty() && seen_tokens.insert(token.clone()) => {
                    page_token = Some(token);
                }
                _ => break,
            }
        }

        Ok(crate::model_list::dedupe_models(models))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompletionRequest, FinishReason, Message, Role};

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
            tool_choice: crate::ToolChoice::Auto,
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

    #[test]
    fn gemini_tool_schema_uses_schema_types_and_drops_empty_parameters() {
        let req = CompletionRequest {
            model: "gemini-3.1-flash-lite".to_string(),
            messages: vec![Message {
                role: Role::User,
                content: "commit and push".to_string(),
                tool_calls: None,
                tool_results: None,
            }],
            tools: vec![
                crate::ToolDefinition {
                    name: "git_commit".to_string(),
                    description: "Stage and commit".to_string(),
                    parameters: serde_json::json!({
                        "type": "object",
                        "properties": {
                            "message": { "type": "string", "description": "Commit message" },
                            "files": {
                                "type": "array",
                                "items": { "type": "string" }
                            },
                            "auto_stage": { "type": "boolean" },
                            "timeout_secs": { "type": "integer" }
                        },
                        "required": ["message"],
                        "additionalProperties": false
                    }),
                },
                crate::ToolDefinition {
                    name: "inspect_git_status".to_string(),
                    description: "Show git status".to_string(),
                    parameters: serde_json::json!({ "type": "object", "properties": {} }),
                },
            ],
            temperature: None,
            tool_choice: crate::ToolChoice::Required,
        };

        let built = build_gemini_request(req);
        let decls = &built.tools.as_ref().unwrap()[0].function_declarations;
        let params = decls[0].parameters.as_ref().unwrap();
        assert_eq!(params["type"], "OBJECT");
        assert_eq!(params["properties"]["message"]["type"], "STRING");
        assert_eq!(params["properties"]["files"]["type"], "ARRAY");
        assert_eq!(params["properties"]["files"]["items"]["type"], "STRING");
        assert_eq!(params["properties"]["auto_stage"]["type"], "BOOLEAN");
        assert_eq!(params["properties"]["timeout_secs"]["type"], "INTEGER");
        assert_eq!(params["required"][0], "message");
        assert!(params.get("additionalProperties").is_none());
        assert!(decls[1].parameters.is_none());

        let json = serde_json::to_value(&built).unwrap();
        assert!(json["tools"][0]["function_declarations"][1]
            .get("parameters")
            .is_none());
        assert_eq!(json["toolConfig"]["functionCallingConfig"]["mode"], "ANY");
    }

    #[test]
    fn malformed_function_call_includes_the_finish_message() {
        let json_fixture = r#"{
            "candidates": [
                {
                    "content": { "role": "model", "parts": [] },
                    "finishReason": "MALFORMED_FUNCTION_CALL",
                    "finishMessage": "Malformed function call: default_api:git_commit{msg:fixed}"
                }
            ]
        }"#;
        let resp_data: GeminiResponse = serde_json::from_str(json_fixture).unwrap();
        let parsed = parse_gemini_response(resp_data, "test-id").unwrap();
        match parsed.finish_reason {
            FinishReason::Error(msg) => {
                assert!(msg.contains("malformed function call"));
                assert!(msg.contains("git_commit"));
            }
            other => panic!("expected error, got {other:?}"),
        }
    }
}

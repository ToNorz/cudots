//! Turn provider model-list payloads into the chat models Cudots can call.
//!
//! Each parser skips entries it cannot read. One odd model must not discard
//! the rest of the catalog the API key is allowed to use.

use crate::ModelInfo;
use cudots_core::errors::CudotsError;
use serde_json::Value;

pub struct GeminiModelPage {
    pub models: Vec<ModelInfo>,
    pub next_page_token: Option<String>,
}

pub fn brief_provider_message(message: &str, secret: &str) -> String {
    let mut clean = message.replace(['\n', '\r'], " ");
    if !secret.is_empty() {
        clean = clean.replace(secret, "****");
    }
    let mut brief: String = clean.chars().take(180).collect();
    if clean.chars().count() > 180 {
        brief.push('…');
    }
    brief
}

pub fn chat_models_url(chat_url: &str) -> String {
    let trimmed = chat_url.trim().trim_end_matches('/');
    if let Some(prefix) = trimmed.strip_suffix("/chat/completions") {
        format!("{prefix}/models")
    } else if trimmed.ends_with("/models") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/models")
    }
}

pub fn gemini_models_endpoint(base: Option<&str>) -> String {
    match base.map(str::trim).filter(|value| !value.is_empty()) {
        Some(base) => {
            let base = base.trim_end_matches('/');
            if base.ends_with("/models") {
                base.to_string()
            } else {
                format!("{base}/models")
            }
        }
        None => "https://generativelanguage.googleapis.com/v1beta/models".to_string(),
    }
}

pub fn gemini_models_page_url(
    endpoint: &str,
    api_key: &str,
    page_token: Option<&str>,
) -> Result<String, CudotsError> {
    let mut url = reqwest::Url::parse(endpoint)
        .map_err(|err| CudotsError::ProviderError(format!("Invalid Gemini models URL: {err}")))?;
    {
        let mut query = url.query_pairs_mut();
        query.append_pair("key", api_key);
        query.append_pair("pageSize", "1000");
        if let Some(token) = page_token {
            query.append_pair("pageToken", token);
        }
    }
    Ok(url.to_string())
}

pub fn dedupe_models(mut models: Vec<ModelInfo>) -> Vec<ModelInfo> {
    models.sort_by(|left, right| {
        left.id
            .to_ascii_lowercase()
            .cmp(&right.id.to_ascii_lowercase())
            .then_with(|| left.id.cmp(&right.id))
    });
    models.dedup_by(|left, right| left.id == right.id);
    models
}

pub fn parse_openai_models(body: &str) -> Result<Vec<ModelInfo>, CudotsError> {
    let value = parse_json("OpenAI", body)?;
    let data = model_array("OpenAI", &value, "data")?;
    let mut models = Vec::new();
    for item in data {
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        if !is_openai_chat_model(&id) {
            continue;
        }
        models.push(ModelInfo {
            id,
            name: string_field(item, "name"),
            description: None,
            context_length: None,
        });
    }
    Ok(dedupe_models(models))
}

pub fn parse_openrouter_models(body: &str) -> Result<Vec<ModelInfo>, CudotsError> {
    let value = parse_json("OpenRouter", body)?;
    let data = model_array("OpenRouter", &value, "data")?;
    let mut models = Vec::new();
    for item in data {
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        if !openrouter_text_chat(item) {
            continue;
        }
        models.push(ModelInfo {
            id,
            name: string_field(item, "name"),
            description: string_field(item, "description"),
            context_length: json_u32(item.get("context_length")),
        });
    }
    Ok(dedupe_models(models))
}

pub fn parse_mistral_models(body: &str) -> Result<Vec<ModelInfo>, CudotsError> {
    let value = parse_json("Mistral", body)?;
    let data = model_array("Mistral", &value, "data")?;
    let mut models = Vec::new();
    for item in data {
        let Some(id) = string_field(item, "id") else {
            continue;
        };
        if !mistral_chat_model(item, &id) {
            continue;
        }
        models.push(ModelInfo {
            id,
            name: string_field(item, "name"),
            description: string_field(item, "description"),
            context_length: json_u32(item.get("max_context_length"))
                .or_else(|| json_u32(item.get("context_length"))),
        });
    }
    Ok(dedupe_models(models))
}

pub fn parse_gemini_models_page(body: &str) -> Result<GeminiModelPage, CudotsError> {
    let value = parse_json("Gemini", body)?;
    let listed = model_array("Gemini", &value, "models")?;
    let mut models = Vec::new();
    for item in listed {
        let Some(name) = string_field(item, "name") else {
            continue;
        };
        // Tuned models use a different generate URL than this adapter calls.
        if name.starts_with("tunedModels/") {
            continue;
        }
        if !gemini_supports_generate_content(item) || !is_gemini_text_model(&name) {
            continue;
        }
        let id = name.strip_prefix("models/").unwrap_or(&name).to_string();
        if id.is_empty() {
            continue;
        }
        models.push(ModelInfo {
            id,
            name: string_field(item, "displayName").or(Some(name)),
            description: string_field(item, "description"),
            context_length: json_u32(item.get("inputTokenLimit")),
        });
    }
    let next_page_token = string_field(&value, "nextPageToken").filter(|token| !token.is_empty());
    Ok(GeminiModelPage {
        models,
        next_page_token,
    })
}

/// Chat-completions models. Embedding, speech, image, and realtime ids fail
/// when this app calls `/chat/completions`.
pub fn is_openai_chat_model(id: &str) -> bool {
    let id = id.trim();
    if id.is_empty() {
        return false;
    }
    let lower = id.to_ascii_lowercase();
    const BLOCKED: &[&str] = &[
        "embedding",
        "whisper",
        "tts",
        "dall-e",
        "dalle",
        "moderation",
        "realtime",
        "transcribe",
        "diarize",
        "audio",
        "image",
        "sora",
        "search",
        "computer-use",
        "babbage",
        "davinci",
        "curie",
        "canary",
    ];
    if BLOCKED.iter().any(|part| lower.contains(part)) {
        return false;
    }
    if lower.ends_with("-instruct") && !lower.contains("gpt-4") && !lower.contains("gpt-5") {
        return false;
    }
    lower.starts_with("gpt-")
        || lower.starts_with("chatgpt-")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4")
        || lower.starts_with("o5")
        || lower.starts_with("ft:gpt-")
        || lower.starts_with("ft:o1")
        || lower.starts_with("ft:o3")
        || lower.starts_with("ft:o4")
        || lower.starts_with("ft:o5")
        || lower.starts_with("ft:chatgpt-")
        || lower.starts_with("codex")
}

/// `generateContent` models whose responses are text. Image, video, speech,
/// and live models reject a normal text chat request.
pub fn is_gemini_text_model(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const BLOCKED: &[&str] = &[
        "image",
        "imagen",
        "veo",
        "tts",
        "audio",
        "live",
        "embedding",
        "aqa",
        "robotics",
        "computer-use",
    ];
    !BLOCKED.iter().any(|part| lower.contains(part))
}

fn gemini_supports_generate_content(item: &Value) -> bool {
    item.get("supportedGenerationMethods")
        .and_then(Value::as_array)
        .is_some_and(|methods| {
            methods
                .iter()
                .any(|method| method.as_str() == Some("generateContent"))
        })
}

fn openrouter_text_chat(item: &Value) -> bool {
    let Some(architecture) = item.get("architecture") else {
        return true;
    };
    if let Some(outputs) = architecture
        .get("output_modalities")
        .and_then(Value::as_array)
    {
        if !outputs.is_empty() {
            return outputs.iter().any(|value| {
                value
                    .as_str()
                    .is_some_and(|modality| modality.eq_ignore_ascii_case("text"))
            });
        }
    }
    if let Some(modality) = architecture.get("modality").and_then(Value::as_str) {
        if let Some((_, output)) = modality.split_once("->") {
            return output.to_ascii_lowercase().contains("text");
        }
    }
    true
}

fn mistral_chat_model(item: &Value, id: &str) -> bool {
    if item
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind.eq_ignore_ascii_case("embedding"))
    {
        return false;
    }
    match item
        .get("capabilities")
        .and_then(|caps| caps.get("completion_chat"))
    {
        Some(flag) => flag.as_bool().unwrap_or(true),
        None => !id.to_ascii_lowercase().contains("embed"),
    }
}

fn parse_json(provider: &str, body: &str) -> Result<Value, CudotsError> {
    serde_json::from_str(body).map_err(|err| {
        CudotsError::ProviderError(format!("{provider} model list was not JSON: {err}"))
    })
}

fn model_array<'a>(
    provider: &str,
    value: &'a Value,
    field: &str,
) -> Result<&'a Vec<Value>, CudotsError> {
    if let Some(items) = value.get(field).and_then(Value::as_array) {
        return Ok(items);
    }
    if let Some(message) = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .or_else(|| value.get("message").and_then(Value::as_str))
    {
        return Err(CudotsError::ProviderError(format!(
            "{provider} model list failed: {}",
            brief_provider_message(message, "")
        )));
    }
    Err(CudotsError::ProviderError(format!(
        "{provider} model list did not include models."
    )))
}

fn string_field(value: &Value, field: &str) -> Option<String> {
    value
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

pub fn json_u32(value: Option<&Value>) -> Option<u32> {
    let value = value?;
    if let Some(number) = value.as_u64() {
        return u32::try_from(number).ok();
    }
    if let Some(number) = value.as_i64() {
        return u32::try_from(number).ok();
    }
    if let Some(number) = value.as_f64() {
        return finite_u32(number);
    }
    let text = value.as_str()?.trim();
    if let Ok(number) = text.parse::<u64>() {
        return u32::try_from(number).ok();
    }
    text.parse::<f64>().ok().and_then(finite_u32)
}

fn finite_u32(number: f64) -> Option<u32> {
    if number.is_finite() && (0.0..u32::MAX as f64).contains(&number) {
        Some(number as u32)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_catalog_keeps_chat_models_and_skips_broken_entries() {
        let body = r#"{
            "data": [
                {"id": "gpt-4o", "object": "model", "owned_by": "openai"},
                {"id": "gpt-5.1", "object": "model"},
                {"id": "gpt-4o-mini", "object": "model"},
                {"id": "o3-mini", "object": "model"},
                {"id": "o4-mini", "object": "model"},
                {"id": "chatgpt-4o-latest", "object": "model"},
                {"id": "ft:gpt-4o-2024-08-06:org:name:abc", "object": "model"},
                {"id": "text-embedding-3-large", "object": "model"},
                {"id": "whisper-1", "object": "model"},
                {"id": "gpt-4o-mini-tts", "object": "model"},
                {"id": "gpt-4o-realtime-preview", "object": "model"},
                {"id": "dall-e-3", "object": "model"},
                {"id": "gpt-3.5-turbo-instruct", "object": "model"},
                {"id": "omni-moderation-latest", "object": "model"},
                {"object": "model"},
                {"id": ""}
            ]
        }"#;

        let models = parse_openai_models(body).unwrap();
        let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "chatgpt-4o-latest",
                "ft:gpt-4o-2024-08-06:org:name:abc",
                "gpt-3.5-turbo-instruct",
                "gpt-4o",
                "gpt-4o-mini",
                "gpt-5.1",
                "o3-mini",
                "o4-mini",
            ]
            .into_iter()
            .filter(|id| is_openai_chat_model(id))
            .collect::<Vec<_>>()
        );
        assert!(ids.contains(&"gpt-4o"));
        assert!(ids.contains(&"gpt-5.1"));
        assert!(ids.contains(&"o4-mini"));
        assert!(ids.contains(&"ft:gpt-4o-2024-08-06:org:name:abc"));
        assert!(!ids.iter().any(|id| id.contains("embedding")));
        assert!(!ids
            .iter()
            .any(|id| id.contains("tts") || id.contains("realtime")));
        assert!(!ids.contains(&"gpt-3.5-turbo-instruct"));
    }

    #[test]
    fn openrouter_catalog_ignores_bad_fields_and_non_text_models() {
        let body = r#"{
            "data": [
                {
                    "id": "openai/gpt-4o",
                    "name": "GPT-4o",
                    "description": "flagship",
                    "context_length": 128000,
                    "architecture": {"modality": "text+image->text", "output_modalities": ["text"]}
                },
                {
                    "id": "black-forest-labs/flux",
                    "name": "Flux",
                    "context_length": "nope",
                    "architecture": {"output_modalities": ["image"]}
                },
                {
                    "id": "embed/model",
                    "architecture": {"modality": "text->embeddings"}
                },
                {"id": 12},
                {"name": "missing id"},
                {
                    "id": "meta/llama",
                    "context_length": 131072.0,
                    "architecture": {"modality": "text->text"}
                },
                {
                    "id": "vendor/new-model",
                    "context_length": {"unexpected": true}
                }
            ]
        }"#;

        let models = parse_openrouter_models(body).unwrap();
        let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, vec!["meta/llama", "openai/gpt-4o", "vendor/new-model"]);
        assert_eq!(models[0].context_length, Some(131_072));
        assert_eq!(
            models
                .iter()
                .find(|model| model.id == "openai/gpt-4o")
                .unwrap()
                .context_length,
            Some(128_000)
        );
        assert!(models
            .iter()
            .find(|model| model.id == "vendor/new-model")
            .unwrap()
            .context_length
            .is_none());
    }

    #[test]
    fn mistral_catalog_keeps_chat_models_only() {
        let body = r#"{
            "data": [
                {
                    "id": "mistral-large-latest",
                    "description": "flagship",
                    "max_context_length": 128000,
                    "capabilities": {"completion_chat": true}
                },
                {"id": "mistral-embed", "capabilities": {"completion_chat": false}},
                {"id": "codestral-latest", "description": null, "max_context_length": "256000"},
                {"id": "open-mistral-nemo", "type": "embedding"},
                "nope",
                {"description": "no id"}
            ]
        }"#;

        let models = parse_mistral_models(body).unwrap();
        let ids: Vec<_> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, vec!["codestral-latest", "mistral-large-latest"]);
        assert_eq!(
            models
                .iter()
                .find(|model| model.id == "codestral-latest")
                .unwrap()
                .context_length,
            Some(256_000)
        );
    }

    #[test]
    fn gemini_page_keeps_text_models_and_reports_the_next_page() {
        let body = r#"{
            "models": [
                {
                    "name": "models/gemini-2.5-flash",
                    "displayName": "Flash",
                    "description": "fast",
                    "inputTokenLimit": 1048576,
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/text-embedding-004",
                    "supportedGenerationMethods": ["embedContent"]
                },
                {
                    "name": "models/gemini-2.5-flash-image",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "models/gemini-2.5-pro",
                    "inputTokenLimit": "1048576",
                    "supportedGenerationMethods": ["generateContent", "countTokens"]
                },
                {"displayName": "broken"},
                {
                    "name": "models/gemini-2.5-flash-preview-tts",
                    "supportedGenerationMethods": ["generateContent"]
                },
                {
                    "name": "tunedModels/my-tune",
                    "supportedGenerationMethods": ["generateContent"]
                }
            ],
            "nextPageToken": "page-2"
        }"#;

        let page = parse_gemini_models_page(body).unwrap();
        let ids: Vec<_> = page.models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, vec!["gemini-2.5-flash", "gemini-2.5-pro"]);
        assert_eq!(page.next_page_token.as_deref(), Some("page-2"));
        assert_eq!(page.models[1].context_length, Some(1_048_576));
    }

    #[test]
    fn provider_error_payload_is_an_error_and_secrets_are_masked() {
        let err = parse_openai_models(r#"{"error":{"message":"bad key sk-secret"}}"#).unwrap_err();
        assert!(err.to_string().contains("bad key"));
        assert_eq!(
            brief_provider_message(
                "failed for sk-secret at https://example?key=sk-secret",
                "sk-secret"
            ),
            "failed for **** at https://example?key=****"
        );
    }

    #[test]
    fn model_list_urls_follow_the_chat_endpoint() {
        assert_eq!(
            chat_models_url("https://api.openai.com/v1/chat/completions"),
            "https://api.openai.com/v1/models"
        );
        assert_eq!(
            chat_models_url("https://api.mistral.ai/v1/chat/completions"),
            "https://api.mistral.ai/v1/models"
        );
        assert_eq!(
            gemini_models_endpoint(None),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );
        let url = gemini_models_page_url(
            &gemini_models_endpoint(Some("https://example.test/v1beta")),
            "key",
            Some("page 2"),
        )
        .unwrap();
        assert!(url.contains("/v1beta/models?"));
        assert!(url.contains("pageSize=1000"));
        assert!(url.contains("pageToken=page+2") || url.contains("pageToken=page%202"));
    }
}

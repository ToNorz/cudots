pub mod gemini;
pub mod mistral;
mod model_list;
pub mod openai;
pub mod openrouter;

pub use gemini::GeminiProvider;
pub use mistral::MistralProvider;
pub use openai::OpenAIProvider;
pub use openrouter::OpenRouterProvider;

use cudots_core::errors::CudotsError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderCapabilities {
    pub supports_tool_calling: bool,
    pub supports_streaming: bool,
    pub native_context_caching: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: Option<String>,
    pub description: Option<String>,
    pub context_length: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: String,
    pub tool_calls: Option<Vec<ToolCall>>,
    pub tool_results: Option<Vec<ToolResult>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thought_signature: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolResult {
    pub tool_call_id: String,
    pub name: String,
    pub result: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value, // JSON schema
}

/// Whether the model may answer in prose or must emit a tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ToolChoice {
    /// The model may answer or call a tool.
    #[default]
    Auto,
    /// The model must call one of the provided tools.
    Required,
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
    pub tool_choice: ToolChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UsageMetrics {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_tokens: Option<u32>,
    pub total_cost_estimate: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum FinishReason {
    Stop,
    ToolCalls,
    Length,
    Error(String),
}

#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub id: String,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: UsageMetrics,
    pub finish_reason: FinishReason,
}

#[async_trait::async_trait]
pub trait Provider: Send + Sync {
    fn capabilities(&self) -> ProviderCapabilities;
    async fn complete(&self, request: CompletionRequest)
        -> Result<CompletionResponse, CudotsError>;
    async fn list_models(&self) -> Result<Vec<ModelInfo>, CudotsError> {
        Ok(vec![])
    }
    /// Tries `model` with this key. Providers whose model list already
    /// matches what the key can call answer `Unknown` without a request.
    async fn check_model_access(&self, _model: &str) -> ModelAccess {
        ModelAccess::Unknown
    }
}

/// Whether an API key can call a model, found by trying it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelAccess {
    Available,
    /// Retired, refused, or given no quota on this key's tier.
    Unavailable,
    /// The check could not decide, for example after a network error.
    Unknown,
}

# Core Data Types and Interface Contracts

## 1. Provider Adapter Contract (`crates/providers`)

```rust
#[async_trait::async_trait]
pub trait Provider {
    /// Returns provider capabilities (e.g., streaming, tool calling).
    fn capabilities(&self) -> ProviderCapabilities;
    
    /// Submits a request to the model and returns a response.
    async fn complete(&self, request: CompletionRequest) -> Result<CompletionResponse, ProviderError>;
}

pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolDefinition>,
    pub temperature: Option<f32>,
}

pub struct CompletionResponse {
    pub id: String,
    pub content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: UsageMetrics,
    pub finish_reason: FinishReason,
}
```

## 2. Tool Registry Contract (`crates/tools`)

```rust
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    /// Name of the tool as sent to the model.
    fn name(&self) -> &'static str;
    
    /// Description and typed schema of the tool's parameters.
    fn definition(&self) -> ToolDefinition;
    
    /// Execute the tool given its JSON arguments.
    async fn execute(&self, args: serde_json::Value, context: &ToolContext) -> Result<serde_json::Value, ToolError>;
}
```

## 3. Graph Node and Edge Contracts (`crates/graph`)

```rust
pub struct Node {
    pub id: String,
    pub kind: NodeKind, // File, Function, Class, etc.
    pub name: String,
    pub location: Option<SourceLocation>,
}

pub struct Edge {
    pub source_id: String,
    pub target_id: String,
    pub kind: EdgeKind, // Calls, Imports, Contains, etc.
    pub provenance: EdgeProvenance,
}
```

## 4. Context Engine Contract (`crates/context`)

```rust
pub trait ContextRetriever {
    async fn retrieve(&self, query: &ContextQuery, budget: TokenBudget) -> Result<ContextResult, ContextError>;
}
```

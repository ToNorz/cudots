use providers::{
    gemini::{build_gemini_request, parse_gemini_response, GeminiResponse},
    openai::{
        convert_messages_to_chat_messages as convert_openai_messages,
        parse_chat_response as parse_openai_response, ChatResponse as OpenAIChatResponse,
        OpenAIProvider,
    },
    openrouter::{convert_messages_to_chat_messages, parse_chat_response, ChatResponse},
    CompletionRequest, FinishReason, Message, Provider, Role, ToolCall, ToolDefinition, ToolResult,
};

#[test]
fn test_gemini_request_serialization() {
    let req = CompletionRequest {
        model: "gemini-1.5-flash".to_string(),
        messages: vec![
            Message {
                role: Role::User,
                content: "List files".to_string(),
                tool_calls: None,
                tool_results: None,
            },
            Message {
                role: Role::Assistant,
                content: "".to_string(),
                tool_calls: Some(vec![ToolCall {
                    id: "call-1".to_string(),
                    name: "list_files".to_string(),
                    arguments: serde_json::json!({ "path": "." }),
                    thought_signature: None,
                }]),
                tool_results: None,
            },
            Message {
                role: Role::Tool,
                content: "".to_string(),
                tool_calls: None,
                tool_results: Some(vec![ToolResult {
                    tool_call_id: "call-1".to_string(),
                    name: "list_files".to_string(),
                    result: serde_json::json!({ "files": ["src", "Cargo.toml"] }),
                }]),
            },
        ],
        tools: vec![ToolDefinition {
            name: "list_files".to_string(),
            description: "Lists directory contents".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": { "path": { "type": "string" } }
            }),
        }],
        temperature: Some(0.2),
        tool_choice: providers::ToolChoice::Auto,
    };

    let gemini_req = build_gemini_request(req);
    assert_eq!(gemini_req.contents.len(), 3);
    assert_eq!(gemini_req.contents[0].role, "user");
    assert_eq!(gemini_req.contents[1].role, "model");
    assert_eq!(gemini_req.contents[2].role, "user");
    assert!(gemini_req.tools.is_some());
    let tools = gemini_req.tools.unwrap();
    assert_eq!(tools[0].function_declarations[0].name, "list_files");
}

#[test]
fn test_gemini_response_parsing_text() {
    let json_fixture = r#"{
        "candidates": [
            {
                "content": {
                    "role": "model",
                    "parts": [
                        { "text": "Hello world!" }
                    ]
                },
                "finishReason": "STOP"
            }
        ],
        "usageMetadata": {
            "promptTokenCount": 10,
            "candidatesTokenCount": 5,
            "totalTokenCount": 15
        }
    }"#;

    let resp_data: GeminiResponse = serde_json::from_str(json_fixture).unwrap();
    let parsed = parse_gemini_response(resp_data, "test-id").unwrap();

    assert_eq!(parsed.id, "test-id");
    assert_eq!(parsed.finish_reason, FinishReason::Stop);
    assert_eq!(parsed.content, Some("Hello world!".to_string()));
    assert!(parsed.tool_calls.is_empty());
    assert_eq!(parsed.usage.input_tokens, 10);
    assert_eq!(parsed.usage.output_tokens, 5);
}

#[test]
fn test_gemini_response_parsing_tool_call() {
    let json_fixture = r#"{
        "candidates": [
            {
                "content": {
                    "role": "model",
                    "parts": [
                        {
                            "functionCall": {
                                "name": "read_file",
                                "args": { "path": "src/main.rs" }
                            }
                        }
                    ]
                },
                "finishReason": "STOP"
            }
        ],
        "usageMetadata": {
            "promptTokenCount": 20,
            "candidatesTokenCount": 12,
            "totalTokenCount": 32
        }
    }"#;

    let resp_data: GeminiResponse = serde_json::from_str(json_fixture).unwrap();
    let parsed = parse_gemini_response(resp_data, "test-id").unwrap();

    assert_eq!(parsed.finish_reason, FinishReason::ToolCalls);
    assert_eq!(parsed.tool_calls.len(), 1);
    assert_eq!(parsed.tool_calls[0].name, "read_file");
    assert_eq!(
        parsed.tool_calls[0].arguments,
        serde_json::json!({ "path": "src/main.rs" })
    );
}

#[test]
fn test_openrouter_message_conversion() {
    let messages = vec![
        Message {
            role: Role::User,
            content: "Please check files".to_string(),
            tool_calls: None,
            tool_results: None,
        },
        Message {
            role: Role::Assistant,
            content: "".to_string(),
            tool_calls: Some(vec![ToolCall {
                id: "call_abc123".to_string(),
                name: "read_file".to_string(),
                arguments: serde_json::json!({ "path": "Cargo.toml" }),
                thought_signature: None,
            }]),
            tool_results: None,
        },
        Message {
            role: Role::Tool,
            content: "".to_string(),
            tool_calls: None,
            tool_results: Some(vec![ToolResult {
                tool_call_id: "call_abc123".to_string(),
                name: "read_file".to_string(),
                result: serde_json::json!({ "content": "[workspace]" }),
            }]),
        },
    ];

    let chat_msgs = convert_messages_to_chat_messages(messages);
    assert_eq!(chat_msgs.len(), 3);
    assert_eq!(chat_msgs[0].role, "user");
    assert_eq!(chat_msgs[1].role, "assistant");
    assert_eq!(
        chat_msgs[1].tool_calls.as_ref().unwrap()[0].id,
        "call_abc123"
    );
    assert_eq!(chat_msgs[2].role, "tool");
    assert_eq!(chat_msgs[2].tool_call_id.as_deref(), Some("call_abc123"));
}

#[test]
fn test_openrouter_response_parsing_tool_call() {
    let json_fixture = r#"{
        "id": "gen-987",
        "choices": [
            {
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "call_xyz",
                            "type": "function",
                            "function": {
                                "name": "search_code",
                                "arguments": "{\"query\":\"fn main\"}"
                            }
                        }
                    ]
                }
            }
        ],
        "usage": {
            "prompt_tokens": 85,
            "completion_tokens": 18,
            "total_tokens": 103
        }
    }"#;

    let resp_data: ChatResponse = serde_json::from_str(json_fixture).unwrap();
    let parsed = parse_chat_response(resp_data, "fallback-id").unwrap();

    assert_eq!(parsed.id, "gen-987");
    assert_eq!(parsed.finish_reason, FinishReason::ToolCalls);
    assert_eq!(parsed.tool_calls.len(), 1);
    assert_eq!(parsed.tool_calls[0].id, "call_xyz");
    assert_eq!(parsed.tool_calls[0].name, "search_code");
    assert_eq!(
        parsed.tool_calls[0].arguments,
        serde_json::json!({ "query": "fn main" })
    );
    assert_eq!(parsed.usage.input_tokens, 85);
    assert_eq!(parsed.usage.output_tokens, 18);
}

#[test]
fn test_openrouter_error_handling() {
    let json_fixture = r#"{
        "error": {
            "message": "Provider rate limit exceeded",
            "code": 429
        }
    }"#;

    let resp_data: ChatResponse = serde_json::from_str(json_fixture).unwrap();
    let err = parse_chat_response(resp_data, "fallback-id").unwrap_err();

    assert!(err.to_string().contains("Provider rate limit exceeded"));
}

#[test]
fn test_mistral_capabilities_and_setup() {
    use providers::mistral::MistralProvider;
    let provider = MistralProvider::new("test_key".to_string());
    let caps = provider.capabilities();
    assert!(caps.supports_tool_calling);
}

#[test]
fn test_openai_capabilities_and_setup() {
    let provider = OpenAIProvider::new("sk-test-key".to_string());
    let caps = provider.capabilities();
    assert!(caps.supports_tool_calling);
    assert!(caps.supports_streaming);
    assert!(!caps.native_context_caching);
}

#[test]
fn test_openai_response_parsing_tool_call() {
    let json_fixture = r#"{
        "id": "chatcmpl-test456",
        "choices": [
            {
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [
                        {
                            "id": "call_openai_1",
                            "type": "function",
                            "function": {
                                "name": "run_command",
                                "arguments": "{\"CommandLine\":\"cargo test\"}"
                            }
                        }
                    ]
                }
            }
        ],
        "usage": {
            "prompt_tokens": 120,
            "completion_tokens": 25,
            "total_tokens": 145
        }
    }"#;

    let resp_data: OpenAIChatResponse = serde_json::from_str(json_fixture).unwrap();
    let parsed = parse_openai_response(resp_data, "fallback-id").unwrap();

    assert_eq!(parsed.id, "chatcmpl-test456");
    assert_eq!(parsed.finish_reason, FinishReason::ToolCalls);
    assert_eq!(parsed.tool_calls.len(), 1);
    assert_eq!(parsed.tool_calls[0].id, "call_openai_1");
    assert_eq!(parsed.tool_calls[0].name, "run_command");
    assert_eq!(
        parsed.tool_calls[0].arguments,
        serde_json::json!({ "CommandLine": "cargo test" })
    );
    assert_eq!(parsed.usage.input_tokens, 120);
    assert_eq!(parsed.usage.output_tokens, 25);
}

#[test]
fn test_openai_message_conversion() {
    let messages = vec![
        Message {
            role: Role::System,
            content: "You are a coding assistant.".to_string(),
            tool_calls: None,
            tool_results: None,
        },
        Message {
            role: Role::User,
            content: "Build project".to_string(),
            tool_calls: None,
            tool_results: None,
        },
    ];

    let chat_msgs = convert_openai_messages(messages);
    assert_eq!(chat_msgs.len(), 2);
    assert_eq!(chat_msgs[0].role, "system");
    assert_eq!(
        chat_msgs[0].content.as_deref(),
        Some("You are a coding assistant.")
    );
    assert_eq!(chat_msgs[1].role, "user");
    assert_eq!(chat_msgs[1].content.as_deref(), Some("Build project"));
}

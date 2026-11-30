use super::*;
use async_trait::async_trait;
use cudots_core::errors::CudotsError;
use providers::{
    CompletionRequest, CompletionResponse, FinishReason, Provider, ProviderCapabilities, Role,
    ToolCall, UsageMetrics,
};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;
use tempfile::TempDir;

const SECRET: &str = "sk-test-secret-key-12345";

/// A project folder and a settings file, both temporary.
struct Fixture {
    dir: TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn with_config(config: Config) -> Self {
        let fixture = Self::new();
        config.save_to(&fixture.config_path()).unwrap();
        fixture
    }

    /// A Gemini key and no verification runs.
    fn configured() -> Self {
        Self::with_config(Config {
            gemini_api_key: Some("key-gemini".to_string()),
            verification_enabled: Some(false),
            ..Default::default()
        })
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("settings").join("credentials.json")
    }

    fn saved(&self) -> Config {
        Config::load_from_file(&self.config_path()).unwrap()
    }

    fn open(&self) -> Session {
        let root = self.dir.path().to_string_lossy().to_string();
        let mut session =
            Session::start(root, ConfigSource::File(self.config_path())).expect("session opens");
        wait_until(&mut session, |s| {
            s.entries().iter().any(|e| e.content.starts_with("Graph:"))
        });
        session.clear();
        session
    }
}

fn wait_until(session: &mut Session, done: impl Fn(&Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        session.poll();
        if done(session) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out; status {:?}, entries {:#?}",
            session.status(),
            session.entries()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn contents(session: &Session, kind: EntryKind) -> Vec<String> {
    session
        .entries()
        .iter()
        .filter(|entry| entry.kind == kind)
        .map(|entry| entry.content.clone())
        .collect()
}

fn shows(session: &Session, text: &str) -> bool {
    session.entries().iter().any(|e| e.content.contains(text))
}

enum Reply {
    Text(&'static str),
    Tool(&'static str),
    /// Calls `execute_command` with this command line.
    Command(&'static str),
    Fail(String),
    Panic,
}

#[derive(Default)]
struct Script {
    replies: Mutex<VecDeque<Reply>>,
    requests: Mutex<Vec<CompletionRequest>>,
}

#[async_trait]
impl Provider for Script {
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
        self.requests.lock().unwrap().push(request);
        let reply = self.replies.lock().unwrap().pop_front();
        let (content, tool_calls, finish_reason) = match reply {
            Some(Reply::Text(text)) => (Some(text.to_string()), Vec::new(), FinishReason::Stop),
            Some(Reply::Tool(name)) => (
                None,
                vec![ToolCall {
                    id: "call_1".to_string(),
                    name: name.to_string(),
                    arguments: serde_json::json!({}),
                    thought_signature: None,
                }],
                FinishReason::ToolCalls,
            ),
            Some(Reply::Command(command)) => (
                None,
                vec![ToolCall {
                    id: "call_1".to_string(),
                    name: "execute_command".to_string(),
                    arguments: serde_json::json!({ "command": command }),
                    thought_signature: None,
                }],
                FinishReason::ToolCalls,
            ),
            Some(Reply::Fail(message)) => return Err(CudotsError::ProviderError(message)),
            Some(Reply::Panic) => panic!("scripted provider panic"),
            None => return Err(CudotsError::ProviderError("No response left".to_string())),
        };
        Ok(CompletionResponse {
            id: "1".to_string(),
            content,
            tool_calls,
            usage: UsageMetrics {
                input_tokens: 10,
                output_tokens: 5,
                cached_tokens: None,
                total_cost_estimate: None,
            },
            finish_reason,
        })
    }
}

/// Replaces the network provider of an open session.
fn script(session: &mut Session, replies: Vec<Reply>) -> Arc<Script> {
    let provider = Arc::new(Script {
        replies: Mutex::new(replies.into()),
        ..Default::default()
    });
    session.set_active(Some(ActiveProvider {
        provider: provider.clone(),
        model: "test-model".to_string(),
    }));
    provider
}

fn idle(session: &Session) -> bool {
    session.status() == Status::Idle
}

#[test]
fn session_can_live_in_a_window_entity() {
    fn assert_send<T: Send + 'static>() {}
    assert_send::<Session>();
}

#[test]
fn unconfigured_session_reports_it_and_refuses_prompts() {
    let fixture = Fixture::new();
    let mut session = fixture.open();
    assert!(!session.is_configured());
    assert_eq!(session.provider_name(), "Not configured");
    assert_eq!(session.model(), "None");
    assert!(session.models().is_empty());

    session.submit("hello");
    assert!(shows(&session, "No AI provider is configured"));
    assert_eq!(session.status(), Status::Idle);
    assert!(session.queue().is_empty());

    session.refresh_models();
    assert!(!session.is_loading_models());
}

#[test]
fn startup_uses_the_saved_provider_and_model() {
    let fixture = Fixture::with_config(Config {
        gemini_api_key: Some("key-gemini".to_string()),
        mistral_api_key: Some("key-mistral".to_string()),
        default_provider: Some("mistral".to_string()),
        default_model: Some("mistral-large-latest".to_string()),
        ..Default::default()
    });
    let session = fixture.open();
    assert_eq!(session.provider_name(), "mistral");
    assert_eq!(session.model(), "mistral-large-latest");
}

#[test]
fn startup_falls_back_when_the_saved_provider_has_no_key() {
    let config = Config {
        openrouter_api_key: Some("key-openrouter".to_string()),
        default_provider: Some("openai".to_string()),
        default_model: Some("codestral-latest".to_string()),
        ..Default::default()
    };
    assert_eq!(
        provider_setup::resolve_startup(&config).unwrap(),
        ("openrouter", "anthropic/claude-sonnet-5.5".to_string())
    );
}

#[test]
fn test_active_worker_provider_sync_on_switch() {
    let fixture = Fixture::with_config(Config {
        gemini_api_key: Some("key-gemini".to_string()),
        openrouter_api_key: Some("key-openrouter".to_string()),
        ..Default::default()
    });
    let mut session = fixture.open();
    assert_eq!(session.provider_name(), "gemini");
    assert_eq!(
        session.active_provider().unwrap().model,
        "gemini-3.1-flash-lite"
    );

    session.select_model("gemini", "gemini-2.5-pro").unwrap();
    assert_eq!(session.model(), "gemini-2.5-pro");
    assert_eq!(session.active_provider().unwrap().model, "gemini-2.5-pro");

    session
        .select_model("openrouter", "anthropic/claude-sonnet-5.5")
        .unwrap();
    assert_eq!(session.provider_name(), "openrouter");
    assert_eq!(session.model(), "anthropic/claude-sonnet-5.5");
    assert_eq!(
        session.active_provider().unwrap().model,
        "anthropic/claude-sonnet-5.5"
    );
    assert_eq!(
        fixture.saved().default_provider.as_deref(),
        Some("openrouter")
    );

    assert!(session.select_model("mistral", "codestral-latest").is_err());
    assert_eq!(session.provider_name(), "openrouter");
}

#[test]
fn test_apply_provider_key_openai() {
    let fixture = Fixture::new();
    let mut session = fixture.open();

    session.set_api_key("openai", SECRET).unwrap();

    assert!(session.is_configured());
    assert_eq!(session.provider_name(), "openai");
    assert_eq!(session.model(), "gpt-4o");
    assert_eq!(session.active_provider().unwrap().model, "gpt-4o");
    assert_eq!(fixture.saved().openai_api_key.as_deref(), Some(SECRET));
    assert!(session.models().iter().all(|m| m.provider == "openai"));
    assert!(!shows(&session, SECRET));

    assert!(session.set_api_key("openai", "  ").is_err());
    let error = session.set_api_key(SECRET, "openai").unwrap_err();
    assert!(!error.contains(SECRET));
}

/// Ported from the account login test. A pasted key is stored as an API key;
/// no OAuth credential type is recorded.
#[test]
fn account_key_is_stored_as_an_api_key() {
    let fixture = Fixture::new();
    let mut session = fixture.open();

    session
        .set_api_key("chatgpt", "chatgpt_access_token_abc")
        .unwrap();

    let saved = fixture.saved();
    assert_eq!(
        saved.openai_api_key.as_deref(),
        Some("chatgpt_access_token_abc")
    );
    assert_eq!(saved.openai_auth_type, None);
    assert_eq!(session.provider_name(), "openai");
    assert_eq!(session.model(), "gpt-4o");
}

#[test]
fn test_key_persists_across_sessions_and_merges() {
    let fixture = Fixture::with_config(Config {
        mistral_api_key: Some("existing_mistral_key".to_string()),
        default_provider: Some("mistral".to_string()),
        ..Default::default()
    });
    let mut session = fixture.open();
    session
        .set_api_key("openrouter", "sk-or-new-test-key-555")
        .unwrap();
    drop(session);

    let saved = fixture.saved();
    assert_eq!(
        saved.openrouter_api_key.as_deref(),
        Some("sk-or-new-test-key-555")
    );
    assert_eq!(
        saved.mistral_api_key.as_deref(),
        Some("existing_mistral_key")
    );

    let next = fixture.open();
    assert_eq!(next.provider_name(), "openrouter");
    assert_eq!(next.model(), "anthropic/claude-sonnet-5.5");
}

#[test]
fn a_failed_save_is_reported() {
    let fixture = Fixture::new();
    // A folder where the settings file should be.
    std::fs::create_dir_all(fixture.config_path()).unwrap();
    let mut session = fixture.open();

    let error = session.set_api_key("openai", SECRET).unwrap_err();
    assert!(error.contains("Failed to save configuration"));
    assert_eq!(contents(&session, EntryKind::Error), vec![error]);
}

#[test]
fn typed_keys_are_masked_in_entries() {
    let fixture = Fixture::new();
    let mut session = fixture.open();

    session.submit(&format!("/key openai {SECRET}"));
    assert_eq!(fixture.saved().openai_api_key.as_deref(), Some(SECRET));
    assert_eq!(
        contents(&session, EntryKind::User),
        vec!["/key openai ••••••••".to_string()]
    );

    for line in [
        "/key sk-misplaced-000001",
        "/key sk-misplaced-000002 openai",
        "/auth nobody sk-misplaced-000003",
        "/key openai sk-misplaced-000004 sk-misplaced-000005",
        "/key=sk-misplaced-000006",
        "/KEY\nmistral\nsk-misplaced-000007",
        "/add-provider gemini sk-misplaced-000008",
    ] {
        session.submit(line);
    }
    assert!(!shows(&session, SECRET));
    assert!(!shows(&session, "sk-misplaced"), "{:#?}", session.entries());
    assert!(session.queue().is_empty());
    assert_eq!(session.status(), Status::Idle);
}

#[test]
fn a_turn_adds_the_reply_and_usage_without_sending_commands_to_the_model() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    session.submit(&format!("/key gemini {SECRET}"));
    let provider = script(&mut session, vec![Reply::Text("Hello there")]);

    session.submit("hello");
    assert_eq!(session.status(), Status::Reasoning);
    wait_until(&mut session, idle);

    let replies = contents(&session, EntryKind::Assistant);
    assert_eq!(replies.len(), 1);
    assert!(replies[0].starts_with("Hello there\n\n  [metrics] tokens: 15 |"));
    assert_eq!(session.usage().prompt_tokens, 10);
    assert_eq!(session.usage().completion_tokens, 5);
    assert_eq!(session.usage().total_turns, 1);
    session.submit("/stats");
    assert!(shows(&session, "Total tokens:      15"));

    let requests = provider.requests.lock().unwrap();
    let sent = &requests[0];
    assert!(sent.tools.is_empty(), "greetings get no tools");
    assert_eq!(sent.messages.len(), 2);
    assert_eq!(sent.messages[0].role, Role::System);
    assert!(sent.messages[0]
        .content
        .starts_with("You are a coding assistant working in a local workspace.\nPRIMARY"));
    assert_eq!(sent.messages[1].content, "hello");
}

#[test]
fn history_is_kept_and_tools_are_offered_for_workspace_tasks() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    let provider = script(
        &mut session,
        vec![
            Reply::Text("Hi"),
            Reply::Tool("get_project_overview"),
            Reply::Text("Done"),
        ],
    );

    session.submit("hello");
    wait_until(&mut session, idle);
    session.submit("yes");
    wait_until(&mut session, idle);

    assert!(contents(&session, EntryKind::Tool)
        .iter()
        .any(|tool| tool.starts_with("get_project_overview")));
    // Progress reports are not listed as further tool runs.
    assert_eq!(contents(&session, EntryKind::Tool).len(), 1);
    let requests = provider.requests.lock().unwrap();
    assert!(!requests[1].tools.is_empty());
    assert_eq!(requests[1].tool_choice, providers::ToolChoice::Required);
    assert!(requests[1].messages.iter().any(|m| m.content == "Hi"));
}

/// Runs one turn whose command needs approval and answers it.
fn answer_command_approval(approved: bool) -> (Fixture, Session, Arc<Script>) {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    let provider = script(
        &mut session,
        vec![Reply::Command("touch made.txt"), Reply::Text("Done")],
    );

    session.submit("yes");
    wait_until(&mut session, |s| s.pending_approval().is_some());
    assert_eq!(session.status(), Status::AwaitingApproval);
    let request = session.pending_approval().unwrap();
    assert_eq!(request.command, "touch made.txt");

    session.answer_approval(approved);
    wait_until(&mut session, idle);
    assert!(session.pending_approval().is_none());
    (fixture, session, provider)
}

#[test]
fn an_approved_command_runs() {
    let (fixture, _session, _) = answer_command_approval(true);
    assert!(fixture.dir.path().join("made.txt").exists());
}

#[test]
fn a_denied_command_does_not_run_and_the_model_is_told() {
    let (fixture, session, provider) = answer_command_approval(false);
    assert!(!fixture.dir.path().join("made.txt").exists());
    assert!(shows(&session, "Denied."));
    let requests = provider.requests.lock().unwrap();
    let told = requests[1].messages.iter().any(|m| {
        m.tool_results.iter().flatten().any(|r| {
            r.result["error"]
                .as_str()
                .is_some_and(|e| e.contains("denied"))
        })
    });
    assert!(told, "the model should see the denial");
}

#[test]
fn a_blocked_command_never_asks_and_never_runs() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    script(
        &mut session,
        vec![
            Reply::Command("touch made.txt; sudo ls"),
            Reply::Text("Done"),
        ],
    );

    session.submit("yes");
    wait_until(&mut session, idle);
    assert!(session.pending_approval().is_none());
    assert!(!fixture.dir.path().join("made.txt").exists());
}

#[test]
fn a_provider_error_is_shown_with_the_key_masked() {
    let fixture = Fixture::with_config(Config {
        gemini_api_key: Some(SECRET.to_string()),
        ..Default::default()
    });
    let mut session = fixture.open();
    script(
        &mut session,
        vec![Reply::Fail(format!(
            "error sending request for url (https://example.test?key={SECRET})"
        ))],
    );

    session.submit("hello");
    wait_until(&mut session, idle);

    let errors = contents(&session, EntryKind::Error);
    assert_eq!(errors.len(), 1);
    assert!(errors[0].contains("?key=••••••••"));
    assert!(!shows(&session, SECRET));
}

#[test]
fn a_panic_becomes_an_error_and_the_worker_keeps_going() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    script(&mut session, vec![Reply::Panic, Reply::Text("Still here")]);

    session.submit("hello");
    wait_until(&mut session, idle);
    assert!(contents(&session, EntryKind::Error)[0].contains("scripted provider panic"));

    session.submit("hello");
    wait_until(&mut session, idle);
    assert!(shows(&session, "Still here"));
}

#[test]
fn a_dead_worker_does_not_leave_the_session_busy() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    session.worker.abort();
    wait_until(&mut session, |s| s.worker.is_finished());

    session.submit("hello");
    session.poll();
    assert_eq!(session.status(), Status::Idle);
    assert!(shows(&session, "agent worker stopped"));
}

#[test]
fn busy_prompts_are_queued_and_run_in_order_even_after_a_failure() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    script(
        &mut session,
        vec![Reply::Fail("boom".to_string()), Reply::Text("second reply")],
    );

    session.submit("hello");
    session.submit("hi");
    assert_eq!(session.queue(), vec!["hi".to_string()]);
    assert_eq!(
        contents(&session, EntryKind::Queued),
        vec!["Queued in buffer (#1): \"hi\"".to_string()]
    );

    wait_until(&mut session, |s| idle(s) && shows(s, "second reply"));
    assert!(session.queue().is_empty());
    assert_eq!(contents(&session, EntryKind::User), vec!["hello", "hi"]);
}

#[test]
fn pause_holds_prompts_and_resume_runs_them() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    let provider = script(&mut session, vec![Reply::Text("one"), Reply::Text("two")]);

    session.submit("/pause");
    assert!(session.is_paused());
    assert_eq!(session.status(), Status::Paused);
    session.submit("hello");
    session.submit("hi");
    session.submit("/queue");
    assert!(shows(&session, "Message Queue (2 pending)"));
    assert!(provider.requests.lock().unwrap().is_empty());

    session.submit("/resume");
    wait_until(&mut session, |s| idle(s) && shows(s, "two"));
    assert!(session.queue().is_empty());
}

#[test]
fn pausing_during_a_turn_leaves_the_queue_able_to_resume() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    script(&mut session, vec![Reply::Text("one"), Reply::Text("two")]);

    session.submit("hello");
    session.submit("hi");
    session.set_paused(true);
    // The turn may already be past its pause check, or still waiting at it.
    std::thread::sleep(Duration::from_millis(100));
    session.poll();
    assert_eq!(session.queue(), vec!["hi".to_string()]);

    session.set_paused(false);
    wait_until(&mut session, |s| idle(s) && shows(s, "two"));
}

#[test]
fn clear_queue_drops_waiting_prompts() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    session.set_paused(true);
    session.submit("hello");
    session.submit("/clear-queue");
    assert!(session.queue().is_empty());
    assert!(shows(&session, "Cleared 1 items"));
    session.submit("/clear");
    assert!(session.entries().is_empty());
}

#[test]
fn dropping_a_paused_session_does_not_block() {
    let fixture = Fixture::configured();
    let mut session = fixture.open();
    script(&mut session, vec![Reply::Tool("get_project_overview")]);
    session.submit("yes");
    session.set_paused(true);
    std::thread::sleep(Duration::from_millis(100));

    let start = Instant::now();
    drop(session);
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn workspace_is_indexed_and_reindexed_in_the_background() {
    let fixture = Fixture::new();
    std::fs::write(fixture.dir.path().join("main.rs"), "fn main() {}\n").unwrap();
    let mut session = fixture.open();
    let graph = session.graph().unwrap();
    assert_eq!(graph.get_project_overview().unwrap().total_files, 1);

    std::fs::write(fixture.dir.path().join("lib.rs"), "pub fn added() {}\n").unwrap();
    session.submit("/index");
    wait_until(&mut session, |s| shows(s, "[done] Indexing complete"));
    session.submit("/graph");
    assert!(shows(&session, "Total Files: 2"));
}

#[test]
fn shell_and_git_commands_report_in_the_entries() {
    let fixture = Fixture::new();
    let mut session = fixture.open();

    session.submit("/run echo command_ok");
    wait_until(&mut session, |s| shows(s, "$ echo command_ok\ncommand_ok"));

    // A broken repository pointer, so git fails wherever the folder is.
    std::fs::write(fixture.dir.path().join(".git"), "gitdir: missing\n").unwrap();
    session.submit("/git status");
    wait_until(&mut session, |s| shows(s, "git status error"));
    assert!(!shows(&session, "Working tree clean"));
}

#[test]
fn theme_is_saved_and_unknown_names_are_rejected() {
    let fixture = Fixture::new();
    let mut session = fixture.open();
    assert_eq!(session.theme(), "night");

    session.submit("/themes light");
    assert_eq!(session.theme(), "day");
    session.set_theme("taffy");
    assert_eq!(fixture.saved().theme.as_deref(), Some("taffy"));
    session.set_theme("nope");
    assert_eq!(session.theme(), "taffy");
    assert!(shows(&session, "Unknown theme 'nope'"));
    drop(session);

    assert_eq!(fixture.open().theme(), "taffy");
}

#[test]
fn every_listed_command_is_handled() {
    let fixture = Fixture::new();
    let mut session = fixture.open();
    let names: Vec<_> = session.commands().iter().map(|c| c.name).collect();
    for name in names {
        session.submit(name);
        assert!(!shows(&session, "Unknown command"), "{name}");
    }
    session.set_paused(false);
    session.submit("/exit");
    assert!(shows(&session, "Unknown command '/exit'"));
}

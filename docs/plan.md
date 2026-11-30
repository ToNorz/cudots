# Cudots Implementation Plan

> The CLI commands and terminal UI described below were replaced by the GPUI window (`crates/gui`) and `crates/app`.

## Phased Task List

### Phase 1: Reliable foundation (COMPLETED)

- **Goal**: Establish the repository, core data types, one provider adapter (Gemini), and a basic tool registry.
- **Acceptance Criteria**:
  - [x] Rust workspace compiles cleanly.
  - [x] Configuration loads API keys securely from environment variables.
  - [x] Gemini provider adapter executes structured prompts and returns native tool calls.
  - [x] Basic tool registry routes read-only tools (`list_files`).
  - [x] Automated tests pass for the implemented subset.

### Phase 2: Provider support (COMPLETED)

- **Goal**: Full support for Gemini, OpenRouter, and Mistral adapters.
- **Acceptance Criteria**:
  - [x] All three adapters (Gemini, OpenRouter, Mistral) implement the unified `Provider` trait.
  - [x] Capability detection and status inspection (`cudots providers` command).
  - [x] Native tool-call continuation formatting for both Gemini and OpenAI/Mistral-compatible interfaces.
  - [x] Token usage reporting and provider error handling.
  - [x] Contract tests pass for each adapter with verified fixtures.

### Phase 3: Code intelligence (COMPLETED)

- **Goal**: Build the repository index and SQLite graph store.
- **Acceptance Criteria**:
  - [x] Secure local configuration workflow for API keys (`cudots config set-key` and interactive fallback prompt).
  - [x] SQLite schema for nodes, edges, and file content hashes (`crates/storage`).
  - [x] File scanning, language-aware AST/symbol parsing, and incremental re-indexing (`crates/indexer`).
  - [x] Shared queryable codebase graph (`crates/graph`).
  - [x] Typed discovery & graph navigation tools (`crates/tools`).
  - [x] CLI commands (`cudots index`, `cudots graph`, `cudots search`, `cudots inspect`).

### Phase 4: Context engine (COMPLETED)

- **Goal**: Assemble context dynamically for the agent.
- **Acceptance Criteria**:
  - [x] Hybrid lexical and graph retrieval pipeline (`crates/context`).
  - [x] Relevance ranking and token-budget budgeting (`estimate_tokens`, `budget_pressure`, omission reporting).
  - [x] Overlapping snippet deduplication and interval merging.
  - [x] Evidence and provenance tracking for retrieved snippets and relationships.
  - [x] Automatic pre-retrieval and context injection into the agent session.

### Phase 5: Safe editing and verification (COMPLETED)

- **Goal**: Enable the agent to modify code and verify changes.
- **Acceptance Criteria**:
  - [x] `apply_patch`, `edit_file`, and `create_file` typed editing tools are implemented.
  - [x] Safety controls and path validation (prevent path traversal / sandbox escapes in `crates/safety`).
  - [x] Verification tools (`verify_code`, `inspect_diff`, `inspect_git_status` in `crates/verification`).
  - [x] Loop and non-progress detection controller (`ProgressController` aborts on repeated identical tool calls).

### Phase 6: Human graph exploration (COMPLETED)

- **Goal**: Provide interfaces for human graph exploration.
- **Acceptance Criteria**:
  - [x] CLI `graph` command visualizes relationships (`cudots graph overview`, `callers`, `callees`, `expand`).
  - [x] Change-impact analysis (`cudots graph impact <target>`, `analyze_impact` tool).
  - [x] Graph export functions correctly in JSON and GraphViz DOT format (`cudots graph export --format dot|json`).

### Phase 7: Optimization and Observability (COMPLETED)

- **Goal**: Token accounting, cost tracking, and system prompt caching prefix stability.
- **Acceptance Criteria**:
  - [x] Observability module (`TokenTracker`, `UsageSummary`, turn duration, tool count, cost calculation).
  - [x] Stable system prompt prefix for native context caching.
  - [x] Session observability report printed after every agent completion.

### Phase 8: Terminal UI (COMPLETED)

- **Goal**: Terminal-native interfaces matching modern developer workflows.
- **Acceptance Criteria**:
  - [x] Claude-style inline interactive REPL (`crates/tui/src/repl.rs`) with live spinners, session banner, and turn statistics badges.
  - [x] Interactive slash commands: `/help`, `/graph`, `/impact`, `/callers`, `/callees`, `/index`, `/model`, `/provider`, `/stats`, `/dashboard`, `/themes`, `/clear`, `/exit`.
  - [x] Full-screen Ratatui split-view dashboard (`cudots dashboard` in `crates/tui/src/dashboard.rs`) for browsing codebase graph nodes, inspect callers/callees, and impact analysis with keyboard navigation.

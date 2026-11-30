# Cudots Architecture Proposal

## 1. Overview
Cudots is a desktop AI coding harness built in Rust with a GPUI window. It utilizes a shared codebase graph, native tool-calling, and explicit context retrieval to provide an accurate, token-efficient, and autonomous coding assistant.

## 2. Workspace Structure
Cudots is designed as a Cargo workspace with the following crates to ensure modularity:

- **gui**: The GPUI desktop window: chat, dialogs, themes, and the code graph panel.
- **app**: UI-independent session logic: prompts, queue, commands, provider setup, and the agent worker.
- **core**: Shared primitives, configuration, error types, and application state.
- **providers**: Provider adapters for OpenAI, Gemini, OpenRouter, and Mistral. Each adapter lists the chat models the configured API key can call.
- **agent**: Agent orchestration, planning, loop execution, and progress tracking.
- **tools**: The typed tool registry and execution implementations for codebase operations.
- **indexer**: Source parsing and indexing using language-aware parsers.
- **graph**: Graph representation (nodes/edges), traversal, and graph querying logic.
- **context**: Context retrieval pipeline, token budgeting, deduplication, and context ranking.
- **storage**: SQLite persistence layer for the graph, task states, and telemetry.
- **safety**: Permission enforcement, sandbox isolation, and validation for filesystem/command operations. `command_policy::classify` labels every shell command `Safe` (read-only allowlist), `NeedsApproval`, or `Blocked` before `execute_command` runs it; blocked commands never run. Commands that need approval run under `FullAutonomy`; otherwise `execute_command` asks the `ToolContext`'s `CommandApprover`. In the app, that approver sends the request to `Session` (`pending_approval` / `answer_approval`), the window shows Approve and Deny, and a closed session counts as a denial. The app runs in `WorkspaceWrite`, so the user approves every such command.
- **verification**: Diagnostic runners (tests, lint, build) and patch verification.
- **observability**: Tracing, metric collection, and token/cost accounting.

## 3. Data Flow
1. **User Request**: The window passes the task to `app::Session`, which hands it to the agent.
2. **Context Retrieval**: For a workspace task, the agent retrieves project state and executes initial graph-based or lexical lookups (via `context` and `indexer`). Greetings, general questions, and short confirmations skip that search. General questions are answered directly, with no project snippets and no tools. Git commands such as commit and push keep the tools and skip the code search.
3. **Model Interaction**: The agent submits the prompt and retrieved context to a provider adapter (via `providers`).
4. **Tool Execution**: The provider responds with structured tool calls. The agent validates these (via `safety`) and routes them to `tools`.
5. **Mutation & Verification**: Modifications trigger targeted verification (via `verification`).
6. **State Update**: The codebase graph and task state are updated (via `graph` and `storage`).
7. **Iteration**: The loop continues until the task is complete, an error is fatal, or loop prevention triggers.

# Cudots — Project Guide for Coding Agents

## What this project is

Cudots is a terminal-native AI coding harness written in Rust. It connects a user to an LLM provider, gives the model a controlled set of tools for understanding and changing a codebase, supplies relevant project context, and reports what happened. The goal is to build a transparent, dependable coding agent whose important behavior is implemented and maintained in this repository.

Cudots is not intended to be a thin wrapper around an agent framework. The agent loop, tool registry and execution flow, context retrieval, project graph, safety policy, verification workflow, and session behavior belong to Cudots.

## Core engineering principle: own the logic

Do not rely on third-party AI or agent frameworks for application logic. In particular, do not introduce LangChain, LlamaIndex, CrewAI, or similar frameworks to provide or control:

- agent orchestration, planning, tool selection, or tool-call loops;
- tool schemas, dispatch, execution, or result handling;
- conversation state, memory, or context assembly;
- code indexing, graph construction, or retrieval/ranking;
- permission decisions, command policy, or workspace boundaries;
- verification, repair limits, or completion decisions.

Implement these behaviors in the appropriate Cudots crate, behind clear local Rust types and interfaces. A dependency may provide a low-level mechanism; Cudots must own the policy and behavior built on top of it.

Third-party libraries are appropriate for general-purpose infrastructure such as async execution, HTTP/WebSocket protocol handling, serialization, SQLite, terminal rendering/input, syntax parsing, and cryptography. Before adding a dependency, ask: “Is this a focused mechanism, or does it take ownership of a core Cudots decision?” Prefer the former. Avoid bringing in a large framework when a small library or a focused in-repo implementation is sufficient.

Provider SDKs may be used only when they do not hide or dictate agent behavior. Keep provider-specific request/response translation in `crates/providers` and expose it through Cudots’ own provider contract.

## Workspace map

- `crates/cli`: `cudots` command-line entry point and one-shot/interactive startup.
- `crates/cudots_core`: shared configuration and error types.
- `crates/providers`: provider adapters and shared completion/tool-call types.
- `crates/agent`: model/tool orchestration, conversation loop, progress tracking, and completion reporting.
- `crates/tools`: tool definitions, dispatchable operations, and execution context.
- `crates/safety`: workspace and command safety checks.
- `crates/indexer`: source scanning and symbol extraction.
- `crates/graph`: codebase graph operations and queries.
- `crates/storage`: SQLite persistence used by the graph and related state.
- `crates/context`: context selection, ranking, budgeting, and assembly.
- `crates/verification`: build/test diagnostics, sandboxing, and verification limits.
- `crates/observability`: usage, timing, cost, and development logging.
- `crates/tui`: terminal REPL, model/provider setup, rendering, and dashboard.
- `docs/architecture.md`, `docs/contracts.md`, and `docs/plan.md`: design references. Check implementation before treating a design claim or completion checkbox as current behavior.

Typical request flow:

1. The CLI or TUI accepts a user task and resolves a configured provider/model.
2. The indexer and context pipeline make relevant project information available.
3. The agent sends a completion request using Cudots’ provider interface.
4. The agent validates and dispatches returned tool calls through Cudots’ tools and safety layers.
5. Tool results return to the model; verification may run after code changes.
6. The session reports the result and relevant usage/verification status.

## Project-specific implementation rules

- Keep responsibilities in the crate that owns them. Do not put provider-specific behavior in the TUI or CLI when it belongs in `providers`; do not put agent policy in a provider adapter.
- Keep provider differences behind the local `Provider` interface. Do not claim that a capability—streaming, tool calling, or a transport—is supported unless the adapter actually implements it for the selected API/model.
- Do not invent or silently substitute a provider, model, credential type, or authentication flow. Missing configuration should be explicit and recoverable through the app’s setup path.
- Treat API keys and other credentials as secrets: never log, display, or persist them in command history; mask interactive entry and validate blank values.
- Treat model tool calls as untrusted input. Validate arguments, enforce workspace/safety policy at execution time, and return actionable errors rather than silently ignoring failures.
- Do not claim a task is verified when verification was disabled, failed to run, or returned an error. Surface partial output and the reason a run stopped, including length and turn limits.
- Bound agent turns, repair attempts, command duration, and captured output. Avoid retries that could repeat a non-idempotent tool action.
- Keep the user-visible behavior consistent between CLI and TUI where both expose the same operation.
- Make focused changes, preserve unrelated working-tree changes, and update the relevant docs when behavior or crate ownership changes.
- Add a focused regression test for new or changed logic when appropriate. Do not run test suites unless the user asks for testing or verification; formatting and compile checks are useful non-test checks.

## Working and validation commands

Run commands from the repository root:

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo run -p cli -- --help
```

Run tests only when the user requests testing/verification. Do not add a dependency, framework, provider capability, or configuration option without checking how it affects the existing workspace and user-facing setup flow.

# Security Agent Roadmap

Cudots is being turned from a coding agent into a cybersecurity agent that
combines three modes: **code security review**, **pentest assistance**, and
**defensive / blue-team work**. It is built step by step, safety first:
offensive tooling only lands after the agent cannot act outside what the user
approved.

Check the implementation before trusting a checkbox here.

## Step 0: Save the GPUI migration (DONE)

- [x] Commit the switch from the terminal UI to the GPUI window on `feat/security-agent`.

## Step 1: Command policy (DONE)

`execute_command` used to run any shell command the model wrote.

- [x] `safety::command_policy::classify` labels each command `Safe`,
  `NeedsApproval` or `Blocked`. Deny by default: only a read-only allowlist
  is `Safe`; chaining, subshells and redirects are never `Safe`.
- [x] Blocked commands (privilege escalation, deleting root/home, piping into
  a shell, raw disk writes, fork bombs) never run.
- [x] **1b:** commands that need approval pause the agent; the window shows
  Approve / Deny (`tools::CommandApprover` → `app::Session::pending_approval`
  / `answer_approval` → `gui` composer). A closed session counts as a denial.
- [x] The app runs in `WorkspaceWrite` instead of `FullAutonomy`.
- [ ] "Always allow this command in this project" so routine builds stop asking.

## Step 1c: Visual code graph (IN PROGRESS)

- [ ] Graph view in the code graph panel: the selected symbol in the middle,
  callers on the left, callees on the right, edges drawn between them; click
  a node to re-center. List view stays available.
- [x] Overview in the code graph panel: a drill-down map that shows one level
  at a time (project → directories → files → symbols, `graph::Scope` /
  `GraphAnalysis::scope_view`). Calls between everything inside two nodes
  are summed into one arrow, single-child directories are skipped, and at
  most 120 nodes are drawn (the rest fold into "more"), so it stays readable
  on large repos (100k symbols: root in ~70 ms, a level in ~10 ms, release
  build). Calls that leave the current level go to dotted "outside" nodes
  ringing it (the nearest directory or file both sides don't share, up to
  24, the rest folded into "elsewhere"), with dotted arrows; clicking one
  goes there. Breadcrumbs go back up, a symbol opens the caller/callee view.
  Unreferenced counts show as red badges on directories and files. Plus lists of
  unreferenced symbols, unreferenced files, multi-referenced symbols (3+
  distinct callers) and "unclear" symbols (name is called but the indexer
  could not resolve it). Compiles and is unit-tested, not yet checked by eye
  in the running window.

## Model picker shows only usable models (DONE)

- [x] Gemini lists the same catalog for every key, so each model is tried
  with a one-token request (`Provider::check_model_access`). Retired,
  zero-quota and wrong-API models are hidden; busy, slow or unknown ones stay.
- [x] Results are cached for 24 hours per key in `~/.cudots/model_access.json`
  (keys stored only as a hash).
- [ ] Gemini `complete()` and `list_models()` put the API key in the URL
  (`?key=`); move it to the `x-goog-api-key` header like the access check.
- [ ] Built-in fallback models still include `gemini-2.5-*`, which Google
  retired for new users.

## Step 2: Code security review

Find vulnerabilities in source code, explain them, propose fixes. Lowest risk,
and it reuses the code graph.

- [ ] Security-focused system prompt and a mode switch (coding / security review).
- [ ] Secret scanner tool: API keys, private keys, tokens, passwords in the
  workspace and git history; results never echo the full secret.
- [ ] Dependency audit tool: read lockfiles (`Cargo.lock`, `package-lock.json`,
  `requirements.txt`, …) and check versions against a vulnerability database
  (e.g. OSV).
- [ ] Taint-style review using the graph: trace user input (HTTP handlers,
  CLI args) through callers/callees to dangerous sinks (SQL, shell, file
  paths, deserialization).
- [ ] Findings as structured data (severity, file:line, CWE, evidence, fix),
  shown in the window and exportable as a report (Markdown / SARIF).

## Step 3: Pentest mode

Only after step 3a exists.

- [ ] **3a Scope guard:** an explicit list of authorized targets (hosts, CIDRs,
  domains) per engagement; any network tool call outside scope is refused in
  `safety`, not in the prompt.
- [ ] **3a Audit log:** every command, target and result written to an
  append-only log in `.cudots/`, exportable for the engagement report.
- [ ] Recon tools with parsed output: port scan (nmap), HTTP probing, TLS
  checks, directory discovery — each a typed tool, not a raw shell string.
- [ ] Web checks against in-scope targets (headers, common misconfigurations).
- [ ] Engagement report generation from the audit log and findings.

## Step 4: Defensive / blue team

Mostly read-only on the user's own systems.

- [ ] Log analysis tools (auth logs, web server logs, JSON logs) with
  summaries and anomaly hints.
- [ ] Config hardening review (SSH, Docker, Kubernetes, cloud IaC like Terraform).
- [ ] Alert / incident triage workflow: timeline, indicators, next steps.

## Product-level work (ongoing)

- [ ] Per-project settings for mode, scope and allowed commands.
- [ ] Prompt-injection defenses: treat tool output (web pages, logs, files) as
  data; never let it widen scope or approve commands.
- [ ] Packaging and signed releases for macOS / Linux / Windows.
- [ ] End-to-end tests with the scripted provider for each mode.

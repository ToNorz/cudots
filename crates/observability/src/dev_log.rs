use serde_json::Value;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;
use tracing::info;

pub struct DevLogger;

impl DevLogger {
    pub fn format_tool_args_summary(name: &str, args: &Value) -> String {
        match name {
            "read_file" => {
                let path = args
                    .get("path")
                    .or_else(|| args.get("file_path"))
                    .or_else(|| args.get("filepath"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let start = args.get("start_line").and_then(|v| v.as_u64());
                let end = args.get("end_line").and_then(|v| v.as_u64());
                match (start, end) {
                    (Some(s), Some(e)) => format!("path: \"{}\", lines: {}-{}", path, s, e),
                    (Some(s), None) => format!("path: \"{}\", from line {}", path, s),
                    (None, Some(e)) => format!("path: \"{}\", up to line {}", path, e),
                    _ => format!("path: \"{}\"", path),
                }
            }
            "create_file" => {
                let path = args
                    .get("path")
                    .or_else(|| args.get("file_path"))
                    .or_else(|| args.get("filepath"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let content_len = args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .map(|s| s.len())
                    .unwrap_or(0);
                format!("path: \"{}\", bytes: {}", path, content_len)
            }
            "edit_file" | "write_file" | "str_replace_editor" => {
                let path = args
                    .get("path")
                    .or_else(|| args.get("file_path"))
                    .or_else(|| args.get("filepath"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let content_len = args
                    .get("content")
                    .and_then(|v| v.as_str())
                    .map(|s| s.len())
                    .unwrap_or(0);
                format!("path: \"{}\", bytes: {}", path, content_len)
            }
            "apply_patch" => {
                let path = args
                    .get("path")
                    .or_else(|| args.get("file_path"))
                    .or_else(|| args.get("filepath"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let search = args.get("search").and_then(|v| v.as_str()).unwrap_or("");
                let preview = if search.len() > 30 {
                    format!("{}...", &search[..30])
                } else {
                    search.to_string()
                };
                format!(
                    "path: \"{}\", target: \"{}\"",
                    path,
                    preview.replace('\n', " ")
                )
            }
            "search_code" => {
                let query = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
                format!("query: \"{}\"", query)
            }
            "list_files" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
                format!("path: \"{}\"", path)
            }
            "execute_command" | "bash" | "run_command" | "sh" | "terminal" => {
                let cmd = args
                    .get("command")
                    .or_else(|| args.get("cmd"))
                    .or_else(|| args.get("input"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                format!("cmd: \"{}\"", cmd)
            }
            "verify_code" => {
                let stage = args.get("stage").and_then(|v| v.as_str()).unwrap_or("all");
                format!("stage: \"{}\"", stage)
            }
            "git_commit" | "commit" => {
                let msg = args
                    .get("message")
                    .or_else(|| args.get("msg"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                format!("msg: \"{}\"", msg)
            }
            "inspect_diff" => {
                let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("(all)");
                format!("path: \"{}\"", path)
            }
            "find_symbol" => {
                let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("");
                format!("name: \"{}\"", name)
            }
            "get_callers" | "get_callees" => {
                let symbol_id = args.get("symbol_id").and_then(|v| v.as_str()).unwrap_or("");
                format!("symbol_id: \"{}\"", symbol_id)
            }
            "analyze_impact" => {
                let target = args.get("target").and_then(|v| v.as_str()).unwrap_or("");
                format!("target: \"{}\"", target)
            }
            "expand_graph" => {
                let node = args.get("node_id").and_then(|v| v.as_str()).unwrap_or("");
                format!("node_id: \"{}\"", node)
            }
            _ => {
                let compact = serde_json::to_string(args).unwrap_or_default();
                if compact.len() > 60 {
                    format!("{}...", &compact[..60])
                } else if compact == "{}" {
                    String::new()
                } else {
                    compact
                }
            }
        }
    }

    pub fn format_tool_result_summary(result: &Value) -> String {
        if let Some(err) = result.get("error").and_then(|v| v.as_str()) {
            format!("ERROR: {}", err)
        } else if let Some(files) = result.get("files").and_then(|v| v.as_array()) {
            format!("{} item(s)", files.len())
        } else if let Some(lines) = result.get("total_lines").and_then(|v| v.as_u64()) {
            format!("{} line(s) read", lines)
        } else if let Some(bytes) = result.get("bytes_written").and_then(|v| v.as_u64()) {
            format!("{} byte(s) written", bytes)
        } else if let Some(matches) = result.get("matches").and_then(|v| v.as_array()) {
            format!("{} match(es)", matches.len())
        } else if let Some(code) = result.get("exit_code").and_then(|v| v.as_i64()) {
            format!("exit code: {}", code)
        } else if let Some(passed) = result.get("passed").and_then(|v| v.as_bool()) {
            if passed {
                "PASSED".to_string()
            } else {
                "FAILED".to_string()
            }
        } else if let Some(msg) = result.get("message").and_then(|v| v.as_str()) {
            msg.to_string()
        } else {
            "ok".to_string()
        }
    }

    pub fn timestamp() -> String {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let hours = (now / 3600) % 24;
        let mins = (now / 60) % 60;
        let secs = now % 60;
        format!("{:02}:{:02}:{:02}", hours, mins, secs)
    }

    fn dev_log_path() -> PathBuf {
        let current_dir = Path::new(".cudots");
        let current_path = current_dir.join("dev.log");
        let legacy_path = Path::new(".conets").join("dev.log");

        if !current_path.exists() {
            let _ = std::fs::create_dir_all(current_dir);
            if legacy_path.exists() {
                // Preserve diagnostics from the pre-rename application rather
                // than making log readers search both locations forever.
                let _ = std::fs::copy(&legacy_path, &current_path);
            }
        }

        current_path
    }

    pub fn append_log(tag: &str, message: &str) {
        let ts = Self::timestamp();
        let line = format!("[{}] [{}] {}\n", ts, tag, message);

        let path = Self::dev_log_path();
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = file.write_all(line.as_bytes());
        }
    }

    pub fn log_tool_start(turn: usize, tool: &str, args: &Value) -> String {
        let summary = Self::format_tool_args_summary(tool, args);
        let compact_json = serde_json::to_string(args).unwrap_or_default();
        let log_msg = format!("turn={} tool={} args={}", turn, tool, compact_json);
        Self::append_log("TOOL_CALL", &log_msg);
        info!(target: "cudots::dev", turn, tool, %summary, "Executing tool");
        summary
    }

    pub fn log_tool_end(turn: usize, tool: &str, duration_ms: u64, result: &Value) -> String {
        let summary = Self::format_tool_result_summary(result);
        let is_err = result.get("error").is_some();
        let status = if is_err { "error" } else { "ok" };
        let log_msg = format!(
            "turn={} tool={} duration={}ms status={} result={}",
            turn, tool, duration_ms, status, summary
        );
        Self::append_log("TOOL_RESULT", &log_msg);
        info!(
            target: "cudots::dev",
            turn, tool, duration_ms, status, %summary,
            "Tool execution complete"
        );
        summary
    }

    pub fn log_verification(turn: usize, status: &str, duration_ms: u64, summary: &str) {
        let log_msg = format!(
            "turn={} status={} duration={}ms summary={}",
            turn, status, duration_ms, summary
        );
        Self::append_log("VERIFICATION", &log_msg);
        info!(
            target: "cudots::dev",
            turn, status, duration_ms, summary,
            "Verification run"
        );
    }

    pub fn recent_logs(count: usize) -> Vec<String> {
        let path = Self::dev_log_path();
        if let Ok(content) = std::fs::read_to_string(path) {
            let lines: Vec<&str> = content.lines().collect();
            let start = lines.len().saturating_sub(count);
            lines[start..].iter().map(|s| s.to_string()).collect()
        } else {
            Vec::new()
        }
    }
}

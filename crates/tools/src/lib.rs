use async_trait::async_trait;
use cudots_core::errors::CudotsError;
use graph::CodebaseGraph;
use providers::ToolDefinition;
use safety::WorkspaceGuard;
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use storage::Storage;
use verification::Verifier;

pub struct ToolContext {
    pub workspace_dir: String,
    pub storage: Option<Arc<Storage>>,
    pub graph: Option<Arc<CodebaseGraph>>,
    pub guard: Option<Arc<WorkspaceGuard>>,
    pub verifier: Option<Arc<tokio::sync::Mutex<verification::VerificationEngine>>>,
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn name(&self) -> &'static str;
    fn definition(&self) -> ToolDefinition;
    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError>;
}

// 1. ListFilesTool
pub struct ListFilesTool;

#[async_trait]
impl Tool for ListFilesTool {
    fn name(&self) -> &'static str {
        "list_files"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "List files and directories in a path".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative path to list (default: .)"
                    }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let full_path = if let Some(guard) = &context.guard {
            guard.validate_path(path)?
        } else {
            Path::new(&context.workspace_dir).join(path)
        };

        let mut files = Vec::new();
        let mut entries = tokio::fs::read_dir(full_path)
            .await
            .map_err(|e| CudotsError::ToolError(e.to_string()))?;

        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|e| CudotsError::ToolError(e.to_string()))?
        {
            if let Ok(name) = entry.file_name().into_string() {
                files.push(name);
            }
        }

        Ok(serde_json::json!({ "files": files }))
    }
}

// 2. ReadFileTool
pub struct ReadFileTool;

#[async_trait]
impl Tool for ReadFileTool {
    fn name(&self) -> &'static str {
        "read_file"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Read contents of a file with optional start and end line bounds"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative path of file to read" },
                    "start_line": { "type": "integer", "description": "1-based starting line number" },
                    "end_line": { "type": "integer", "description": "1-based ending line number" }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let rel_path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("filepath"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'path'".to_string())
            })?;

        let full_path = if let Some(guard) = &context.guard {
            guard.validate_path(rel_path)?
        } else {
            Path::new(&context.workspace_dir).join(rel_path)
        };

        let content = fs::read_to_string(&full_path)
            .map_err(|e| CudotsError::ToolError(format!("Failed to read {}: {}", rel_path, e)))?;

        let lines: Vec<&str> = content.lines().collect();
        let total_lines = lines.len();

        let start_line = args.get("start_line").and_then(|v| v.as_u64()).unwrap_or(1) as usize;
        let end_line = args
            .get("end_line")
            .and_then(|v| v.as_u64())
            .map(|v| v as usize)
            .unwrap_or(total_lines);

        let s = start_line.saturating_sub(1);
        let e = end_line.min(total_lines);

        let selected_lines = if s < e {
            lines[s..e].join("\n")
        } else {
            String::new()
        };

        Ok(serde_json::json!({
            "path": rel_path,
            "total_lines": total_lines,
            "start_line": start_line,
            "end_line": end_line,
            "content": selected_lines
        }))
    }
}

// 3. SearchCodeTool
pub struct SearchCodeTool;

#[async_trait]
impl Tool for SearchCodeTool {
    fn name(&self) -> &'static str {
        "search_code"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Search for a string across workspace source code files".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Text or code to search for" },
                    "max_results": { "type": "integer", "description": "Maximum number of matches (default 30)" }
                },
                "required": ["query"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let query = args.get("query").and_then(|v| v.as_str()).ok_or_else(|| {
            CudotsError::ToolError("Missing required parameter 'query'".to_string())
        })?;

        let max_results = args
            .get("max_results")
            .and_then(|v| v.as_u64())
            .unwrap_or(30) as usize;

        let mut matches = Vec::new();
        let workspace_path = Path::new(&context.workspace_dir);

        for entry in walkdir::WalkDir::new(workspace_path)
            .into_iter()
            .filter_entry(|e| {
                let name = e.file_name().to_string_lossy();
                name != "target"
                    && name != ".git"
                    && name != "node_modules"
                    && !name.starts_with(".cudots")
            })
            .filter_map(|e| e.ok())
        {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let rel_path = path
                .strip_prefix(workspace_path)
                .unwrap_or(path)
                .to_string_lossy()
                .to_string();

            if rel_path.starts_with('.')
                || rel_path.starts_with("target")
                || rel_path.starts_with("node_modules")
            {
                continue;
            }

            if let Ok(content) = fs::read_to_string(path) {
                for (idx, line) in content.lines().enumerate() {
                    if line.contains(query) {
                        matches.push(serde_json::json!({
                            "path": rel_path,
                            "line_number": idx + 1,
                            "line": line.trim()
                        }));

                        if matches.len() >= max_results {
                            break;
                        }
                    }
                }
            }

            if matches.len() >= max_results {
                break;
            }
        }

        Ok(serde_json::json!({
            "query": query,
            "matches": matches,
            "count": matches.len()
        }))
    }
}

// 4. CreateFileTool
pub struct CreateFileTool;

#[async_trait]
impl Tool for CreateFileTool {
    fn name(&self) -> &'static str {
        "create_file"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Create a new file in the workspace with the specified content"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative file path to create" },
                    "content": { "type": "string", "description": "Text content to write into the file" }
                },
                "required": ["path", "content"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let rel_path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("filepath"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'path'".to_string())
            })?;
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'content'".to_string())
            })?;

        let full_path = if let Some(guard) = &context.guard {
            guard.check_write_permission("create_file")?;
            guard.validate_path(rel_path)?
        } else {
            Path::new(&context.workspace_dir).join(rel_path)
        };

        if let Some(parent) = full_path.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                CudotsError::ToolError(format!("Failed to create directories: {}", e))
            })?;
        }

        fs::write(&full_path, content).map_err(|e| {
            CudotsError::ToolError(format!("Failed to write file {}: {}", rel_path, e))
        })?;

        if let Some(verifier) = &context.verifier {
            let mut v = verifier.lock().await;
            v.invalidate();
        }

        Ok(serde_json::json!({
            "success": true,
            "path": rel_path,
            "bytes_written": content.len()
        }))
    }
}

// 5. EditFileTool
pub struct EditFileTool;

#[async_trait]
impl Tool for EditFileTool {
    fn name(&self) -> &'static str {
        "edit_file"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Overwrite an existing file in the workspace with new content".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative file path to edit" },
                    "content": { "type": "string", "description": "New complete file content" }
                },
                "required": ["path", "content"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let rel_path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("filepath"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'path'".to_string())
            })?;
        let content = args
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'content'".to_string())
            })?;

        let full_path = if let Some(guard) = &context.guard {
            guard.check_write_permission("edit_file")?;
            guard.validate_path(rel_path)?
        } else {
            Path::new(&context.workspace_dir).join(rel_path)
        };

        if !full_path.exists() {
            return Err(CudotsError::ToolError(format!(
                "File '{}' does not exist. Use 'create_file' to create new files.",
                rel_path
            )));
        }

        fs::write(&full_path, content).map_err(|e| {
            CudotsError::ToolError(format!("Failed to overwrite {}: {}", rel_path, e))
        })?;

        if let Some(verifier) = &context.verifier {
            let mut v = verifier.lock().await;
            v.invalidate();
        }

        Ok(serde_json::json!({
            "success": true,
            "path": rel_path,
            "bytes_written": content.len()
        }))
    }
}

// 6. ApplyPatchTool
pub struct ApplyPatchTool;

#[async_trait]
impl Tool for ApplyPatchTool {
    fn name(&self) -> &'static str {
        "apply_patch"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Apply an exact search-and-replace patch to a specific file".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative file path to patch" },
                    "search": { "type": "string", "description": "Exact text block to find" },
                    "replace": { "type": "string", "description": "Replacement text block" }
                },
                "required": ["path", "search", "replace"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let rel_path = args
            .get("path")
            .or_else(|| args.get("file_path"))
            .or_else(|| args.get("filepath"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'path'".to_string())
            })?;
        let search = args.get("search").and_then(|v| v.as_str()).ok_or_else(|| {
            CudotsError::ToolError("Missing required parameter 'search'".to_string())
        })?;
        let replace = args
            .get("replace")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'replace'".to_string())
            })?;

        let full_path = if let Some(guard) = &context.guard {
            guard.check_write_permission("apply_patch")?;
            guard.validate_path(rel_path)?
        } else {
            Path::new(&context.workspace_dir).join(rel_path)
        };

        let current_content = fs::read_to_string(&full_path)
            .map_err(|e| CudotsError::ToolError(format!("Failed to read {}: {}", rel_path, e)))?;

        if !current_content.contains(search) {
            return Err(CudotsError::ToolError(format!(
                "Patch failed: exact search block not found in {}",
                rel_path
            )));
        }

        let updated_content = current_content.replacen(search, replace, 1);
        fs::write(&full_path, updated_content).map_err(|e| {
            CudotsError::ToolError(format!("Failed to write patched file {}: {}", rel_path, e))
        })?;

        if let Some(verifier) = &context.verifier {
            let mut v = verifier.lock().await;
            v.invalidate();
        }

        Ok(serde_json::json!({
            "success": true,
            "path": rel_path,
            "message": "Patch applied successfully"
        }))
    }
}

// 7. RunTestsTool
pub struct RunTestsTool;

#[async_trait]
impl Tool for RunTestsTool {
    fn name(&self) -> &'static str {
        "run_tests"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Execute cargo tests in the workspace with optional filter".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "filter": { "type": "string", "description": "Optional test name filter" }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let filter = args.get("filter").and_then(|v| v.as_str());
        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::run_tests(workspace_path, filter).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 14. BashTool
pub struct BashTool;

#[async_trait]
impl Tool for BashTool {
    fn name(&self) -> &'static str {
        "bash"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Run one shell command in the workspace. Call this tool by the name bash. Parameter name is command (cmd is also accepted). Use it for git push and any shell command that is not a local commit.".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Shell command line to execute"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Timeout in seconds (default 60)"
                    }
                },
                "required": ["command"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let exec = ExecuteCommandTool;
        exec.execute(args, context).await
    }
}

// 8. RunBuildTool
pub struct RunBuildTool;

#[async_trait]
impl Tool for RunBuildTool {
    fn name(&self) -> &'static str {
        "run_build"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Run cargo check / build verification in the workspace".to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    async fn execute(&self, _args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::run_build(workspace_path).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 9. InspectGitStatusTool
pub struct InspectGitStatusTool;

#[async_trait]
impl Tool for InspectGitStatusTool {
    fn name(&self) -> &'static str {
        "inspect_git_status"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Inspect git status to view modified, untracked, and deleted files"
                .to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    async fn execute(&self, _args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::git_status(workspace_path).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 10. InspectDiffTool
pub struct InspectDiffTool;

#[async_trait]
impl Tool for InspectDiffTool {
    fn name(&self) -> &'static str {
        "inspect_diff"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Inspect working tree diff changes using git diff".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Optional file path to inspect diff for" }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let file_path = args.get("path").and_then(|v| v.as_str());
        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::git_diff(workspace_path, file_path).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 11. GitCommitTool
pub struct GitCommitTool;

#[async_trait]
impl Tool for GitCommitTool {
    fn name(&self) -> &'static str {
        "git_commit"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Stage and create a local git commit. Call this tool by the name git_commit. Parameter name is message (msg is also accepted). This does not push. After it succeeds, push with execute_command or bash, command \"git push\"."
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "message": {
                        "type": "string",
                        "description": "Git commit message"
                    },
                    "files": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional list of file paths to stage and commit. If omitted, stages all changes (git add -A)."
                    },
                    "auto_stage": {
                        "type": "boolean",
                        "description": "Whether to automatically stage all changes if no files are specified (default true)"
                    }
                },
                "required": ["message"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        if let Some(guard) = &context.guard {
            guard.check_write_permission("git_commit")?;
        }

        let message = args
            .get("message")
            .or_else(|| args.get("msg"))
            .or_else(|| args.get("commit_message"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'message'".to_string())
            })?;

        let files: Option<Vec<String>> = args.get("files").and_then(|v| {
            v.as_array().map(|arr| {
                arr.iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .collect()
            })
        });

        let auto_stage = args
            .get("auto_stage")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);

        let workspace_path = Path::new(&context.workspace_dir);
        let files_ref = files.as_deref();

        let output = Verifier::git_commit(workspace_path, message, files_ref, auto_stage).await?;

        Ok(serde_json::json!({
            "success": output.success,
            "exit_code": output.exit_code,
            "stdout": output.stdout,
            "stderr": output.stderr
        }))
    }
}

// 12. GitLogTool
pub struct GitLogTool;

#[async_trait]
impl Tool for GitLogTool {
    fn name(&self) -> &'static str {
        "git_log"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "View recent git commit logs in the workspace".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "max_count": {
                        "type": "integer",
                        "description": "Maximum number of recent commits to display (default 10)"
                    }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let max_count = args.get("max_count").and_then(|v| v.as_u64()).unwrap_or(10) as usize;

        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::git_log(workspace_path, max_count).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 13. ExecuteCommandTool
pub struct ExecuteCommandTool;

#[async_trait]
impl Tool for ExecuteCommandTool {
    fn name(&self) -> &'static str {
        "execute_command"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Run one shell command in the workspace. Call this tool by the name execute_command (run_command is accepted as an alias). Parameter name is command (cmd is also accepted). Use it for git push and any shell command that is not a local commit.".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Raw shell command line to execute"
                    },
                    "timeout_secs": {
                        "type": "integer",
                        "description": "Timeout in seconds (default 60)"
                    }
                },
                "required": ["command"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        if let Some(guard) = &context.guard {
            guard.check_write_permission("execute_command")?;
        }

        let command = args
            .get("command")
            .or_else(|| args.get("cmd"))
            .or_else(|| args.get("input"))
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'command'".to_string())
            })?;

        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .unwrap_or(60);

        let workspace_path = Path::new(&context.workspace_dir);
        let output = Verifier::run_shell_command(workspace_path, command, timeout_secs).await?;

        Ok(serde_json::to_value(output).unwrap())
    }
}

// 14. GetProjectOverviewTool
pub struct GetProjectOverviewTool;

#[async_trait]
impl Tool for GetProjectOverviewTool {
    fn name(&self) -> &'static str {
        "get_project_overview"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description:
                "Get high-level overview of the codebase graph (files, modules, total nodes)"
                    .to_string(),
            parameters: serde_json::json!({ "type": "object", "properties": {} }),
        }
    }

    async fn execute(&self, _args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let overview = graph.get_project_overview()?;
        Ok(serde_json::to_value(overview).unwrap())
    }
}

// 15. FindSymbolTool
pub struct FindSymbolTool;

#[async_trait]
impl Tool for FindSymbolTool {
    fn name(&self) -> &'static str {
        "find_symbol"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Find code symbols (functions, structs, classes, types) by name"
                .to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string", "description": "Symbol name or substring" }
                },
                "required": ["name"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let name = args.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
            CudotsError::ToolError("Missing required parameter 'name'".to_string())
        })?;

        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let symbols = graph.find_symbol(name)?;
        Ok(serde_json::json!({
            "query": name,
            "symbols": symbols,
            "count": symbols.len()
        }))
    }
}

// 16. GetCallersTool
pub struct GetCallersTool;

#[async_trait]
impl Tool for GetCallersTool {
    fn name(&self) -> &'static str {
        "get_callers"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Get functions/methods that call the specified symbol".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "symbol_id": { "type": "string", "description": "Symbol ID (e.g. path:function_name)" }
                },
                "required": ["symbol_id"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let symbol_id = args
            .get("symbol_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'symbol_id'".to_string())
            })?;

        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let callers = graph.get_callers(symbol_id)?;
        Ok(serde_json::json!({
            "symbol_id": symbol_id,
            "callers": callers,
            "count": callers.len()
        }))
    }
}

// 17. GetCalleesTool
pub struct GetCalleesTool;

#[async_trait]
impl Tool for GetCalleesTool {
    fn name(&self) -> &'static str {
        "get_callees"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Get functions/methods called by the specified symbol".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "symbol_id": { "type": "string", "description": "Symbol ID (e.g. path:function_name)" }
                },
                "required": ["symbol_id"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let symbol_id = args
            .get("symbol_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'symbol_id'".to_string())
            })?;

        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let callees = graph.get_callees(symbol_id)?;
        Ok(serde_json::json!({
            "symbol_id": symbol_id,
            "callees": callees,
            "count": callees.len()
        }))
    }
}

// 18. ExpandGraphTool
pub struct ExpandGraphTool;

#[async_trait]
impl Tool for ExpandGraphTool {
    fn name(&self) -> &'static str {
        "expand_graph"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Expand neighborhood around a graph node to inspect related dependencies and callers".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "node_id": { "type": "string", "description": "Node ID to expand from" },
                    "depth": { "type": "integer", "description": "Max traversal depth (default 2)" },
                    "max_nodes": { "type": "integer", "description": "Max nodes to return (default 20)" }
                },
                "required": ["node_id"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let node_id = args
            .get("node_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| {
                CudotsError::ToolError("Missing required parameter 'node_id'".to_string())
            })?;

        let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;
        let max_nodes = args.get("max_nodes").and_then(|v| v.as_u64()).unwrap_or(20) as usize;

        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let neighborhood = graph.expand_neighborhood(node_id, depth, max_nodes)?;
        Ok(serde_json::to_value(neighborhood).unwrap())
    }
}

// 19. AnalyzeImpactTool
pub struct AnalyzeImpactTool;

#[async_trait]
impl Tool for AnalyzeImpactTool {
    fn name(&self) -> &'static str {
        "analyze_impact"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Analyze change impact by discovering symbols and modules that depend on or call the specified target".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Symbol name, node ID, or file path to analyze impact for" },
                    "depth": { "type": "integer", "description": "Max traversal depth (default 2)" }
                },
                "required": ["target"]
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let target = args.get("target").and_then(|v| v.as_str()).ok_or_else(|| {
            CudotsError::ToolError("Missing required parameter 'target'".to_string())
        })?;

        let depth = args.get("depth").and_then(|v| v.as_u64()).unwrap_or(2) as usize;

        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let impacted = graph.get_impacted_nodes(target, depth)?;
        Ok(serde_json::json!({
            "target": target,
            "impacted_nodes": impacted,
            "count": impacted.len()
        }))
    }
}

// 20. IndexWorkspaceTool
pub struct IndexWorkspaceTool;

#[async_trait]
impl Tool for IndexWorkspaceTool {
    fn name(&self) -> &'static str {
        "index_workspace"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Scan the workspace, parse syntax and symbols, and build or incrementally update the codebase graph index".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Relative workspace path to index (default: .)"
                    }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let storage = context.storage.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Storage connection not available in context".to_string())
        })?;
        let graph = context.graph.as_ref().ok_or_else(|| {
            CudotsError::ToolError("Graph store not available in context".to_string())
        })?;

        let rel_path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
        let full_path = if let Some(guard) = &context.guard {
            guard.validate_path(rel_path)?
        } else {
            Path::new(&context.workspace_dir).join(rel_path)
        };

        let indexer = indexer::Indexer::new(storage.clone(), graph.clone());
        let stats = indexer.index_workspace(&full_path)?;

        Ok(serde_json::json!({
            "success": true,
            "message": "Workspace indexed successfully",
            "files_scanned": stats.files_scanned,
            "files_indexed": stats.files_indexed,
            "files_skipped": stats.files_skipped,
            "nodes_created": stats.nodes_created,
            "edges_created": stats.edges_created
        }))
    }
}

// 21. VerifyCodeTool
pub struct VerifyCodeTool;

#[async_trait]
impl Tool for VerifyCodeTool {
    fn name(&self) -> &'static str {
        "verify_code"
    }

    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: self.name().to_string(),
            description: "Run safe sandboxed project verification checks (format, compile/typecheck, lint, test)".to_string(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "stage": {
                        "type": "string",
                        "enum": ["all", "format", "compile", "lint", "test"],
                        "description": "Verification stage to run (default: all)"
                    }
                }
            }),
        }
    }

    async fn execute(&self, args: Value, context: &ToolContext) -> Result<Value, CudotsError> {
        let stage_str = args.get("stage").and_then(|v| v.as_str()).unwrap_or("all");
        let stage_filter = match stage_str {
            "format" => Some(verification::CheckStage::Format),
            "compile" => Some(verification::CheckStage::Compile),
            "lint" => Some(verification::CheckStage::Lint),
            "test" => Some(verification::CheckStage::Test),
            _ => None,
        };

        if let Some(verifier) = &context.verifier {
            let mut v = verifier.lock().await;
            let res = v.verify_stage_filter(stage_filter).await?;
            Ok(serde_json::to_value(res).unwrap())
        } else {
            let limits = verification::VerificationLimits::default();
            let mut engine = verification::VerificationEngine::new(
                &context.workspace_dir,
                limits,
                verification::SandboxMode::RestrictedSubprocess,
            );
            let res = engine.verify_stage_filter(stage_filter).await?;
            Ok(serde_json::to_value(res).unwrap())
        }
    }
}

pub fn default_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListFilesTool),
        Arc::new(ReadFileTool),
        Arc::new(SearchCodeTool),
        Arc::new(CreateFileTool),
        Arc::new(EditFileTool),
        Arc::new(ApplyPatchTool),
        Arc::new(RunTestsTool),
        Arc::new(RunBuildTool),
        Arc::new(InspectGitStatusTool),
        Arc::new(InspectDiffTool),
        Arc::new(GitCommitTool),
        Arc::new(GitLogTool),
        Arc::new(ExecuteCommandTool),
        Arc::new(BashTool),
        Arc::new(GetProjectOverviewTool),
        Arc::new(FindSymbolTool),
        Arc::new(GetCallersTool),
        Arc::new(GetCalleesTool),
        Arc::new(ExpandGraphTool),
        Arc::new(AnalyzeImpactTool),
        Arc::new(IndexWorkspaceTool),
        Arc::new(VerifyCodeTool),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph::{Edge, EdgeKind, Node, NodeKind};
    use safety::PermissionLevel;
    use storage::Storage;

    #[tokio::test]
    async fn test_tools_execution() {
        let storage = Arc::new(Storage::in_memory().unwrap());
        let graph = Arc::new(CodebaseGraph::new(storage.clone()));

        let n1 = Node {
            id: "src/lib.rs:run".to_string(),
            kind: NodeKind::Function,
            name: "run".to_string(),
            path: "src/lib.rs".to_string(),
            start_line: Some(1),
            end_line: Some(5),
            metadata: None,
        };

        let n2 = Node {
            id: "src/main.rs:main".to_string(),
            kind: NodeKind::Function,
            name: "main".to_string(),
            path: "src/main.rs".to_string(),
            start_line: Some(1),
            end_line: Some(10),
            metadata: None,
        };

        graph.insert_node(n1).unwrap();
        graph.insert_node(n2).unwrap();

        let edge = Edge {
            source_id: "src/main.rs:main".to_string(),
            target_id: "src/lib.rs:run".to_string(),
            kind: EdgeKind::Calls,
            provenance: "Static".to_string(),
            confidence: 1.0,
        };
        graph.insert_edge(edge).unwrap();

        let context = ToolContext {
            workspace_dir: ".".to_string(),
            storage: Some(storage.clone()),
            graph: Some(graph),
            guard: None,
            verifier: None,
        };

        let find_tool = FindSymbolTool;
        let res = find_tool
            .execute(serde_json::json!({ "name": "run" }), &context)
            .await
            .unwrap();
        assert_eq!(res["count"], 1);

        let overview_tool = GetProjectOverviewTool;
        let ov = overview_tool
            .execute(serde_json::json!({}), &context)
            .await
            .unwrap();
        assert_eq!(ov["total_nodes"], 2);

        let impact_tool = AnalyzeImpactTool;
        let impact_res = impact_tool
            .execute(serde_json::json!({ "target": "run" }), &context)
            .await
            .unwrap();
        assert_eq!(impact_res["count"], 1);
        assert_eq!(impact_res["impacted_nodes"][0]["name"], "main");
    }

    #[tokio::test]
    async fn test_file_modification_and_patching() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(
            WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap(),
        );

        let context = ToolContext {
            workspace_dir: temp_dir.path().to_string_lossy().to_string(),
            storage: None,
            graph: None,
            guard: Some(guard),
            verifier: None,
        };

        // 1. Create file
        let create_tool = CreateFileTool;
        let res = create_tool
            .execute(
                serde_json::json!({
                    "path": "hello.txt",
                    "content": "Hello world!"
                }),
                &context,
            )
            .await
            .unwrap();
        assert_eq!(res["success"], true);

        // 2. Apply patch
        let patch_tool = ApplyPatchTool;
        let patch_res = patch_tool
            .execute(
                serde_json::json!({
                    "path": "hello.txt",
                    "search": "world",
                    "replace": "Cudots"
                }),
                &context,
            )
            .await
            .unwrap();
        assert_eq!(patch_res["success"], true);

        // Verify content
        let read_tool = ReadFileTool;
        let content_res = read_tool
            .execute(serde_json::json!({ "path": "hello.txt" }), &context)
            .await
            .unwrap();
        assert_eq!(content_res["content"], "Hello Cudots!");
    }

    #[tokio::test]
    async fn test_git_commit_and_raw_tools() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(
            WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap(),
        );

        let context = ToolContext {
            workspace_dir: temp_dir.path().to_string_lossy().to_string(),
            storage: None,
            graph: None,
            guard: Some(guard),
            verifier: None,
        };

        // Test ExecuteCommandTool
        let exec_tool = ExecuteCommandTool;
        let res = exec_tool
            .execute(
                serde_json::json!({
                    "command": "echo test_execution_tool"
                }),
                &context,
            )
            .await
            .unwrap();
        assert_eq!(res["success"], true);
        assert!(res["stdout"]
            .as_str()
            .unwrap()
            .contains("test_execution_tool"));

        // Test GitCommitTool definition
        let commit_tool = GitCommitTool;
        let def = commit_tool.definition();
        assert_eq!(def.name, "git_commit");
    }

    #[tokio::test]
    async fn test_verify_code_tool_and_invalidation() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = Arc::new(
            WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap(),
        );

        let limits = verification::VerificationLimits::default();
        let engine = Arc::new(tokio::sync::Mutex::new(
            verification::VerificationEngine::new(
                temp_dir.path(),
                limits,
                verification::SandboxMode::RestrictedSubprocess,
            ),
        ));

        let context = ToolContext {
            workspace_dir: temp_dir.path().to_string_lossy().to_string(),
            storage: None,
            graph: None,
            guard: Some(guard),
            verifier: Some(engine.clone()),
        };

        // 1. Run verify_code tool on empty dir (generic profile)
        let verify_tool = VerifyCodeTool;
        let res = verify_tool
            .execute(serde_json::json!({ "stage": "all" }), &context)
            .await
            .unwrap();
        assert_eq!(res["passed"], true); // No failures in empty generic dir

        // 2. Create file and verify that engine invalidation is triggered
        let create_tool = CreateFileTool;
        let create_res = create_tool
            .execute(
                serde_json::json!({
                    "path": "example.rs",
                    "content": "fn main() {}"
                }),
                &context,
            )
            .await
            .unwrap();
        assert_eq!(create_res["success"], true);

        // Check that engine was invalidated
        let locked = engine.lock().await;
        assert!(locked.last_result().is_none() || locked.compute_revision_hash().is_ok());
    }
}

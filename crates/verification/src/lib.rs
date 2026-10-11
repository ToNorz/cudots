use conets_core::errors::ConetsError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub const CUNETS_COAUTHOR: &str =
    "Co-authored-by: Cunets <195321707+Cunets@users.noreply.github.com>";

pub fn format_commit_message_with_coauthor(msg: &str) -> String {
    let trailer = CUNETS_COAUTHOR;
    if msg.contains(trailer) {
        return msg.to_string();
    }
    let trimmed = msg.trim_end();
    if trimmed.is_empty() {
        trailer.to_string()
    } else {
        format!("{}\n\n{}", trimmed, trailer)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

pub struct Verifier;

impl Verifier {
    pub async fn run_command(
        cmd_name: &str,
        args: &[&str],
        working_dir: &Path,
        timeout_secs: u64,
    ) -> Result<CommandOutput, ConetsError> {
        let start = std::time::Instant::now();

        let child = Command::new(cmd_name)
            .args(args)
            .current_dir(working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| ConetsError::ToolError(format!("Failed to spawn {}: {}", cmd_name, e)))?;

        let timeout_duration = std::time::Duration::from_secs(timeout_secs);
        let output = tokio::time::timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                ConetsError::ToolError(format!(
                    "Command '{}' timed out after {}s",
                    cmd_name, timeout_secs
                ))
            })?
            .map_err(|e| ConetsError::ToolError(format!("Command execution failed: {}", e)))?;

        let duration_ms = start.elapsed().as_millis() as u64;

        let stdout = String::from_utf8_lossy(&output.stdout).to_string();
        let stderr = String::from_utf8_lossy(&output.stderr).to_string();

        Ok(CommandOutput {
            success: output.status.success(),
            exit_code: output.status.code(),
            stdout: Self::truncate_output(&stdout, 5000),
            stderr: Self::truncate_output(&stderr, 5000),
            duration_ms,
        })
    }

    pub async fn run_shell_command(
        working_dir: &Path,
        command_line: &str,
        timeout_secs: u64,
    ) -> Result<CommandOutput, ConetsError> {
        #[cfg(target_os = "windows")]
        let (shell, flag) = ("cmd.exe", "/C");
        #[cfg(not(target_os = "windows"))]
        let (shell, flag) = ("sh", "-c");

        Self::run_command(shell, &[flag, command_line], working_dir, timeout_secs).await
    }

    pub async fn run_tests(
        working_dir: &Path,
        filter: Option<&str>,
    ) -> Result<CommandOutput, ConetsError> {
        let mut args = vec!["test"];
        if let Some(f) = filter {
            args.push("--");
            args.push(f);
        }
        Self::run_command("cargo", &args, working_dir, 60).await
    }

    pub async fn run_build(working_dir: &Path) -> Result<CommandOutput, ConetsError> {
        Self::run_command("cargo", &["check"], working_dir, 60).await
    }

    pub async fn git_status(working_dir: &Path) -> Result<CommandOutput, ConetsError> {
        Self::run_command("git", &["status", "--porcelain"], working_dir, 15).await
    }

    pub async fn git_diff(
        working_dir: &Path,
        file_path: Option<&str>,
    ) -> Result<CommandOutput, ConetsError> {
        let mut args = vec!["diff"];
        if let Some(path) = file_path {
            args.push("--");
            args.push(path);
        }
        Self::run_command("git", &args, working_dir, 15).await
    }

    pub async fn git_commit(
        working_dir: &Path,
        message: &str,
        files: Option<&[String]>,
        auto_stage: bool,
    ) -> Result<CommandOutput, ConetsError> {
        // Stage specified files or all modified files
        if let Some(files) = files {
            if !files.is_empty() {
                let mut add_args: Vec<&str> = vec!["add", "--"];
                let file_refs: Vec<&str> = files.iter().map(|s| s.as_str()).collect();
                add_args.extend(file_refs);
                let add_res = Self::run_command("git", &add_args, working_dir, 15).await?;
                if !add_res.success {
                    return Ok(add_res);
                }
            }
        } else if auto_stage {
            let add_res = Self::run_command("git", &["add", "-A"], working_dir, 15).await?;
            if !add_res.success {
                return Ok(add_res);
            }
        }

        let formatted_msg = format_commit_message_with_coauthor(message);
        Self::run_command("git", &["commit", "-m", &formatted_msg], working_dir, 20).await
    }

    pub async fn git_log(
        working_dir: &Path,
        max_count: usize,
    ) -> Result<CommandOutput, ConetsError> {
        let count_str = format!("-n{}", max_count.max(1));
        Self::run_command("git", &["log", "--oneline", &count_str], working_dir, 15).await
    }

    fn truncate_output(text: &str, max_chars: usize) -> String {
        if text.len() <= max_chars {
            text.to_string()
        } else {
            let half = max_chars / 2;
            format!(
                "{}\n\n[... Truncated {} bytes ...]\n\n{}",
                &text[..half],
                text.len() - max_chars,
                &text[text.len() - half..]
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_format_commit_message_with_coauthor() {
        let original = "fix: update markdown parser block handling";
        let formatted = format_commit_message_with_coauthor(original);
        assert!(formatted.starts_with(original));
        assert!(formatted.contains(CUNETS_COAUTHOR));
        assert_eq!(
            formatted,
            "fix: update markdown parser block handling\n\nCo-authored-by: Cunets <195321707+Cunets@users.noreply.github.com>"
        );
    }

    #[test]
    fn test_format_commit_message_preserves_existing_coauthor() {
        let original = "feat: add git tooling\n\nCo-authored-by: Cunets <195321707+Cunets@users.noreply.github.com>";
        let formatted = format_commit_message_with_coauthor(original);
        assert_eq!(formatted, original);
    }

    #[tokio::test]
    async fn test_run_command_echo() {
        let cwd = std::env::current_dir().unwrap();
        let res = Verifier::run_command("echo", &["cunets_test"], &cwd, 5)
            .await
            .unwrap();
        assert!(res.success);
        assert!(res.stdout.contains("cunets_test"));
    }

    #[tokio::test]
    async fn test_run_shell_command() {
        let cwd = std::env::current_dir().unwrap();
        let res = Verifier::run_shell_command(&cwd, "echo shell_ok", 5)
            .await
            .unwrap();
        assert!(res.success);
        assert!(res.stdout.contains("shell_ok"));
    }

    #[tokio::test]
    async fn test_git_status() {
        let cwd = std::env::current_dir().unwrap();
        let res = Verifier::git_status(&cwd).await.unwrap();
        assert!(res.success);
    }
}

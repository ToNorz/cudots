pub mod engine;
pub mod profile;
pub mod sandbox;
pub mod types;

pub use engine::VerificationEngine;
pub use profile::ProjectProfile;
pub use sandbox::SandboxRunner;
pub use types::{
    CheckResult, CheckStage, CheckStatus, SandboxMode, VerificationLimits, VerificationSuiteResult,
};

use cudots_core::errors::CudotsError;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub const CUDOTS_COAUTHOR: &str =
    "Co-authored-by: Cudots <195321707+Cudots@users.noreply.github.com>";

pub fn format_commit_message_with_coauthor(msg: &str) -> String {
    let trailer = CUDOTS_COAUTHOR;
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
    ) -> Result<CommandOutput, CudotsError> {
        let start = std::time::Instant::now();

        let child = Command::new(cmd_name)
            .args(args)
            .current_dir(working_dir)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| CudotsError::ToolError(format!("Failed to spawn {}: {}", cmd_name, e)))?;

        let timeout_duration = std::time::Duration::from_secs(timeout_secs);
        let output = tokio::time::timeout(timeout_duration, child.wait_with_output())
            .await
            .map_err(|_| {
                CudotsError::ToolError(format!(
                    "Command '{}' timed out after {}s",
                    cmd_name, timeout_secs
                ))
            })?
            .map_err(|e| CudotsError::ToolError(format!("Command execution failed: {}", e)))?;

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
    ) -> Result<CommandOutput, CudotsError> {
        #[cfg(target_os = "windows")]
        let (shell, flag) = ("cmd.exe", "/C");
        #[cfg(not(target_os = "windows"))]
        let (shell, flag) = ("sh", "-c");

        Self::run_command(shell, &[flag, command_line], working_dir, timeout_secs).await
    }

    pub async fn run_tests(
        working_dir: &Path,
        filter: Option<&str>,
    ) -> Result<CommandOutput, CudotsError> {
        let mut args = vec!["test"];
        if let Some(f) = filter {
            args.push("--");
            args.push(f);
        }
        Self::run_command("cargo", &args, working_dir, 60).await
    }

    pub async fn run_build(working_dir: &Path) -> Result<CommandOutput, CudotsError> {
        Self::run_command("cargo", &["check"], working_dir, 60).await
    }

    pub async fn git_status(working_dir: &Path) -> Result<CommandOutput, CudotsError> {
        Self::run_command("git", &["status", "--porcelain"], working_dir, 15).await
    }

    pub async fn git_diff(
        working_dir: &Path,
        file_path: Option<&str>,
    ) -> Result<CommandOutput, CudotsError> {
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
    ) -> Result<CommandOutput, CudotsError> {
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
    ) -> Result<CommandOutput, CudotsError> {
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
        assert!(formatted.contains(CUDOTS_COAUTHOR));
        assert_eq!(
            formatted,
            "fix: update markdown parser block handling\n\nCo-authored-by: Cudots <195321707+Cudots@users.noreply.github.com>"
        );
    }

    #[test]
    fn test_format_commit_message_preserves_existing_coauthor() {
        let original = "feat: add git tooling\n\nCo-authored-by: Cudots <195321707+Cudots@users.noreply.github.com>";
        let formatted = format_commit_message_with_coauthor(original);
        assert_eq!(formatted, original);
    }

    #[tokio::test]
    async fn test_run_command_echo() {
        let cwd = std::env::current_dir().unwrap();
        let res = Verifier::run_command("echo", &["cudots_test"], &cwd, 5)
            .await
            .unwrap();
        assert!(res.success);
        assert!(res.stdout.contains("cudots_test"));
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

    #[test]
    fn test_environment_sanitization_filters_secrets() {
        assert!(SandboxRunner::is_sensitive_env_key("GEMINI_API_KEY"));
        assert!(SandboxRunner::is_sensitive_env_key("OPENROUTER_API_KEY"));
        assert!(SandboxRunner::is_sensitive_env_key("SSH_AUTH_SOCK"));
        assert!(SandboxRunner::is_sensitive_env_key("GITHUB_TOKEN"));
        assert!(SandboxRunner::is_sensitive_env_key("MY_SECRET_PASSWORD"));
        assert!(!SandboxRunner::is_sensitive_env_key("PATH"));
        assert!(!SandboxRunner::is_sensitive_env_key("USER"));
        assert!(!SandboxRunner::is_sensitive_env_key("HOME"));

        let envs = SandboxRunner::sanitize_environment(false);
        for (k, _) in &envs {
            assert!(!SandboxRunner::is_sensitive_env_key(k));
        }
        // Network disabled should contain CARGO_NET_OFFLINE
        assert!(envs
            .iter()
            .any(|(k, v)| k == "CARGO_NET_OFFLINE" && v == "true"));
    }

    #[test]
    fn test_output_truncation() {
        let long_str = "a".repeat(200);
        let truncated = SandboxRunner::truncate_output(&long_str, 50);
        assert!(truncated.contains("Truncated 150 bytes"));
        assert!(truncated.len() < long_str.len());
    }

    #[tokio::test]
    async fn test_sandbox_subprocess_execution() {
        let cwd = std::env::current_dir().unwrap();
        let limits = VerificationLimits::default();
        let res = SandboxRunner::execute(
            &cwd,
            "echo",
            &["verification_sandbox_ok"],
            &SandboxMode::RestrictedSubprocess,
            &limits,
        )
        .await
        .unwrap();

        assert_eq!(res.status, CheckStatus::Passed);
        assert_eq!(res.exit_code, Some(0));
        assert!(res.stdout.contains("verification_sandbox_ok"));
    }

    #[tokio::test]
    async fn test_sandbox_subprocess_timeout() {
        let cwd = std::env::current_dir().unwrap();
        let limits = VerificationLimits {
            command_timeout_secs: 1,
            ..Default::default()
        };
        let res = SandboxRunner::execute(
            &cwd,
            "sleep",
            &["3"],
            &SandboxMode::RestrictedSubprocess,
            &limits,
        )
        .await
        .unwrap();

        assert_eq!(res.status, CheckStatus::TimedOut);
    }

    #[test]
    fn test_revision_hash_and_invalidation() {
        let temp = tempfile::tempdir().unwrap();
        let limits = VerificationLimits::default();
        let mut engine =
            VerificationEngine::new(temp.path(), limits, SandboxMode::RestrictedSubprocess);

        let hash1 = engine.compute_revision_hash().unwrap();

        // Create a file in tempdir
        std::fs::write(temp.path().join("test.txt"), "hello world").unwrap();
        let hash2 = engine.compute_revision_hash().unwrap();
        assert_ne!(hash1, hash2);

        // Invalidation resets cached revision
        engine.invalidate();
        assert!(engine.last_result().is_none());
    }

    #[test]
    fn test_extract_actionable_error() {
        let stderr = "error[E0425]: cannot find value `foo` in this scope\n --> src/main.rs:5:10\nSome other message";
        let summary = VerificationEngine::extract_actionable_error(stderr, "");
        assert!(summary.contains("error[E0425]"));
        assert!(summary.contains("src/main.rs:5:10"));
    }

    #[test]
    fn test_format_agent_feedback() {
        let suite = VerificationSuiteResult {
            passed: false,
            stages_run: vec![CheckStage::Compile, CheckStage::Test],
            results: vec![
                CheckResult {
                    stage: CheckStage::Compile,
                    name: "cargo check".to_string(),
                    command: "cargo check".to_string(),
                    status: CheckStatus::Failed,
                    exit_code: Some(101),
                    stdout: "".to_string(),
                    stderr: "error[E0425]: cannot find value `x`".to_string(),
                    duration_ms: 120,
                    error_summary: Some("error[E0425]: cannot find value `x`".to_string()),
                },
                CheckResult {
                    stage: CheckStage::Test,
                    name: "cargo test".to_string(),
                    command: "cargo test".to_string(),
                    status: CheckStatus::Skipped,
                    exit_code: None,
                    stdout: "".to_string(),
                    stderr: "Skipped".to_string(),
                    duration_ms: 0,
                    error_summary: None,
                },
            ],
            total_duration_ms: 150,
            revision_hash: "abcdef1234567890".to_string(),
            failure_summary: Some("- cargo check (FAILED): error[E0425]".to_string()),
        };

        let feedback = VerificationEngine::format_agent_feedback(&suite);
        assert!(feedback.contains("[Verification Failed]"));
        assert!(feedback.contains("Compile (cargo check): FAILED"));
        assert!(feedback.contains("error[E0425]"));
        assert!(feedback.contains("Test (cargo test): SKIPPED"));
    }

    #[test]
    fn test_project_profile_detection() {
        let temp = tempfile::tempdir().unwrap();
        // Empty dir => generic
        let profile = ProjectProfile::detect(temp.path());
        assert_eq!(profile.project_type, "generic");

        // Cargo.toml => rust
        std::fs::write(
            temp.path().join("Cargo.toml"),
            "[package]\nname=\"foo\"\nversion=\"0.1.0\"\n",
        )
        .unwrap();
        let rust_profile = ProjectProfile::detect(temp.path());
        assert_eq!(rust_profile.project_type, "rust");
        assert!(!rust_profile.checks.is_empty());
    }

    #[tokio::test]
    async fn test_concurrent_run_rejection() {
        let temp = tempfile::tempdir().unwrap();
        let limits = VerificationLimits::default();
        let engine = std::sync::Arc::new(tokio::sync::Mutex::new(VerificationEngine::new(
            temp.path(),
            limits,
            SandboxMode::RestrictedSubprocess,
        )));

        // Directly verify is_running flag logic
        let mut e = engine.lock().await;
        e.is_running
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let res = e.verify_stage_filter(None).await;
        assert!(res.is_err());
        let err_msg = res.unwrap_err().to_string();
        assert!(err_msg.contains("already in progress"));
    }
}

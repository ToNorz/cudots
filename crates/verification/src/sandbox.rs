use crate::types::{CheckStatus, SandboxMode, VerificationLimits};
use cudots_core::errors::CudotsError;
use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use tokio::process::Command;

pub struct SandboxRunner;

#[derive(Debug, Clone)]
pub struct RawExecutionResult {
    pub status: CheckStatus,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
}

impl SandboxRunner {
    pub fn is_sensitive_env_key(key: &str) -> bool {
        let upper = key.to_uppercase();
        upper.contains("KEY")
            || upper.contains("SECRET")
            || upper.contains("TOKEN")
            || upper.contains("AUTH")
            || upper.contains("PASS")
            || upper.contains("CREDENTIAL")
            || upper.contains("PRIVATE")
            || upper.contains("CERT")
            || upper.starts_with("SSH_")
            || upper.starts_with("AWS_")
            || upper.starts_with("GITHUB_")
            || upper.starts_with("GITLAB_")
            || upper.starts_with("OPENAI_")
            || upper.starts_with("GEMINI_")
            || upper.starts_with("OPENROUTER_")
            || upper.starts_with("MISTRAL_")
            || upper.starts_with("ANTHROPIC_")
            || upper.starts_with("CUDOTS_")
    }

    pub fn sanitize_environment(network_enabled: bool) -> Vec<(String, String)> {
        let mut sanitized = Vec::new();

        let allowed_keys: HashSet<&str> = [
            "PATH",
            "HOME",
            "USER",
            "TMPDIR",
            "TEMP",
            "TMP",
            "TERM",
            "LANG",
            "LC_ALL",
            "LC_CTYPE",
            "SHELL",
            "CARGO_HOME",
            "RUSTUP_HOME",
            "CARGO",
            "RUSTC",
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
            "SYSTEMROOT",
            "WINDIR",
            "COMSPEC",
            "PATHEXT",
        ]
        .iter()
        .copied()
        .collect();

        for (k, v) in std::env::vars() {
            if Self::is_sensitive_env_key(&k) {
                continue;
            }
            if allowed_keys.contains(k.as_str()) || k.starts_with("LC_") {
                sanitized.push((k, v));
            }
        }

        if !network_enabled {
            sanitized.push(("CARGO_NET_OFFLINE".to_string(), "true".to_string()));
            sanitized.push(("HTTP_PROXY".to_string(), "".to_string()));
            sanitized.push(("HTTPS_PROXY".to_string(), "".to_string()));
            sanitized.push(("http_proxy".to_string(), "".to_string()));
            sanitized.push(("https_proxy".to_string(), "".to_string()));
            sanitized.push(("ALL_PROXY".to_string(), "".to_string()));
        }

        sanitized
    }

    pub fn is_executable_available(cmd: &str) -> bool {
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let full = dir.join(cmd);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if full.is_file() {
                        if let Ok(meta) = full.metadata() {
                            if meta.permissions().mode() & 0o111 != 0 {
                                return true;
                            }
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    if full.is_file() {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub async fn execute(
        working_dir: &Path,
        cmd_name: &str,
        args: &[&str],
        mode: &SandboxMode,
        limits: &VerificationLimits,
    ) -> Result<RawExecutionResult, CudotsError> {
        match mode {
            SandboxMode::Container => {
                Self::execute_container(working_dir, cmd_name, args, limits).await
            }
            SandboxMode::RestrictedSubprocess | SandboxMode::Host => {
                Self::execute_subprocess(working_dir, cmd_name, args, limits).await
            }
        }
    }

    async fn execute_subprocess(
        working_dir: &Path,
        cmd_name: &str,
        args: &[&str],
        limits: &VerificationLimits,
    ) -> Result<RawExecutionResult, CudotsError> {
        let start = std::time::Instant::now();
        let sanitized_env = Self::sanitize_environment(limits.network_enabled);

        let mut cmd = Command::new(cmd_name);
        cmd.args(args)
            .current_dir(working_dir)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        for (k, v) in sanitized_env {
            cmd.env(k, v);
        }

        #[cfg(unix)]
        {
            cmd.process_group(0);
        }

        #[allow(unused_mut)]
        let mut child = cmd.spawn().map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                CudotsError::ToolError(format!("Command '{}' not found in environment", cmd_name))
            } else {
                CudotsError::ToolError(format!("Failed to spawn {}: {}", cmd_name, e))
            }
        })?;

        let timeout_duration = std::time::Duration::from_secs(limits.command_timeout_secs);

        #[cfg(unix)]
        let child_pgid = child.id().map(|pid| pid as i32);

        let wait_result = tokio::time::timeout(timeout_duration, child.wait_with_output()).await;
        let duration_ms = start.elapsed().as_millis() as u64;

        match wait_result {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout).to_string();
                let stderr = String::from_utf8_lossy(&output.stderr).to_string();
                let success = output.status.success();
                let exit_code = output.status.code();

                let status = if success {
                    CheckStatus::Passed
                } else {
                    CheckStatus::Failed
                };

                Ok(RawExecutionResult {
                    status,
                    exit_code,
                    stdout: Self::truncate_output(&stdout, limits.max_output_bytes),
                    stderr: Self::truncate_output(&stderr, limits.max_output_bytes),
                    duration_ms,
                })
            }
            Ok(Err(e)) => Err(CudotsError::ToolError(format!(
                "Command execution error: {}",
                e
            ))),
            Err(_) => {
                #[cfg(unix)]
                {
                    if let Some(pgid) = child_pgid {
                        unsafe {
                            libc::kill(-pgid, libc::SIGKILL);
                        }
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = child.kill().await;
                }

                Ok(RawExecutionResult {
                    status: CheckStatus::TimedOut,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: format!(
                        "Execution timed out after {} seconds (enforced by verification limits)",
                        limits.command_timeout_secs
                    ),
                    duration_ms,
                })
            }
        }
    }

    async fn execute_container(
        working_dir: &Path,
        cmd_name: &str,
        args: &[&str],
        limits: &VerificationLimits,
    ) -> Result<RawExecutionResult, CudotsError> {
        let container_runtime = if Self::is_executable_available("podman") {
            "podman"
        } else if Self::is_executable_available("docker") {
            "docker"
        } else {
            return Err(CudotsError::ToolError(
                "Container sandbox requested, but neither rootless 'podman' nor 'docker' is available. Refusing unrestricted host fallback.".to_string(),
            ));
        };

        let mut container_args = vec!["run", "--rm"];

        if !limits.network_enabled {
            container_args.push("--net=none");
        }

        let dir_str = working_dir.to_string_lossy().to_string();
        let volume_mount = format!("{}:/workspace:z", dir_str);
        container_args.extend(["-v", &volume_mount, "-w", "/workspace"]);

        let sanitized_env = Self::sanitize_environment(limits.network_enabled);
        let env_strings: Vec<String> = sanitized_env
            .iter()
            .map(|(k, v)| format!("{}={}", k, v))
            .collect();

        for e in &env_strings {
            container_args.push("-e");
            container_args.push(e);
        }

        let default_image = "rust:latest";
        container_args.push(default_image);
        container_args.push(cmd_name);
        container_args.extend(args);

        Self::execute_subprocess(working_dir, container_runtime, &container_args, limits).await
    }

    pub fn truncate_output(text: &str, max_bytes: usize) -> String {
        if text.len() <= max_bytes {
            text.to_string()
        } else {
            // Cut between characters: slicing inside one would crash.
            let mut head = max_bytes / 2;
            while !text.is_char_boundary(head) {
                head -= 1;
            }
            let mut tail = text.len() - max_bytes / 2;
            while !text.is_char_boundary(tail) {
                tail += 1;
            }
            let start = &text[..head];
            let end = &text[tail..];
            format!(
                "{}\n\n[... Truncated {} bytes for bounded resource limits ...]\n\n{}",
                start,
                tail - head,
                end
            )
        }
    }
}

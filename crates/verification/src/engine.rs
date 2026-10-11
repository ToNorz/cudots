use crate::profile::ProjectProfile;
use crate::sandbox::SandboxRunner;
use crate::types::{
    CheckResult, CheckStage, CheckStatus, SandboxMode, VerificationLimits, VerificationSuiteResult,
};
use conets_core::errors::ConetsError;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use walkdir::WalkDir;

pub struct VerificationEngine {
    workspace_dir: PathBuf,
    limits: VerificationLimits,
    sandbox_mode: SandboxMode,
    last_verified_revision: Option<String>,
    last_suite_result: Option<VerificationSuiteResult>,
    pub(crate) is_running: Arc<AtomicBool>,
}

impl VerificationEngine {
    pub fn new(
        workspace_dir: impl AsRef<Path>,
        limits: VerificationLimits,
        sandbox_mode: SandboxMode,
    ) -> Self {
        Self {
            workspace_dir: workspace_dir.as_ref().to_path_buf(),
            limits,
            sandbox_mode,
            last_verified_revision: None,
            last_suite_result: None,
            is_running: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn workspace_dir(&self) -> &Path {
        &self.workspace_dir
    }

    pub fn limits(&self) -> &VerificationLimits {
        &self.limits
    }

    pub fn sandbox_mode(&self) -> &SandboxMode {
        &self.sandbox_mode
    }

    pub fn invalidate(&mut self) {
        self.last_verified_revision = None;
    }

    pub fn last_result(&self) -> Option<&VerificationSuiteResult> {
        self.last_suite_result.as_ref()
    }

    pub fn compute_revision_hash(&self) -> Result<String, ConetsError> {
        let mut hasher = Sha256::new();
        let base = &self.workspace_dir;

        let mut entries: Vec<_> = WalkDir::new(base)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 {
                    return true;
                }
                let name = e.file_name().to_string_lossy();
                !(name.starts_with('.')
                    || name == "target"
                    || name == "node_modules"
                    || name == "dist"
                    || name == "vendor")
            })
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_file())
            .collect();

        // Sort paths for deterministic hashing
        entries.sort_by(|a, b| a.path().cmp(b.path()));

        for entry in entries {
            let path = entry.path();
            if let Ok(rel) = path.strip_prefix(base) {
                hasher.update(rel.to_string_lossy().as_bytes());
            }

            if let Ok(meta) = entry.metadata() {
                hasher.update(meta.len().to_le_bytes());
                if let Ok(mtime) = meta.modified() {
                    if let Ok(dur) = mtime.duration_since(std::time::UNIX_EPOCH) {
                        hasher.update(dur.as_secs().to_le_bytes());
                        hasher.update(dur.subsec_nanos().to_le_bytes());
                    }
                }
            }
        }

        Ok(format!("{:x}", hasher.finalize()))
    }

    pub async fn verify_stage_filter(
        &mut self,
        stage_filter: Option<CheckStage>,
    ) -> Result<VerificationSuiteResult, ConetsError> {
        if self.is_running.swap(true, Ordering::SeqCst) {
            return Err(ConetsError::ToolError(
                "A verification run is already in progress. Duplicate concurrent runs are rejected to protect resources.".to_string(),
            ));
        }

        let run_flag = self.is_running.clone();
        struct ResetOnDrop(Arc<AtomicBool>);
        impl Drop for ResetOnDrop {
            fn drop(&mut self) {
                self.0.store(false, Ordering::SeqCst);
            }
        }
        let _guard = ResetOnDrop(run_flag);

        let current_revision = self.compute_revision_hash()?;

        // If no filter is applied and current revision already verified and passed, return cached result
        if stage_filter.is_none() {
            if let Some(cached_rev) = &self.last_verified_revision {
                if cached_rev == &current_revision {
                    if let Some(cached_result) = &self.last_suite_result {
                        if cached_result.passed {
                            return Ok(cached_result.clone());
                        }
                    }
                }
            }
        }

        let total_timeout = std::time::Duration::from_secs(self.limits.total_timeout_secs);
        let profile = ProjectProfile::detect(&self.workspace_dir);

        let start_time = std::time::Instant::now();
        let mut results = Vec::new();
        let mut critical_failed = false;

        let checks_to_run: Vec<_> = profile
            .checks
            .into_iter()
            .filter(|c| stage_filter.is_none() || Some(c.stage) == stage_filter)
            .collect();

        let mut stages_run = Vec::new();

        for check in checks_to_run {
            if !stages_run.contains(&check.stage) {
                stages_run.push(check.stage);
            }

            if critical_failed {
                results.push(CheckResult {
                    stage: check.stage,
                    name: check.name,
                    command: format!("{} {}", check.cmd, check.args.join(" ")),
                    status: CheckStatus::Skipped,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: "Skipped due to prior compilation failure".to_string(),
                    duration_ms: 0,
                    error_summary: None,
                });
                continue;
            }

            if !SandboxRunner::is_executable_available(&check.cmd) {
                results.push(CheckResult {
                    stage: check.stage,
                    name: check.name,
                    command: format!("{} {}", check.cmd, check.args.join(" ")),
                    status: CheckStatus::Unavailable,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: format!("Tool '{}' is unavailable on this host", check.cmd),
                    duration_ms: 0,
                    error_summary: Some(format!("Tool '{}' unavailable", check.cmd)),
                });
                continue;
            }

            // Check total elapsed time against total_timeout
            if start_time.elapsed() >= total_timeout {
                results.push(CheckResult {
                    stage: check.stage,
                    name: check.name,
                    command: format!("{} {}", check.cmd, check.args.join(" ")),
                    status: CheckStatus::TimedOut,
                    exit_code: None,
                    stdout: String::new(),
                    stderr: format!(
                        "Verification suite total timeout of {}s exceeded",
                        self.limits.total_timeout_secs
                    ),
                    duration_ms: 0,
                    error_summary: Some("Total suite timeout exceeded".to_string()),
                });
                break;
            }

            let arg_refs: Vec<&str> = check.args.iter().map(|s| s.as_str()).collect();
            let raw_res = SandboxRunner::execute(
                &self.workspace_dir,
                &check.cmd,
                &arg_refs,
                &self.sandbox_mode,
                &self.limits,
            )
            .await?;

            let error_summary = if raw_res.status != CheckStatus::Passed {
                Some(Self::extract_actionable_error(
                    &raw_res.stderr,
                    &raw_res.stdout,
                ))
            } else {
                None
            };

            if check.is_critical && raw_res.status != CheckStatus::Passed {
                critical_failed = true;
            }

            results.push(CheckResult {
                stage: check.stage,
                name: check.name,
                command: format!("{} {}", check.cmd, check.args.join(" ")),
                status: raw_res.status,
                exit_code: raw_res.exit_code,
                stdout: raw_res.stdout,
                stderr: raw_res.stderr,
                duration_ms: raw_res.duration_ms,
                error_summary,
            });
        }

        let any_failed = results.iter().any(|r| {
            r.status == CheckStatus::Failed
                || r.status == CheckStatus::TimedOut
                || r.status == CheckStatus::Cancelled
        });
        let all_passed = !any_failed;

        let failure_summary = if !all_passed {
            let mut summary_lines = Vec::new();
            for r in &results {
                if r.status != CheckStatus::Passed && r.status != CheckStatus::Skipped {
                    let err = r.error_summary.as_deref().unwrap_or("Non-zero exit status");
                    summary_lines.push(format!("- {} ({}): {}", r.name, r.status, err));
                }
            }
            if summary_lines.is_empty() {
                None
            } else {
                Some(summary_lines.join("\n"))
            }
        } else {
            None
        };

        let suite_result = VerificationSuiteResult {
            passed: all_passed,
            stages_run,
            results,
            total_duration_ms: start_time.elapsed().as_millis() as u64,
            revision_hash: current_revision.clone(),
            failure_summary,
        };

        if suite_result.passed {
            self.last_verified_revision = Some(current_revision);
        } else {
            self.last_verified_revision = None;
        }

        self.last_suite_result = Some(suite_result.clone());
        Ok(suite_result)
    }

    pub async fn verify_all(&mut self) -> Result<VerificationSuiteResult, ConetsError> {
        self.verify_stage_filter(None).await
    }

    pub fn extract_actionable_error(stderr: &str, stdout: &str) -> String {
        let text = if !stderr.trim().is_empty() {
            stderr
        } else {
            stdout
        };

        let mut lines = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            // Prioritize diagnostic lines
            if trimmed.starts_with("error")
                || trimmed.starts_with("-->")
                || trimmed.contains("FAILED")
                || trimmed.contains("assertion failed")
                || trimmed.starts_with("FAIL")
                || lines.len() < 10
            {
                lines.push(trimmed);
            }
            if lines.len() >= 12 {
                break;
            }
        }

        if lines.is_empty() {
            "Unknown verification failure".to_string()
        } else {
            lines.join("\n")
        }
    }

    pub fn format_agent_feedback(suite: &VerificationSuiteResult) -> String {
        if suite.passed {
            return format!(
                "[Verification Passed] All checks passed successfully (duration: {}ms, revision: {}).",
                suite.total_duration_ms,
                &suite.revision_hash[..suite.revision_hash.len().min(8)]
            );
        }

        let mut out = String::new();
        out.push_str("[Verification Failed]\n");
        for r in &suite.results {
            match r.status {
                CheckStatus::Passed => {
                    out.push_str(&format!(
                        "- {} ({}): PASSED ({}ms)\n",
                        r.stage, r.name, r.duration_ms
                    ));
                }
                CheckStatus::Failed => {
                    out.push_str(&format!(
                        "- {} ({}): FAILED (exit code: {:?}, {}ms)\n",
                        r.stage, r.name, r.exit_code, r.duration_ms
                    ));
                    if let Some(summary) = &r.error_summary {
                        for line in summary.lines() {
                            out.push_str(&format!("    {}\n", line));
                        }
                    }
                }
                CheckStatus::TimedOut => {
                    out.push_str(&format!("- {} ({}): TIMED_OUT\n", r.stage, r.name));
                }
                CheckStatus::Skipped => {
                    out.push_str(&format!(
                        "- {} ({}): SKIPPED (due to previous failure)\n",
                        r.stage, r.name
                    ));
                }
                CheckStatus::Unavailable => {
                    out.push_str(&format!(
                        "- {} ({}): UNAVAILABLE (tool not installed)\n",
                        r.stage, r.name
                    ));
                }
                CheckStatus::Cancelled => {
                    out.push_str(&format!("- {} ({}): CANCELLED\n", r.stage, r.name));
                }
            }
        }

        out.push_str("\nPlease address the errors above before completing the task.");
        out
    }
}

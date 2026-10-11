use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStage {
    Format,
    Compile,
    Lint,
    Test,
    Custom,
}

impl std::fmt::Display for CheckStage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckStage::Format => write!(f, "Format"),
            CheckStage::Compile => write!(f, "Compile"),
            CheckStage::Lint => write!(f, "Lint"),
            CheckStage::Test => write!(f, "Test"),
            CheckStage::Custom => write!(f, "Custom"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Passed,
    Failed,
    Skipped,
    TimedOut,
    Cancelled,
    Unavailable,
}

impl std::fmt::Display for CheckStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CheckStatus::Passed => write!(f, "PASSED"),
            CheckStatus::Failed => write!(f, "FAILED"),
            CheckStatus::Skipped => write!(f, "SKIPPED"),
            CheckStatus::TimedOut => write!(f, "TIMED_OUT"),
            CheckStatus::Cancelled => write!(f, "CANCELLED"),
            CheckStatus::Unavailable => write!(f, "UNAVAILABLE"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    #[default]
    RestrictedSubprocess,
    Container,
    Host,
}

impl SandboxMode {
    pub fn parse_str(s: &str) -> Self {
        match s.to_lowercase().trim() {
            "container" | "podman" | "docker" => SandboxMode::Container,
            "host" => SandboxMode::Host,
            _ => SandboxMode::RestrictedSubprocess,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationLimits {
    pub max_repair_rounds: usize,
    pub command_timeout_secs: u64,
    pub total_timeout_secs: u64,
    pub max_output_bytes: usize,
    pub network_enabled: bool,
}

impl Default for VerificationLimits {
    fn default() -> Self {
        Self {
            max_repair_rounds: 3,
            command_timeout_secs: 60,
            total_timeout_secs: 180,
            max_output_bytes: 10000,
            network_enabled: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckResult {
    pub stage: CheckStage,
    pub name: String,
    pub command: String,
    pub status: CheckStatus,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub error_summary: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerificationSuiteResult {
    pub passed: bool,
    pub stages_run: Vec<CheckStage>,
    pub results: Vec<CheckResult>,
    pub total_duration_ms: u64,
    pub revision_hash: String,
    pub failure_summary: Option<String>,
}

impl VerificationSuiteResult {
    pub fn is_success(&self) -> bool {
        self.passed
    }

    pub fn failed_checks(&self) -> Vec<&CheckResult> {
        self.results
            .iter()
            .filter(|r| r.status == CheckStatus::Failed || r.status == CheckStatus::TimedOut)
            .collect()
    }
}

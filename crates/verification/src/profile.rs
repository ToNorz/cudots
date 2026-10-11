use crate::sandbox::SandboxRunner;
use crate::types::CheckStage;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct CommandSpec {
    pub stage: CheckStage,
    pub name: String,
    pub cmd: String,
    pub args: Vec<String>,
    pub is_critical: bool,
}

#[derive(Debug, Clone)]
pub struct ProjectProfile {
    pub project_type: String,
    pub checks: Vec<CommandSpec>,
}

impl ProjectProfile {
    pub fn detect(workspace_dir: &Path) -> Self {
        // 1. Rust workspace
        if workspace_dir.join("Cargo.toml").exists() {
            return Self::rust_profile(workspace_dir);
        }

        // 2. Node / TypeScript workspace
        if workspace_dir.join("package.json").exists() {
            return Self::node_profile(workspace_dir);
        }

        // 3. Python workspace
        if workspace_dir.join("pyproject.toml").exists()
            || workspace_dir.join("requirements.txt").exists()
            || workspace_dir.join("setup.py").exists()
        {
            return Self::python_profile(workspace_dir);
        }

        // 4. Go workspace
        if workspace_dir.join("go.mod").exists() {
            return Self::go_profile(workspace_dir);
        }

        // Fallback generic
        Self {
            project_type: "generic".to_string(),
            checks: Vec::new(),
        }
    }

    fn rust_profile(workspace_dir: &Path) -> Self {
        let is_cargo_avail = SandboxRunner::is_executable_available("cargo");
        let mut checks = Vec::new();

        if is_cargo_avail {
            // Stage 1: Format check
            checks.push(CommandSpec {
                stage: CheckStage::Format,
                name: "cargo fmt".to_string(),
                cmd: "cargo".to_string(),
                args: vec![
                    "fmt".to_string(),
                    "--all".to_string(),
                    "--".to_string(),
                    "--check".to_string(),
                ],
                is_critical: false,
            });

            // Stage 2: Compilation / Typecheck
            let has_targets = workspace_dir.join("Cargo.lock").exists()
                || workspace_dir.join("Cargo.toml").exists();
            let check_args = if has_targets {
                vec![
                    "check".to_string(),
                    "--workspace".to_string(),
                    "--all-targets".to_string(),
                ]
            } else {
                vec!["check".to_string()]
            };

            checks.push(CommandSpec {
                stage: CheckStage::Compile,
                name: "cargo check".to_string(),
                cmd: "cargo".to_string(),
                args: check_args,
                is_critical: true,
            });

            // Stage 3: Linting
            checks.push(CommandSpec {
                stage: CheckStage::Lint,
                name: "cargo clippy".to_string(),
                cmd: "cargo".to_string(),
                args: vec![
                    "clippy".to_string(),
                    "--workspace".to_string(),
                    "--all-targets".to_string(),
                ],
                is_critical: false,
            });

            // Stage 4: Testing
            checks.push(CommandSpec {
                stage: CheckStage::Test,
                name: "cargo test".to_string(),
                cmd: "cargo".to_string(),
                args: vec!["test".to_string(), "--workspace".to_string()],
                is_critical: false,
            });
        } else {
            // Record unavailable check
            checks.push(CommandSpec {
                stage: CheckStage::Compile,
                name: "cargo check (cargo unavailable)".to_string(),
                cmd: "cargo".to_string(),
                args: vec!["check".to_string()],
                is_critical: true,
            });
        }

        Self {
            project_type: "rust".to_string(),
            checks,
        }
    }

    fn node_profile(workspace_dir: &Path) -> Self {
        let mut checks = Vec::new();
        let npm_avail = SandboxRunner::is_executable_available("npm");

        if npm_avail {
            let pkg_json_path = workspace_dir.join("package.json");
            let has_test_script = if let Ok(content) = std::fs::read_to_string(&pkg_json_path) {
                content.contains("\"test\"")
            } else {
                false
            };

            if workspace_dir.join("tsconfig.json").exists()
                && SandboxRunner::is_executable_available("npx")
            {
                checks.push(CommandSpec {
                    stage: CheckStage::Compile,
                    name: "tsc typecheck".to_string(),
                    cmd: "npx".to_string(),
                    args: vec!["tsc".to_string(), "--noEmit".to_string()],
                    is_critical: true,
                });
            }

            if has_test_script {
                checks.push(CommandSpec {
                    stage: CheckStage::Test,
                    name: "npm test".to_string(),
                    cmd: "npm".to_string(),
                    args: vec!["test".to_string(), "--".to_string(), "--bail".to_string()],
                    is_critical: false,
                });
            }
        }

        Self {
            project_type: "node".to_string(),
            checks,
        }
    }

    fn python_profile(_workspace_dir: &Path) -> Self {
        let mut checks = Vec::new();

        if SandboxRunner::is_executable_available("pytest") {
            checks.push(CommandSpec {
                stage: CheckStage::Test,
                name: "pytest".to_string(),
                cmd: "pytest".to_string(),
                args: vec!["-q".to_string()],
                is_critical: false,
            });
        } else if SandboxRunner::is_executable_available("python3") {
            checks.push(CommandSpec {
                stage: CheckStage::Test,
                name: "python -m unittest".to_string(),
                cmd: "python3".to_string(),
                args: vec![
                    "-m".to_string(),
                    "unittest".to_string(),
                    "discover".to_string(),
                ],
                is_critical: false,
            });
        }

        Self {
            project_type: "python".to_string(),
            checks,
        }
    }

    fn go_profile(_workspace_dir: &Path) -> Self {
        let mut checks = Vec::new();

        if SandboxRunner::is_executable_available("go") {
            checks.push(CommandSpec {
                stage: CheckStage::Compile,
                name: "go vet".to_string(),
                cmd: "go".to_string(),
                args: vec!["vet".to_string(), "./...".to_string()],
                is_critical: true,
            });
            checks.push(CommandSpec {
                stage: CheckStage::Test,
                name: "go test".to_string(),
                cmd: "go".to_string(),
                args: vec!["test".to_string(), "./...".to_string()],
                is_critical: false,
            });
        }

        Self {
            project_type: "go".to_string(),
            checks,
        }
    }
}

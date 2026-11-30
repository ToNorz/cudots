pub mod command_policy;

use cudots_core::errors::CudotsError;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionLevel {
    ReadOnly,
    WorkspaceWrite,
    FullAutonomy,
}

pub struct WorkspaceGuard {
    workspace_root: PathBuf,
    permission_level: PermissionLevel,
}

impl WorkspaceGuard {
    pub fn new<P: AsRef<Path>>(
        workspace_root: P,
        permission_level: PermissionLevel,
    ) -> Result<Self, CudotsError> {
        let canonical_root = fs::canonicalize(&workspace_root).unwrap_or_else(|_| {
            let p = workspace_root.as_ref();
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(p)
            }
        });

        Ok(Self {
            workspace_root: canonical_root,
            permission_level,
        })
    }

    pub fn workspace_root(&self) -> &Path {
        &self.workspace_root
    }

    pub fn permission_level(&self) -> PermissionLevel {
        self.permission_level
    }

    pub fn validate_path<P: AsRef<Path>>(&self, target_path: P) -> Result<PathBuf, CudotsError> {
        let target = target_path.as_ref();

        // 1. Detect path traversal components
        for comp in target.components() {
            if comp == Component::ParentDir {
                return Err(CudotsError::ToolError(format!(
                    "Security violation: path traversal ('..') is strictly prohibited: {}",
                    target.display()
                )));
            }
        }

        // 2. Resolve target against workspace_root
        let resolved = if target.is_absolute() {
            target.to_path_buf()
        } else {
            self.workspace_root.join(target)
        };

        // 3. If file exists, check canonical path
        if resolved.exists() {
            let canonical = fs::canonicalize(&resolved).map_err(|e| {
                CudotsError::ToolError(format!(
                    "Failed to canonicalize path {}: {}",
                    resolved.display(),
                    e
                ))
            })?;

            if !canonical.starts_with(&self.workspace_root) {
                return Err(CudotsError::ToolError(format!(
                    "Security violation: resolved path {} escapes workspace boundary {}",
                    canonical.display(),
                    self.workspace_root.display()
                )));
            }

            Ok(canonical)
        } else {
            // For new files, check canonicalization of the parent directory
            if let Some(parent) = resolved.parent() {
                if parent.exists() {
                    let canonical_parent = fs::canonicalize(parent).map_err(|e| {
                        CudotsError::ToolError(format!(
                            "Failed to canonicalize parent {}: {}",
                            parent.display(),
                            e
                        ))
                    })?;
                    if !canonical_parent.starts_with(&self.workspace_root) {
                        return Err(CudotsError::ToolError(format!(
                            "Security violation: target directory {} escapes workspace boundary",
                            canonical_parent.display()
                        )));
                    }
                }
            }
            Ok(resolved)
        }
    }

    pub fn check_write_permission(&self, op_name: &str) -> Result<(), CudotsError> {
        match self.permission_level {
            PermissionLevel::ReadOnly => Err(CudotsError::ToolError(format!(
                "Permission denied: operation '{}' requires write permissions, but harness is in ReadOnly mode",
                op_name
            ))),
            PermissionLevel::WorkspaceWrite | PermissionLevel::FullAutonomy => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_traversal_detection() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap();

        let err = guard.validate_path("../outside.txt").unwrap_err();
        assert!(err.to_string().contains("Security violation"));
    }

    #[test]
    fn test_valid_workspace_path() {
        let temp_dir = tempfile::tempdir().unwrap();
        let guard = WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap();

        let valid = guard.validate_path("src/lib.rs").unwrap();
        assert!(valid.starts_with(guard.workspace_root()));
    }

    #[test]
    fn test_write_permission_check() {
        let temp_dir = tempfile::tempdir().unwrap();
        let readonly_guard =
            WorkspaceGuard::new(temp_dir.path(), PermissionLevel::ReadOnly).unwrap();
        assert!(readonly_guard.check_write_permission("edit_file").is_err());

        let write_guard =
            WorkspaceGuard::new(temp_dir.path(), PermissionLevel::WorkspaceWrite).unwrap();
        assert!(write_guard.check_write_permission("edit_file").is_ok());
    }
}

use cudots_core::errors::CudotsError;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct ToolRecord {
    pub name: String,
    pub args_hash: String,
    pub result_hash: String,
}

#[derive(Debug, Clone)]
pub struct ProgressController {
    pub max_turns: usize,
    pub max_repeated: usize,
    pub history: Vec<ToolRecord>,
}

impl ProgressController {
    pub fn new(max_turns: usize, max_repeated: usize) -> Self {
        Self {
            max_turns,
            max_repeated,
            history: Vec::new(),
        }
    }

    pub fn record(&mut self, name: &str, args: &Value, result: &Value) -> Result<(), CudotsError> {
        let record = ToolRecord {
            name: name.to_string(),
            args_hash: args.to_string(),
            result_hash: result.to_string(),
        };

        // Check for consecutive identical invocations with identical results
        let mut consecutive_count = 0;
        for prev in self.history.iter().rev() {
            if prev == &record {
                consecutive_count += 1;
            } else {
                break;
            }
        }

        if consecutive_count >= self.max_repeated.saturating_sub(1) {
            return Err(CudotsError::ToolError(format!(
                "Loop detected: tool '{}' was invoked {} consecutive times with identical arguments and returned identical results. Execution aborted to prevent unproductive looping.",
                name,
                consecutive_count + 1
            )));
        }

        self.history.push(record);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_loop_detection() {
        let mut progress = ProgressController::new(20, 3);
        let args = serde_json::json!({ "path": "test.txt" });
        let res = serde_json::json!({ "error": "not found" });

        assert!(progress.record("read_file", &args, &res).is_ok());
        assert!(progress.record("read_file", &args, &res).is_ok());

        // 3rd time must trigger loop error
        let err = progress.record("read_file", &args, &res).unwrap_err();
        assert!(err.to_string().contains("Loop detected"));
    }
}

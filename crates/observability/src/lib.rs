pub mod dev_log;

pub use dev_log::DevLogger;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UsageSummary {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub cached_tokens: u32,
    pub estimated_cost_usd: f64,
    pub total_turns: usize,
    pub tool_calls_executed: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TurnMetric {
    pub turn_index: usize,
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_tokens: u32,
    pub tool_calls: usize,
    pub duration_ms: u64,
}

pub struct TokenTracker {
    summary: UsageSummary,
    turns: Vec<TurnMetric>,
    cost_per_input_million: f64,
    cost_per_output_million: f64,
}

impl TokenTracker {
    pub fn new(cost_per_input_million: f64, cost_per_output_million: f64) -> Self {
        Self {
            summary: UsageSummary::default(),
            turns: Vec::new(),
            cost_per_input_million,
            cost_per_output_million,
        }
    }

    pub fn for_model(model: &str) -> Self {
        // Approximate standard pricing per 1M tokens (USD)
        let (input_rate, output_rate) = if model.contains("o1") {
            (15.00, 60.00)
        } else if model.contains("o3-mini") {
            (1.10, 4.40)
        } else if model.contains("gpt-4o-mini") || model.contains("flash-lite") {
            (0.15, 0.60)
        } else if model.contains("gpt-4o")
            || model.contains("sonnet")
            || model.contains("pro")
            || model.contains("large")
        {
            (2.50, 10.00)
        } else if model.contains("flash") {
            (0.15, 0.60)
        } else {
            (0.20, 0.80)
        };

        Self::new(input_rate, output_rate)
    }

    pub fn record_turn(
        &mut self,
        input_tokens: u32,
        output_tokens: u32,
        cached_tokens: u32,
        tool_calls: usize,
        duration_ms: u64,
    ) {
        self.summary.prompt_tokens += input_tokens;
        self.summary.completion_tokens += output_tokens;
        self.summary.cached_tokens += cached_tokens;
        self.summary.total_turns += 1;
        self.summary.tool_calls_executed += tool_calls;

        let turn_cost = (input_tokens as f64 / 1_000_000.0) * self.cost_per_input_million
            + (output_tokens as f64 / 1_000_000.0) * self.cost_per_output_million;
        self.summary.estimated_cost_usd += turn_cost;

        self.turns.push(TurnMetric {
            turn_index: self.summary.total_turns,
            input_tokens,
            output_tokens,
            cached_tokens,
            tool_calls,
            duration_ms,
        });
    }

    pub fn summary(&self) -> &UsageSummary {
        &self.summary
    }

    pub fn format_report(&self) -> String {
        format!(
            "Session Observability Summary:\n\
             ------------------------------\n\
             Total turns:       {}\n\
             Tools executed:    {}\n\
             Input tokens:      {}\n\
             Output tokens:     {}\n\
             Cached tokens:     {}\n\
             Total tokens:      {}\n\
             Estimated cost:    ${:.5} USD",
            self.summary.total_turns,
            self.summary.tool_calls_executed,
            self.summary.prompt_tokens,
            self.summary.completion_tokens,
            self.summary.cached_tokens,
            self.summary.prompt_tokens + self.summary.completion_tokens,
            self.summary.estimated_cost_usd
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_token_tracker_and_cost() {
        let mut tracker = TokenTracker::new(0.15, 0.60);
        tracker.record_turn(1000, 500, 0, 2, 120);
        tracker.record_turn(2000, 1000, 0, 1, 150);

        let summary = tracker.summary();
        assert_eq!(summary.total_turns, 2);
        assert_eq!(summary.tool_calls_executed, 3);
        assert_eq!(summary.prompt_tokens, 3000);
        assert_eq!(summary.completion_tokens, 1500);
        assert!(summary.estimated_cost_usd > 0.0);

        let report = tracker.format_report();
        assert!(report.contains("Session Observability Summary"));
        assert!(report.contains("Total turns:       2"));
    }

    #[test]
    fn test_dev_logger_formatting() {
        let read_args = serde_json::json!({
            "path": "src/main.rs",
            "start_line": 10,
            "end_line": 25
        });
        let summary = DevLogger::format_tool_args_summary("read_file", &read_args);
        assert_eq!(summary, "path: \"src/main.rs\", lines: 10-25");

        let cmd_args = serde_json::json!({
            "command": "cargo test"
        });
        let cmd_summary = DevLogger::format_tool_args_summary("execute_command", &cmd_args);
        assert_eq!(cmd_summary, "cmd: \"cargo test\"");

        let res = serde_json::json!({
            "bytes_written": 512
        });
        let res_summary = DevLogger::format_tool_result_summary(&res);
        assert_eq!(res_summary, "512 byte(s) written");
    }
}

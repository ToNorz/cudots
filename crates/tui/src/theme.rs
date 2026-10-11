use colored::Colorize;
use ratatui::style::{Color, Modifier, Style};

pub struct Theme;

impl Theme {
    // Ratatui Color Palette (Black & Cyan / Electric Blue)
    pub const CYAN_PRIMARY: Color = Color::Rgb(0, 229, 255);
    pub const BLUE_ACCENT: Color = Color::Rgb(59, 130, 246);
    pub const DARK_BG: Color = Color::Rgb(10, 14, 20);
    pub const PANEL_BG: Color = Color::Rgb(15, 23, 42);
    pub const BORDER_COLOR: Color = Color::Rgb(51, 65, 85);
    pub const BORDER_ACTIVE: Color = Color::Rgb(0, 229, 255);
    pub const TEXT_MAIN: Color = Color::Rgb(241, 245, 249);
    pub const TEXT_MUTED: Color = Color::Rgb(148, 163, 184);
    pub const EMERALD: Color = Color::Rgb(52, 211, 153);
    pub const AMBER_PAUSED: Color = Color::Rgb(251, 191, 36);
    pub const ROSE_ERROR: Color = Color::Rgb(244, 63, 94);

    // Style presets
    pub fn title_style() -> Style {
        Style::default()
            .fg(Self::CYAN_PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_style() -> Style {
        Style::default().fg(Self::BORDER_COLOR)
    }

    pub fn border_active_style() -> Style {
        Style::default().fg(Self::BORDER_ACTIVE)
    }

    pub fn user_header_style() -> Style {
        Style::default()
            .fg(Self::CYAN_PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn assistant_header_style() -> Style {
        Style::default()
            .fg(Self::BLUE_ACCENT)
            .add_modifier(Modifier::BOLD)
    }

    pub fn tool_style() -> Style {
        Style::default()
            .fg(Self::CYAN_PRIMARY)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn paused_style() -> Style {
        Style::default()
            .fg(Self::AMBER_PAUSED)
            .add_modifier(Modifier::BOLD)
    }

    pub fn success_style() -> Style {
        Style::default().fg(Self::EMERALD)
    }

    pub fn error_style() -> Style {
        Style::default()
            .fg(Self::ROSE_ERROR)
            .add_modifier(Modifier::BOLD)
    }

    pub fn banner(provider: &str, model: &str, total_nodes: usize, total_files: usize) -> String {
        format!(
            "{}\n{}\n  {} {}  {} {}  {} {}\n{}",
            "╭─────────────────────────────────────────────────────────────╮".cyan(),
            "│                   ⚡ CONETS AI HARNESS ⚡                   │"
                .bold()
                .cyan(),
            "Provider:".bright_white(),
            provider.bright_yellow(),
            "Model:".bright_white(),
            model.bright_green(),
            "Graph:".bright_white(),
            format!("{} nodes ({} files)", total_nodes, total_files).bright_magenta(),
            "╰─────────────────────────────────────────────────────────────╯".cyan()
        )
    }

    pub fn prompt_prefix() -> String {
        format!("{} ", "conets ❯".bold().bright_cyan())
    }

    pub fn user_badge(prompt: &str) -> String {
        format!(
            "\n{} {}\n",
            "◆ You:".bold().bright_white(),
            prompt.bright_white()
        )
    }

    pub fn assistant_header() -> String {
        format!("{} ", "◇ Conets:".bold().bright_green())
    }

    pub fn tool_call_badge(tool_name: &str, args_summary: &str) -> String {
        format!(
            "  {} {} {}",
            "↳".bright_yellow(),
            tool_name.bold().bright_yellow(),
            args_summary.dimmed()
        )
    }

    pub fn stats_badge(tokens: u32, cost_usd: f64, duration_ms: u64) -> String {
        format!(
            "  {} {} tokens  {} ${:.5} USD  {} {:.2}s",
            "•".dimmed(),
            tokens.to_string().bright_blue(),
            "•".dimmed(),
            cost_usd.to_string().bright_green(),
            "•".dimmed(),
            (duration_ms as f64 / 1000.0).to_string().bright_white()
        )
    }

    pub fn slash_command_help() -> String {
        format!(
            "{}\n\
             {}                     Show this help reference\n\
             {}          Show codebase graph overview & stats\n\
             {} <target>    Analyze change impact for symbol or file\n\
             {}  <symbol>    Find functions/methods calling symbol\n\
             {}  <symbol>    Find symbols called by target\n\
             {}                    Force re-index current workspace\n\
             {} <model>          Switch active AI model\n\
             {} <name>        Switch active provider (gemini, openrouter, mistral)\n\
             {}            Display session token consumption and USD cost\n\
             {}                    Toggle pause/resume agent execution\n\
             {}                    Launch full-screen Ratatui graph dashboard\n\
             {}                    Clear terminal screen\n\
             {}               Exit Conets REPL\n\
             {}",
            "╭── Available Slash Commands ─────────────────────────────────╮".cyan(),
            "  /help".bold().bright_yellow(),
            "  /graph".bold().bright_yellow(),
            "  /impact".bold().bright_yellow(),
            "  /callers".bold().bright_yellow(),
            "  /callees".bold().bright_yellow(),
            "  /index".bold().bright_yellow(),
            "  /model".bold().bright_yellow(),
            "  /provider".bold().bright_yellow(),
            "  /stats".bold().bright_yellow(),
            "  /pause, /resume".bold().bright_yellow(),
            "  /dashboard".bold().bright_yellow(),
            "  /clear".bold().bright_yellow(),
            "  /exit, /quit".bold().bright_yellow(),
            "╰─────────────────────────────────────────────────────────────╯".cyan()
        )
    }
}

use colored::Colorize;
use ratatui::style::{Color, Modifier, Style};

pub struct Theme;

impl Theme {
    // -- deep purple palette -------------------------------------------------
    pub const PRIMARY: Color = Color::Rgb(187, 134, 252); // light purple accent
    pub const PRIMARY_DARK: Color = Color::Rgb(124, 77, 255); // deep purple
    pub const PRIMARY_DARKER: Color = Color::Rgb(98, 0, 234); // darker purple
    pub const PRIMARY_LIGHT: Color = Color::Rgb(209, 196, 233); // very light purple
    pub const PRIMARY_MUTED: Color = Color::Rgb(149, 117, 205); // muted purple

    // -- backgrounds (pure black base) ---------------------------------------
    pub const DARK_BG: Color = Color::Rgb(0, 0, 0); // pure black
    pub const PANEL_BG: Color = Color::Rgb(10, 8, 18); // near-black with purple tint
    pub const SURFACE: Color = Color::Rgb(18, 14, 30); // elevated surface
    pub const HOVER_BG: Color = Color::Rgb(28, 22, 46); // hover / highlight bg
    pub const INPUT_BG: Color = Color::Rgb(8, 6, 16); // input field background

    // -- text ----------------------------------------------------------------
    pub const TEXT_MAIN: Color = Color::Rgb(232, 224, 240); // main text (slight purple tint)
    pub const TEXT_MUTED: Color = Color::Rgb(139, 127, 168); // muted text
    pub const TEXT_DIM: Color = Color::Rgb(92, 84, 120); // dim text
    pub const TEXT_BRIGHT: Color = Color::Rgb(243, 238, 255); // bright text

    // -- semantic colors -----------------------------------------------------
    pub const SUCCESS: Color = Color::Rgb(105, 240, 174); // emerald green
    pub const ERROR: Color = Color::Rgb(255, 82, 82); // rose red
    pub const WARNING: Color = Color::Rgb(255, 215, 64); // amber
    pub const INFO: Color = Color::Rgb(130, 177, 255); // soft blue

    // -- borders -------------------------------------------------------------
    pub const BORDER: Color = Color::Rgb(45, 38, 64); // dark purple border
    pub const BORDER_COLOR: Color = Color::Rgb(45, 38, 64); // alias for backward compat
    pub const BORDER_ACTIVE: Color = Color::Rgb(187, 134, 252); // focused border
    pub const BORDER_MUTED: Color = Color::Rgb(30, 24, 51); // very subtle border

    // -- diff ----------------------------------------------------------------
    pub const DIFF_ADD: Color = Color::Rgb(105, 240, 174); // green
    pub const DIFF_REMOVE: Color = Color::Rgb(255, 82, 82); // red
    pub const DIFF_HUNK: Color = Color::Rgb(124, 77, 255); // purple hunk header

    // -- backward compatibility aliases --------------------------------------
    pub const CYAN_PRIMARY: Color = Self::PRIMARY;
    pub const BLUE_ACCENT: Color = Self::PRIMARY_DARK;
    pub const EMERALD: Color = Self::SUCCESS;
    pub const AMBER_PAUSED: Color = Self::WARNING;
    pub const ROSE_ERROR: Color = Self::ERROR;

    // -- ratatui styles ------------------------------------------------------
    pub fn title_style() -> Style {
        Style::default()
            .fg(Self::PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_style() -> Style {
        Style::default().fg(Self::BORDER)
    }

    pub fn border_active_style() -> Style {
        Style::default().fg(Self::BORDER_ACTIVE)
    }

    pub fn user_header_style() -> Style {
        Style::default()
            .fg(Color::Rgb(0, 0, 0))
            .bg(Self::PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn assistant_header_style() -> Style {
        Style::default()
            .fg(Color::Rgb(0, 0, 0))
            .bg(Self::PRIMARY_DARK)
            .add_modifier(Modifier::BOLD)
    }

    pub fn tool_style() -> Style {
        Style::default()
            .fg(Self::PRIMARY_MUTED)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn paused_style() -> Style {
        Style::default()
            .fg(Color::Rgb(0, 0, 0))
            .bg(Self::WARNING)
            .add_modifier(Modifier::BOLD)
    }

    pub fn success_style() -> Style {
        Style::default().fg(Self::SUCCESS)
    }

    pub fn error_style() -> Style {
        Style::default()
            .fg(Self::ERROR)
            .add_modifier(Modifier::BOLD)
    }

    // -- ANSI / colored helpers (non-ratatui contexts) -----------------------
    pub fn banner() -> String {
        format!(
            "\n{}\n{}\n",
            "  CUNETS".truecolor(187, 134, 252).bold(),
            "  AI coding harness with codebase graph".truecolor(139, 127, 168)
        )
    }

    pub fn prompt_prefix() -> String {
        ">".truecolor(187, 134, 252).bold().to_string()
    }

    pub fn user_badge() -> String {
        format!(
            "{}",
            " YOU "
                .on_truecolor(187, 134, 252)
                .truecolor(0, 0, 0)
                .bold()
        )
    }

    pub fn assistant_header() -> String {
        format!(
            "{}",
            " CUNETS "
                .on_truecolor(124, 77, 255)
                .truecolor(0, 0, 0)
                .bold()
        )
    }

    pub fn tool_call_badge(name: &str) -> String {
        format!("  [tool] {}", name.truecolor(149, 117, 205).italic())
    }

    pub fn stats_badge(input_tokens: u64, output_tokens: u64, cost: f64) -> String {
        format!(
            "  {} in {} out  ${:.4}",
            input_tokens.to_string().truecolor(139, 127, 168),
            output_tokens.to_string().truecolor(139, 127, 168),
            cost
        )
    }

    pub fn slash_command_help() -> &'static str {
        "\
Available commands:
  /help           Show available commands
  /git            Git operations (/git status, /git commit <msg>, /git log, /git diff)
  /run <cmd>      Run raw terminal command in workspace
  /graph          Show codebase graph metrics
  /dashboard      Open full-screen graph explorer
  /index          Re-index workspace
  /model <m>      Switch active AI model (/model <name> or open dropdown)
  /provider <p>   Switch provider (gemini, openrouter, mistral)
  /agent          View or configure active agent provider and model
  /stats          Show session tokens and estimated cost
  /cost           Detailed token and cost metrics
  /pause          Pause agent (queue incoming prompts)
  /resume         Resume agent and process queue
  /queue          List pending queued prompts
  /clear-queue    Clear all queued prompts
  /clear          Clear conversation viewport
  /exit           Exit Cunets"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_no_emojis_in_theme() {
        let texts = [
            Theme::banner(),
            Theme::prompt_prefix(),
            Theme::user_badge(),
            Theme::assistant_header(),
            Theme::tool_call_badge("test_tool"),
            Theme::stats_badge(100, 200, 0.05),
            Theme::slash_command_help().to_string(),
        ];

        for text in &texts {
            for ch in text.chars() {
                let code = ch as u32;
                let is_emoji = (0x1F300..=0x1F9FF).contains(&code)
                    || (0x2600..=0x26FF).contains(&code)
                    || (0x2700..=0x27BF).contains(&code);
                assert!(
                    !is_emoji,
                    "Found emoji character: '{}' ({:#X}) in text: {}",
                    ch, code, text
                );
            }
        }
    }
}

use colored::Colorize;
use ratatui::style::{Color, Modifier, Style};

pub struct Theme;

impl Theme {
    // -- deep purple palette (reserved for agent responses & agent accents) --
    pub const PRIMARY: Color = Color::Rgb(155, 105, 245); // deep purple bright accent
    pub const PRIMARY_DARK: Color = Color::Rgb(124, 77, 255); // signature deep purple
    pub const PRIMARY_DARKER: Color = Color::Rgb(98, 0, 234); // deep purple dark
    pub const PRIMARY_LIGHT: Color = Color::Rgb(190, 155, 255); // light purple highlight
    pub const PRIMARY_MUTED: Color = Color::Rgb(135, 95, 215); // medium deep purple

    // -- backgrounds (default terminal color or black, no tinted backgrounds) -
    pub const DARK_BG: Color = Color::Reset; // matches default terminal color or black
    pub const PANEL_BG: Color = Color::Reset; // matches default terminal color
    pub const SURFACE: Color = Color::Reset; // matches default terminal color
    pub const HOVER_BG: Color = Color::Rgb(36, 24, 56); // subtle row selection highlight
    pub const INPUT_BG: Color = Color::Reset; // matches default terminal color

    // -- text (clean white & neutral tones for user chat, system, and logs) ---
    pub const TEXT_MAIN: Color = Color::Rgb(255, 255, 255); // clean white
    pub const TEXT_MUTED: Color = Color::Rgb(180, 180, 190); // soft white / light gray
    pub const TEXT_DIM: Color = Color::Rgb(115, 115, 125); // dim neutral gray
    pub const TEXT_BRIGHT: Color = Color::Rgb(255, 255, 255); // crisp pure white

    // -- semantic colors -----------------------------------------------------
    pub const SUCCESS: Color = Color::Rgb(105, 240, 174); // emerald green
    pub const ERROR: Color = Color::Rgb(255, 82, 82); // rose red
    pub const WARNING: Color = Color::Rgb(255, 215, 64); // amber
    pub const INFO: Color = Color::Rgb(130, 177, 255); // soft blue

    // -- borders -------------------------------------------------------------
    pub const BORDER: Color = Color::Rgb(55, 55, 65); // clean neutral border
    pub const BORDER_COLOR: Color = Color::Rgb(55, 55, 65); // alias for backward compat
    pub const BORDER_ACTIVE: Color = Color::Rgb(124, 77, 255); // deep purple active focus border
    pub const BORDER_MUTED: Color = Color::Rgb(42, 42, 50); // subtle border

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
            .fg(Color::Rgb(255, 255, 255))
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
            .fg(Color::Rgb(255, 255, 255))
            .add_modifier(Modifier::BOLD)
    }

    pub fn assistant_header_style() -> Style {
        Style::default()
            .fg(Self::PRIMARY_DARK)
            .add_modifier(Modifier::BOLD)
    }

    pub fn tool_style() -> Style {
        Style::default()
            .fg(Self::TEXT_DIM)
            .add_modifier(Modifier::ITALIC)
    }

    pub fn paused_style() -> Style {
        Style::default()
            .fg(Self::WARNING)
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
            "  CUNETS".truecolor(124, 77, 255).bold(),
            "  AI coding harness with codebase graph".truecolor(180, 180, 190)
        )
    }

    pub fn prompt_prefix() -> String {
        ">".truecolor(255, 255, 255).bold().to_string()
    }

    pub fn user_badge() -> String {
        format!("{}", " YOU ".truecolor(255, 255, 255).bold())
    }

    pub fn assistant_header() -> String {
        format!("{}", " CUNETS ".truecolor(124, 77, 255).bold())
    }

    pub fn tool_call_badge(name: &str) -> String {
        format!("  [tool] {}", name.truecolor(115, 115, 125).italic())
    }

    pub fn stats_badge(input_tokens: u64, output_tokens: u64, cost: f64) -> String {
        format!(
            "  {} in {} out  ${:.4}",
            input_tokens.to_string().truecolor(255, 255, 255),
            output_tokens.to_string().truecolor(255, 255, 255),
            cost
        )
    }

    pub fn slash_command_help() -> &'static str {
        "\
Available commands:
  /help           Show available commands
  /login          Sign in to account (ChatGPT/OpenAI, Google) without an API key
  /key <p> <k>    Set or update provider API key manually (/key [provider] [key])
  /git            Git operations (/git status, /git commit <msg>, /git log, /git diff)
  /run <cmd>      Run raw terminal command in workspace
  /graph          Show codebase graph metrics
  /dashboard      Open full-screen graph explorer
  /index          Re-index workspace
  /model <m>      Switch active AI model (/model <name> or open dropdown)
  /provider <p>   Switch provider (openai, gemini, openrouter, mistral)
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

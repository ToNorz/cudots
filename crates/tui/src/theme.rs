use colored::Colorize;
use ratatui::style::{Color, Modifier, Style};
use std::sync::RwLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeId {
    Night,
    Day,
    Taffy,
}

impl ThemeId {
    pub fn all() -> &'static [ThemeId] {
        &[ThemeId::Night, ThemeId::Day, ThemeId::Taffy]
    }

    pub fn slug(self) -> &'static str {
        match self {
            ThemeId::Night => "night",
            ThemeId::Day => "day",
            ThemeId::Taffy => "taffy",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            ThemeId::Night => "Night",
            ThemeId::Day => "Day",
            ThemeId::Taffy => "Taffy",
        }
    }

    pub fn parse(input: &str) -> Option<Self> {
        let normalized = input.trim().to_lowercase().replace([' ', '_'], "-");
        let normalized = normalized.trim_matches('-');
        match normalized {
            "night" | "dark" | "white-smoke" | "whitesmoke" | "smoke" | "white" => {
                Some(ThemeId::Night)
            }
            "day" | "light" => Some(ThemeId::Day),
            "taffy" | "taffy-pink" | "pink" => Some(ThemeId::Taffy),
            _ => None,
        }
    }

    /// Missing or unknown saved values resolve to Night.
    pub fn from_saved(value: Option<&str>) -> Self {
        value.and_then(Self::parse).unwrap_or(ThemeId::Night)
    }
}

#[derive(Clone, Copy)]
struct Accent {
    primary: Color,
    primary_dark: Color,
    primary_darker: Color,
    primary_light: Color,
    primary_muted: Color,
    hover_bg: Color,
    border_active: Color,
    diff_hunk: Color,
    signature: (u8, u8, u8),
}

const NIGHT: Accent = Accent {
    primary: Color::Rgb(225, 225, 225),
    primary_dark: Color::Rgb(200, 200, 200),
    primary_darker: Color::Rgb(168, 168, 168),
    primary_light: Color::Rgb(245, 245, 245),
    primary_muted: Color::Rgb(200, 200, 200),
    hover_bg: Color::Rgb(36, 36, 36),
    border_active: Color::Rgb(225, 225, 225),
    diff_hunk: Color::Rgb(200, 200, 200),
    signature: (225, 225, 225),
};

const DAY: Accent = Accent {
    primary: Color::Rgb(38, 38, 38),
    primary_dark: Color::Rgb(68, 68, 68),
    primary_darker: Color::Rgb(98, 98, 98),
    primary_light: Color::Rgb(38, 38, 38),
    primary_muted: Color::Rgb(98, 98, 98),
    hover_bg: Color::Rgb(222, 222, 222),
    border_active: Color::Rgb(38, 38, 38),
    diff_hunk: Color::Rgb(68, 68, 68),
    signature: (38, 38, 38),
};

const TAFFY: Accent = Accent {
    primary: Color::Rgb(245, 105, 163),
    primary_dark: Color::Rgb(255, 77, 151),
    primary_darker: Color::Rgb(234, 0, 98),
    primary_light: Color::Rgb(255, 155, 197),
    primary_muted: Color::Rgb(215, 95, 145),
    hover_bg: Color::Rgb(36, 36, 36),
    border_active: Color::Rgb(255, 77, 151),
    diff_hunk: Color::Rgb(255, 77, 151),
    signature: (255, 77, 151),
};

static ACTIVE: RwLock<ThemeId> = RwLock::new(ThemeId::Night);

pub struct Theme;

impl Theme {
    pub fn current() -> ThemeId {
        *ACTIVE.read().unwrap_or_else(|err| err.into_inner())
    }

    pub fn activate(id: ThemeId) {
        *ACTIVE.write().unwrap_or_else(|err| err.into_inner()) = id;
    }

    fn accent_for(id: ThemeId) -> Accent {
        match id {
            ThemeId::Night => NIGHT,
            ThemeId::Day => DAY,
            ThemeId::Taffy => TAFFY,
        }
    }

    fn accent() -> Accent {
        Self::accent_for(Self::current())
    }

    pub fn preview_primary(id: ThemeId) -> Color {
        Self::accent_for(id).primary
    }

    pub fn primary() -> Color {
        Self::accent().primary
    }

    pub fn primary_dark() -> Color {
        Self::accent().primary_dark
    }

    pub fn primary_darker() -> Color {
        Self::accent().primary_darker
    }

    pub fn primary_light() -> Color {
        Self::accent().primary_light
    }

    pub fn primary_muted() -> Color {
        Self::accent().primary_muted
    }

    pub fn hover_bg() -> Color {
        Self::accent().hover_bg
    }

    pub fn border_active() -> Color {
        Self::accent().border_active
    }

    pub fn diff_hunk() -> Color {
        Self::accent().diff_hunk
    }

    pub fn cyan_primary() -> Color {
        Self::primary()
    }

    pub fn blue_accent() -> Color {
        Self::primary_dark()
    }

    fn signature_rgb() -> (u8, u8, u8) {
        Self::accent().signature
    }

    fn night_canvas() -> bool {
        !matches!(Self::current(), ThemeId::Day)
    }

    pub fn dark_bg() -> Color {
        if Self::night_canvas() {
            Color::Rgb(20, 20, 20)
        } else {
            Color::Rgb(238, 238, 238)
        }
    }

    pub fn panel_bg() -> Color {
        if Self::night_canvas() {
            Color::Rgb(12, 12, 12)
        } else {
            Color::Rgb(240, 240, 240)
        }
    }

    pub fn surface() -> Color {
        if Self::night_canvas() {
            Color::Rgb(17, 17, 17)
        } else {
            Color::Rgb(234, 234, 234)
        }
    }

    pub fn input_bg() -> Color {
        if Self::night_canvas() {
            Color::Rgb(12, 12, 12)
        } else {
            Color::Rgb(245, 245, 245)
        }
    }

    pub fn text_main() -> Color {
        if Self::night_canvas() {
            Color::Rgb(200, 200, 200)
        } else {
            Color::Rgb(68, 68, 68)
        }
    }

    pub fn text_muted() -> Color {
        if Self::night_canvas() {
            Color::Rgb(120, 120, 120)
        } else {
            Color::Rgb(98, 98, 98)
        }
    }

    pub fn text_dim() -> Color {
        if Self::night_canvas() {
            Color::Rgb(108, 108, 108)
        } else {
            Color::Rgb(118, 118, 118)
        }
    }

    pub fn text_bright() -> Color {
        if Self::night_canvas() {
            Color::Rgb(225, 225, 225)
        } else {
            Color::Rgb(38, 38, 38)
        }
    }

    pub fn success() -> Color {
        if Self::night_canvas() {
            Color::Rgb(158, 206, 106)
        } else {
            Color::Rgb(55, 142, 35)
        }
    }

    pub fn error() -> Color {
        if Self::night_canvas() {
            Color::Rgb(247, 118, 142)
        } else {
            Color::Rgb(205, 48, 72)
        }
    }

    pub fn warning() -> Color {
        if Self::night_canvas() {
            Color::Rgb(224, 175, 104)
        } else {
            Color::Rgb(162, 118, 18)
        }
    }

    pub fn info() -> Color {
        if Self::night_canvas() {
            Color::Rgb(122, 162, 247)
        } else {
            Color::Rgb(47, 100, 210)
        }
    }

    pub fn border() -> Color {
        if Self::night_canvas() {
            Color::Rgb(65, 65, 65)
        } else {
            Color::Rgb(178, 178, 178)
        }
    }

    pub fn border_color() -> Color {
        Self::border()
    }

    pub fn border_muted() -> Color {
        if Self::night_canvas() {
            Color::Rgb(42, 42, 42)
        } else {
            Color::Rgb(208, 208, 208)
        }
    }

    pub fn diff_add() -> Color {
        Self::success()
    }

    pub fn diff_remove() -> Color {
        Self::error()
    }

    pub fn emerald() -> Color {
        Self::success()
    }

    pub fn amber_paused() -> Color {
        Self::warning()
    }

    pub fn rose_error() -> Color {
        Self::error()
    }

    // -- ratatui styles ------------------------------------------------------
    pub fn title_style() -> Style {
        Style::default()
            .fg(Self::text_bright())
            .add_modifier(Modifier::BOLD)
    }

    pub fn border_style() -> Style {
        Style::default().fg(Self::border())
    }

    pub fn border_active_style() -> Style {
        Style::default().fg(Self::border_active())
    }

    pub fn user_header_style() -> Style {
        Style::default()
            .fg(Self::text_bright())
            .add_modifier(Modifier::BOLD)
    }

    pub fn assistant_header_style() -> Style {
        Style::default()
            .fg(Self::primary_dark())
            .add_modifier(Modifier::BOLD)
    }

    pub fn tool_style() -> Style {
        Style::default()
            .fg(Self::text_dim())
            .add_modifier(Modifier::ITALIC)
    }

    pub fn paused_style() -> Style {
        Style::default()
            .fg(Self::warning())
            .add_modifier(Modifier::BOLD)
    }

    pub fn success_style() -> Style {
        Style::default().fg(Self::success())
    }

    pub fn error_style() -> Style {
        Style::default()
            .fg(Self::error())
            .add_modifier(Modifier::BOLD)
    }

    // -- ANSI / colored helpers (non-ratatui contexts) -----------------------
    pub fn banner() -> String {
        let (r, g, b) = Self::signature_rgb();
        format!(
            "\n{}\n{}\n",
            "  CUNETS".truecolor(r, g, b).bold(),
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
        let (r, g, b) = Self::signature_rgb();
        format!("{}", " CUNETS ".truecolor(r, g, b).bold())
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
  /login          Open a provider API key page and enter the key in the app
  /key <provider> Enter a provider API key in the masked in-app dialog
  /git            Git operations (/git status, /git commit <msg>, /git log, /git diff)
  /run <cmd>      Run raw terminal command in workspace
  /graph          Show codebase graph metrics
  /dashboard      Open full-screen graph explorer
  /index          Re-index workspace
  /themes         Pick a theme with up/down, or /themes <night|day|taffy>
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

    pub fn theme_list() -> String {
        let current = Self::current();
        let mut out = String::from("Themes:\n");
        for id in ThemeId::all() {
            let marker = if *id == current { "*" } else { " " };
            out.push_str(&format!("  {} {:<12} {}\n", marker, id.slug(), id.label()));
        }
        out.push_str("Usage: /themes <night|day|taffy>\n");
        out.push_str("Default: night\n");
        out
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
            Theme::theme_list(),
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

    #[test]
    fn default_theme_is_night_and_day_is_selectable() {
        assert_eq!(ThemeId::from_saved(None), ThemeId::Night);
        assert_eq!(ThemeId::from_saved(Some("")), ThemeId::Night);
        assert_eq!(ThemeId::from_saved(Some("nope")), ThemeId::Night);
        assert_eq!(ThemeId::parse("night"), Some(ThemeId::Night));
        assert_eq!(ThemeId::parse("day"), Some(ThemeId::Day));
        assert_eq!(ThemeId::parse("taffy"), Some(ThemeId::Taffy));
        assert!(ThemeId::all().contains(&ThemeId::Night));
        assert!(ThemeId::all().contains(&ThemeId::Day));
    }
}

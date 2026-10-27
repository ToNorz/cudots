use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use cudots_core::Config;
use ratatui::{
    backend::CrosstermBackend,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame, Terminal,
};
use std::io;
use std::time::Duration;

use crate::theme::Theme;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub provider: String,
    pub model_id: String,
    pub description: String,
    pub is_configured: bool,
}

pub fn get_available_models(config: &Config) -> Vec<ModelOption> {
    let has_key = |key: &Option<String>| key.as_deref().is_some_and(|key| !key.trim().is_empty());
    let gemini_ok = has_key(&config.gemini_api_key);
    let openai_ok = has_key(&config.openai_api_key);
    let openrouter_ok = has_key(&config.openrouter_api_key);
    let mistral_ok = has_key(&config.mistral_api_key);

    vec![
        // Google Gemini Models
        ModelOption {
            provider: "gemini".to_string(),
            model_id: "gemini-3.1-flash-lite".to_string(),
            description: "Fast, high-quota coding model (Recommended)".to_string(),
            is_configured: gemini_ok,
        },
        ModelOption {
            provider: "gemini".to_string(),
            model_id: "gemini-2.5-flash".to_string(),
            description: "Ultra-fast multimodal reasoning".to_string(),
            is_configured: gemini_ok,
        },
        ModelOption {
            provider: "gemini".to_string(),
            model_id: "gemini-2.5-pro".to_string(),
            description: "Deep reasoning and code review".to_string(),
            is_configured: gemini_ok,
        },
        // Native OpenAI / ChatGPT Models
        ModelOption {
            provider: "openai".to_string(),
            model_id: "gpt-4o".to_string(),
            description: "Flagship omni reasoning model (ChatGPT)".to_string(),
            is_configured: openai_ok,
        },
        ModelOption {
            provider: "openai".to_string(),
            model_id: "gpt-4o-mini".to_string(),
            description: "Fast, lightweight multimodal model".to_string(),
            is_configured: openai_ok,
        },
        ModelOption {
            provider: "openai".to_string(),
            model_id: "o3-mini".to_string(),
            description: "High-intelligence STEM/coding reasoning".to_string(),
            is_configured: openai_ok,
        },
        ModelOption {
            provider: "openai".to_string(),
            model_id: "o1".to_string(),
            description: "Deep reasoning flagship model".to_string(),
            is_configured: openai_ok,
        },
        ModelOption {
            provider: "openai".to_string(),
            model_id: "o1-mini".to_string(),
            description: "Fast STEM reasoning model".to_string(),
            is_configured: openai_ok,
        },
        // OpenRouter Models
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "anthropic/claude-sonnet-5.5".to_string(),
            description: "Primary coding model (Top reasoning)".to_string(),
            is_configured: openrouter_ok,
        },
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "deepseek/deepseek-chat".to_string(),
            description: "High performance coding & reasoning".to_string(),
            is_configured: openrouter_ok,
        },
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "qwen/qwen-2.5-coder-32b-instruct".to_string(),
            description: "Cost-efficient code generation".to_string(),
            is_configured: openrouter_ok,
        },
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "google/gemini-2.5-flash".to_string(),
            description: "Fast multimodal exploration via OpenRouter".to_string(),
            is_configured: openrouter_ok,
        },
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "openai/gpt-4o".to_string(),
            description: "Omni reasoning flagship model".to_string(),
            is_configured: openrouter_ok,
        },
        ModelOption {
            provider: "openrouter".to_string(),
            model_id: "openai/gpt-4o-mini".to_string(),
            description: "Fast low-cost reasoning model".to_string(),
            is_configured: openrouter_ok,
        },
        // Mistral Models
        ModelOption {
            provider: "mistral".to_string(),
            model_id: "codestral-latest".to_string(),
            description: "Purpose-built coding model, 256k context".to_string(),
            is_configured: mistral_ok,
        },
        ModelOption {
            provider: "mistral".to_string(),
            model_id: "mistral-large-latest".to_string(),
            description: "High-reasoning flagship model, 128k context".to_string(),
            is_configured: mistral_ok,
        },
        ModelOption {
            provider: "mistral".to_string(),
            model_id: "mistral-small-latest".to_string(),
            description: "Low-cost exploration, 32k context".to_string(),
            is_configured: mistral_ok,
        },
    ]
}

pub fn get_configured_models(config: &Config) -> Vec<ModelOption> {
    get_available_models(config)
        .into_iter()
        .filter(|m| m.is_configured)
        .collect()
}

pub fn select_model_dialog(config: &mut Config) -> Result<Option<ModelOption>> {
    let configured_models = get_configured_models(config);

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut selected_index: usize = 0;

    if let Some(curr_model) = &config.default_model {
        if let Some(idx) = configured_models
            .iter()
            .position(|m| m.model_id == *curr_model)
        {
            selected_index = idx;
        }
    }

    let result = run_dialog_loop(
        &mut terminal,
        config,
        &configured_models,
        &mut selected_index,
    );

    disable_raw_mode()?;
    execute!(terminal.backend_mut(), LeaveAlternateScreen)?;
    terminal.show_cursor()?;

    let chosen = result?;
    if let Some(ref model) = chosen {
        config.default_provider = Some(model.provider.clone());
        config.default_model = Some(model.model_id.clone());
        config.save()?;
    }

    Ok(chosen)
}

fn run_dialog_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &Config,
    models: &[ModelOption],
    selected_index: &mut usize,
) -> Result<Option<ModelOption>> {
    loop {
        terminal.draw(|f| {
            render_dialog_frame(f, config, models, *selected_index);
        })?;

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                    return Ok(None);
                }
                match key.code {
                    KeyCode::Esc | KeyCode::Char('q') => {
                        return Ok(None);
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        *selected_index = selected_index.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        if !models.is_empty() && *selected_index + 1 < models.len() {
                            *selected_index += 1;
                        }
                    }
                    KeyCode::Home => {
                        *selected_index = 0;
                    }
                    KeyCode::End => {
                        if !models.is_empty() {
                            *selected_index = models.len() - 1;
                        }
                    }
                    KeyCode::Enter => {
                        if models.is_empty() {
                            return Ok(None);
                        }
                        return Ok(Some(models[*selected_index].clone()));
                    }
                    _ => {}
                }
            }
        }
    }
}

fn render_dialog_frame(
    f: &mut Frame,
    config: &Config,
    models: &[ModelOption],
    selected_index: usize,
) {
    let area = f.area();

    // Background fill pure black
    let bg_block = Block::default().style(Style::default().bg(Theme::dark_bg()));
    f.render_widget(bg_block, area);

    // Center dialog card
    let dialog_width = 78.min(area.width.saturating_sub(4));
    let content_lines_count = if models.is_empty() {
        16
    } else {
        models.len() as u16 + 8
    };
    let dialog_height = content_lines_count.min(area.height.saturating_sub(2));

    let x = (area.width.saturating_sub(dialog_width)) / 2;
    let y = (area.height.saturating_sub(dialog_height)) / 2;
    let dialog_area = Rect::new(x, y, dialog_width, dialog_height);

    if models.is_empty() {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(Theme::warning()))
            .style(Style::default().bg(Theme::dark_bg()))
            .title(Span::styled(
                " No Configured Providers Found ",
                Style::default()
                    .fg(Theme::warning())
                    .add_modifier(Modifier::BOLD),
            ))
            .title_bottom(Span::styled(
                " [Esc/q] Exit ",
                Style::default().fg(Theme::text_dim()),
            ));

        let text = vec![
            Line::raw(""),
            Line::from(vec![Span::styled(
                "  No AI provider API keys are configured.",
                Style::default().fg(Theme::text_bright()),
            )]),
            Line::raw(""),
            Line::from(vec![Span::styled(
                "  Configure a provider key in the main app using the masked setup dialog:",
                Style::default().fg(Theme::text_muted()),
            )]),
            Line::from(vec![
                Span::styled(
                    "    * Open the app: ",
                    Style::default().fg(Theme::primary()),
                ),
                Span::styled(
                    "cudots  (then choose OpenAI, Gemini, OpenRouter, or Mistral)",
                    Style::default().fg(Theme::text_bright()),
                ),
            ]),
            Line::raw(""),
            Line::from(vec![Span::styled(
                "  Or configure an API key manually:",
                Style::default().fg(Theme::text_muted()),
            )]),
            Line::raw(""),
            Line::from(vec![
                Span::styled(
                    "    * OpenAI / ChatGPT: ",
                    Style::default().fg(Theme::primary()),
                ),
                Span::styled(
                    "cudots config set-key openai <KEY>",
                    Style::default().fg(Theme::text_bright()),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "    * Google Gemini:   ",
                    Style::default().fg(Theme::primary()),
                ),
                Span::styled(
                    "cudots config set-key gemini <KEY>",
                    Style::default().fg(Theme::text_bright()),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "    * OpenRouter:      ",
                    Style::default().fg(Theme::primary()),
                ),
                Span::styled(
                    "cudots config set-key openrouter <KEY>",
                    Style::default().fg(Theme::text_bright()),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    "    * Mistral:         ",
                    Style::default().fg(Theme::primary()),
                ),
                Span::styled(
                    "cudots config set-key mistral <KEY>",
                    Style::default().fg(Theme::text_bright()),
                ),
            ]),
            Line::raw(""),
            Line::from(vec![Span::styled(
                "  Press Esc or q to exit.",
                Style::default().fg(Theme::text_dim()),
            )]),
        ];

        let p = Paragraph::new(text).block(block);
        f.render_widget(p, dialog_area);
        return;
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Theme::primary_dark()))
        .style(Style::default().bg(Theme::dark_bg()))
        .title(Span::styled(
            " Select Model (Configured Providers) ",
            Style::default()
                .fg(Theme::primary_dark())
                .add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Span::styled(
            " [Up/Down/j/k] Navigate | [Enter] Select | [l] Account Login | [k] Set API Key | [Esc/q] Cancel ",
            Style::default().fg(Theme::text_dim()),
        ));

    let active_model = config.default_model.as_deref().unwrap_or("");
    let active_provider = config.default_provider.as_deref().unwrap_or("");

    let mut lines = Vec::new();
    lines.push(Line::raw(""));

    let mut current_provider = "";
    for (idx, opt) in models.iter().enumerate() {
        if opt.provider != current_provider {
            current_provider = &opt.provider;
            let provider_name = match current_provider {
                "gemini" => "Google Gemini",
                "openai" => "OpenAI / ChatGPT",
                "openrouter" => "OpenRouter",
                "mistral" => "Mistral AI",
                other => other,
            };
            lines.push(Line::from(vec![Span::styled(
                format!("  -- {} -------------------------", provider_name),
                Style::default()
                    .fg(Theme::primary_dark())
                    .add_modifier(Modifier::BOLD),
            )]));
        }

        let is_focused = idx == selected_index;
        let is_active = opt.model_id == active_model && opt.provider == active_provider;

        let cursor_str = if is_focused { " > " } else { "   " };
        let active_badge = if is_active { " [active]" } else { "" };

        let row_style = if is_focused {
            Style::default()
                .fg(Theme::text_bright())
                .bg(Theme::hover_bg())
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(Theme::text_main())
        };

        lines.push(Line::from(vec![
            Span::styled(
                cursor_str,
                if is_focused {
                    Style::default()
                        .fg(Theme::primary_dark())
                        .bg(Theme::hover_bg())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Theme::text_dim())
                },
            ),
            Span::styled(format!("{:<30}", opt.model_id), row_style),
            Span::styled(
                format!(" {}", opt.description),
                if is_focused {
                    Style::default()
                        .fg(Theme::text_bright())
                        .bg(Theme::hover_bg())
                } else {
                    Style::default().fg(Theme::text_muted())
                },
            ),
            Span::styled(
                active_badge,
                if is_focused {
                    Style::default()
                        .fg(Theme::success())
                        .bg(Theme::hover_bg())
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(Theme::success())
                },
            ),
        ]));
    }

    let p = Paragraph::new(lines).block(block);
    f.render_widget(p, dialog_area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_model_options_filter_configured() {
        let mut config = Config {
            gemini_api_key: Some("test_key".to_string()),
            ..Default::default()
        };

        let configured = get_configured_models(&config);
        assert!(!configured.is_empty());
        assert!(configured.iter().all(|m| m.provider == "gemini"));

        config.openai_api_key = Some("openai_key".to_string());
        let configured2 = get_configured_models(&config);
        assert!(configured2.iter().any(|m| m.provider == "gemini"));
        assert!(configured2.iter().any(|m| m.provider == "openai"));
        assert!(!configured2.iter().any(|m| m.provider == "openrouter"));
    }
}

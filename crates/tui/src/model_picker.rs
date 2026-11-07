use anyhow::Result;
use crossterm::{
    event::{self, Event, KeyCode, KeyModifiers},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use cudots_core::{Config, CudotsError};
use providers::{
    GeminiProvider, MistralProvider, ModelInfo, OpenAIProvider, OpenRouterProvider, Provider,
};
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

/// Models returned for the configured API keys.
#[derive(Debug, Clone)]
pub struct LoadedModels {
    pub models: Vec<ModelOption>,
    /// Set when a provider could not be refreshed. Empty when the live list is complete.
    pub note: Option<String>,
    /// True when at least one provider answered with its catalog.
    pub from_api: bool,
}

enum ProviderModels {
    Unconfigured,
    Ready(Vec<ModelInfo>),
    Failed(String),
}

/// Ask every configured provider for the chat models its API key can call.
pub async fn load_configured_models(config: &Config) -> LoadedModels {
    if get_configured_models(config).is_empty() {
        return LoadedModels {
            models: Vec::new(),
            note: None,
            from_api: false,
        };
    }
    let (openai, gemini, openrouter, mistral) = tokio::join!(
        list_provider("openai", config.openai_api_key.as_deref()),
        list_provider("gemini", config.gemini_api_key.as_deref()),
        list_provider("openrouter", config.openrouter_api_key.as_deref()),
        list_provider("mistral", config.mistral_api_key.as_deref()),
    );
    assemble_loaded_models(config, [openai, gemini, openrouter, mistral])
}

pub fn load_configured_models_blocking(config: &Config) -> LoadedModels {
    if get_configured_models(config).is_empty() {
        return LoadedModels {
            models: Vec::new(),
            note: None,
            from_api: false,
        };
    }
    let fallback = get_configured_models(config);
    let config = config.clone();
    let loaded = std::thread::spawn(move || -> std::result::Result<LoadedModels, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|err| err.to_string())?;
        Ok(runtime.block_on(load_configured_models(&config)))
    })
    .join();
    match loaded {
        Ok(Ok(models)) => models,
        Ok(Err(err)) => LoadedModels {
            models: fallback,
            note: Some(format!("Could not load models: {err}")),
            from_api: false,
        },
        Err(_) => LoadedModels {
            models: fallback,
            note: Some("Could not load models.".to_string()),
            from_api: false,
        },
    }
}

async fn list_provider(
    provider: &'static str,
    key: Option<&str>,
) -> (&'static str, ProviderModels) {
    let Some(key) = key.map(str::trim).filter(|value| !value.is_empty()) else {
        return (provider, ProviderModels::Unconfigured);
    };
    let listed = match provider {
        "openai" => OpenAIProvider::new(key.to_string()).list_models().await,
        "gemini" => GeminiProvider::new(key.to_string()).list_models().await,
        "openrouter" => OpenRouterProvider::new(key.to_string()).list_models().await,
        "mistral" => MistralProvider::new(key.to_string()).list_models().await,
        _ => return (provider, ProviderModels::Unconfigured),
    };
    let result = match listed {
        Ok(models) => ProviderModels::Ready(models),
        Err(CudotsError::ProviderError(message)) => ProviderModels::Failed(message),
        Err(err) => ProviderModels::Failed(err.to_string()),
    };
    (provider, result)
}

fn assemble_loaded_models(
    config: &Config,
    results: [(&'static str, ProviderModels); 4],
) -> LoadedModels {
    let fallback = get_configured_models(config);
    let mut models = Vec::new();
    let mut notes = Vec::new();
    let mut from_api = false;
    for (provider, result) in results {
        match result {
            ProviderModels::Unconfigured => {}
            ProviderModels::Ready(listed) => {
                from_api = true;
                if listed.is_empty() {
                    notes.push(format!(
                        "{} returned no chat models for this API key.",
                        provider_label(provider)
                    ));
                }
                models.extend(
                    listed
                        .into_iter()
                        .map(|info| option_from_info(provider, info)),
                );
            }
            ProviderModels::Failed(message) => {
                let message = truncate_line(&message, 120);
                notes.push(format!(
                    "{provider_name} could not be refreshed ({message}). Showing its built-in models.",
                    provider_name = provider_label(provider),
                ));
                models.extend(
                    fallback
                        .iter()
                        .filter(|model| model.provider == provider)
                        .cloned(),
                );
            }
        }
    }
    LoadedModels {
        models,
        note: if notes.is_empty() {
            None
        } else {
            Some(notes.join(" "))
        },
        from_api,
    }
}

fn option_from_info(provider: &str, info: ModelInfo) -> ModelOption {
    ModelOption {
        description: option_label(&info),
        provider: provider.to_string(),
        model_id: info.id.clone(),
        is_configured: true,
    }
}

fn option_label(info: &ModelInfo) -> String {
    if let Some(name) = info
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty() && *name != info.id)
    {
        return truncate_line(name, 56);
    }
    if let Some(context) = info.context_length {
        return format!("{} context", format_tokens(context));
    }
    if let Some(description) = info
        .description
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
    {
        return truncate_line(description, 56);
    }
    String::new()
}

fn format_tokens(tokens: u32) -> String {
    if tokens >= 1_000_000 {
        format!("{}M", tokens / 1_000_000)
    } else if tokens >= 1_000 {
        format!("{}k", tokens / 1_000)
    } else {
        tokens.to_string()
    }
}

fn truncate_line(text: &str, max_chars: usize) -> String {
    let line = text.lines().next().unwrap_or(text).trim();
    let mut short: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        short.push('…');
    }
    short
}

pub fn provider_label(provider: &str) -> &'static str {
    match provider {
        "gemini" => "Google Gemini",
        "openai" => "OpenAI / ChatGPT",
        "openrouter" => "OpenRouter",
        "mistral" => "Mistral AI",
        _ => "Provider",
    }
}

pub fn filter_models(models: &[ModelOption], query: &str) -> Vec<ModelOption> {
    let query = query.trim().to_ascii_lowercase();
    if query.is_empty() {
        return models.to_vec();
    }
    models
        .iter()
        .filter(|model| {
            model.model_id.to_ascii_lowercase().contains(&query)
                || model.description.to_ascii_lowercase().contains(&query)
                || model.provider.to_ascii_lowercase().contains(&query)
                || provider_label(&model.provider)
                    .to_ascii_lowercase()
                    .contains(&query)
        })
        .cloned()
        .collect()
}

pub fn picker_title(total: usize, shown: usize, filter: &str, loading: bool) -> String {
    if loading {
        format!(" Select Model ({shown}) — loading the full list ")
    } else if !filter.is_empty() {
        format!(" Select Model — {filter} ({shown} of {total}) ")
    } else {
        format!(" Select Model ({total}) ")
    }
}

pub fn model_list_scroll(selected_line: usize, line_count: usize, viewport: usize) -> u16 {
    if viewport == 0 || line_count <= viewport {
        return 0;
    }
    let max_scroll = line_count - viewport;
    selected_line.saturating_sub(viewport / 2).min(max_scroll) as u16
}

pub fn picker_bounds(area: Rect, content_rows: u16) -> Rect {
    let max_width = area.width.saturating_sub(2);
    let width = max_width.min(108).max(24.min(max_width));
    let max_height = area.height.saturating_sub(2);
    let desired = content_rows.saturating_add(2).max(10);
    let height = desired.min(max_height).max(6.min(max_height));
    let x = (area.width.saturating_sub(width)) / 2;
    let y = (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

pub fn model_picker_lines(
    models: &[ModelOption],
    selected_index: usize,
    active_provider: &str,
    active_model: &str,
    note: &str,
) -> (Vec<Line<'static>>, usize) {
    let mut lines = Vec::new();
    if !note.is_empty() {
        lines.push(Line::from(vec![Span::styled(
            format!("  {}", truncate_line(note, 96)),
            Style::default().fg(Theme::warning()),
        )]));
    }
    lines.push(Line::raw(""));
    let mut selected_line = lines.len().saturating_sub(1);
    let mut current_provider = "";
    for (idx, opt) in models.iter().enumerate() {
        if opt.provider != current_provider {
            current_provider = &opt.provider;
            lines.push(Line::from(vec![Span::styled(
                format!(
                    "  -- {} -------------------------",
                    provider_label(current_provider)
                ),
                Style::default()
                    .fg(Theme::primary_dark())
                    .add_modifier(Modifier::BOLD),
            )]));
        }
        if idx == selected_index {
            selected_line = lines.len();
        }
        lines.push(model_row(
            opt,
            idx == selected_index,
            opt.model_id == active_model && opt.provider == active_provider,
        ));
    }
    (lines, selected_line)
}

fn model_row(opt: &ModelOption, focused: bool, active: bool) -> Line<'static> {
    let cursor_str = if focused { " > " } else { "   " };
    let active_badge = if active { " [active]" } else { "" };
    let row_style = if focused {
        Style::default()
            .fg(Theme::text_bright())
            .bg(Theme::hover_bg())
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Theme::text_main())
    };
    let id = if opt.model_id.chars().count() < 36 {
        format!("{:<36}", opt.model_id)
    } else {
        opt.model_id.clone()
    };
    Line::from(vec![
        Span::styled(
            cursor_str,
            if focused {
                Style::default()
                    .fg(Theme::primary_dark())
                    .bg(Theme::hover_bg())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Theme::text_dim())
            },
        ),
        Span::styled(id, row_style),
        Span::styled(
            format!(" {}", opt.description),
            if focused {
                Style::default()
                    .fg(Theme::text_bright())
                    .bg(Theme::hover_bg())
            } else {
                Style::default().fg(Theme::text_muted())
            },
        ),
        Span::styled(
            active_badge,
            if focused {
                Style::default()
                    .fg(Theme::success())
                    .bg(Theme::hover_bg())
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Theme::success())
            },
        ),
    ])
}

pub fn select_model_dialog(config: &mut Config) -> Result<Option<ModelOption>> {
    let loaded = load_configured_models_blocking(config);
    let configured_models = loaded.models;
    let note = loaded.note.unwrap_or_default();

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut selected_index = focus_index(
        &configured_models,
        "",
        config.default_provider.as_deref(),
        config.default_model.as_deref(),
    );

    let result = run_dialog_loop(
        &mut terminal,
        config,
        &configured_models,
        &note,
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

fn focus_index(
    models: &[ModelOption],
    filter: &str,
    active_provider: Option<&str>,
    active_model: Option<&str>,
) -> usize {
    filter_models(models, filter)
        .iter()
        .position(|model| {
            Some(model.provider.as_str()) == active_provider
                && Some(model.model_id.as_str()) == active_model
        })
        .unwrap_or(0)
}

fn run_dialog_loop(
    terminal: &mut Terminal<CrosstermBackend<io::Stdout>>,
    config: &Config,
    models: &[ModelOption],
    note: &str,
    selected_index: &mut usize,
) -> Result<Option<ModelOption>> {
    let mut filter = String::new();
    loop {
        let shown = filter_models(models, &filter);
        if *selected_index >= shown.len() {
            *selected_index = shown.len().saturating_sub(1);
        }
        terminal.draw(|frame| {
            render_dialog_frame(frame, config, models, *selected_index, &filter, note);
        })?;

        if event::poll(Duration::from_millis(50))? {
            if let Event::Key(key) = event::read()? {
                if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                    return Ok(None);
                }
                let filter_empty = filter.is_empty();
                match key.code {
                    KeyCode::Esc => {
                        if filter_empty {
                            return Ok(None);
                        }
                        filter.clear();
                        *selected_index = focus_index(
                            models,
                            &filter,
                            config.default_provider.as_deref(),
                            config.default_model.as_deref(),
                        );
                    }
                    KeyCode::Char('q') if filter_empty => {
                        return Ok(None);
                    }
                    KeyCode::Up | KeyCode::Char('k') if filter_empty || key.code == KeyCode::Up => {
                        *selected_index = selected_index.saturating_sub(1);
                    }
                    KeyCode::Down | KeyCode::Char('j')
                        if filter_empty || key.code == KeyCode::Down =>
                    {
                        if !shown.is_empty() && *selected_index + 1 < shown.len() {
                            *selected_index += 1;
                        }
                    }
                    KeyCode::PageUp => {
                        *selected_index = selected_index.saturating_sub(8);
                    }
                    KeyCode::PageDown => {
                        if !shown.is_empty() {
                            *selected_index = (*selected_index + 8).min(shown.len() - 1);
                        }
                    }
                    KeyCode::Home => {
                        *selected_index = 0;
                    }
                    KeyCode::End => {
                        if !shown.is_empty() {
                            *selected_index = shown.len() - 1;
                        }
                    }
                    KeyCode::Backspace => {
                        filter.pop();
                        *selected_index = focus_index(
                            models,
                            &filter,
                            config.default_provider.as_deref(),
                            config.default_model.as_deref(),
                        );
                    }
                    KeyCode::Enter => {
                        if shown.is_empty() {
                            return Ok(None);
                        }
                        return Ok(Some(shown[*selected_index].clone()));
                    }
                    KeyCode::Char(ch)
                        if !key.modifiers.contains(KeyModifiers::CONTROL)
                            && !key.modifiers.contains(KeyModifiers::ALT) =>
                    {
                        filter.push(ch);
                        *selected_index = focus_index(
                            models,
                            &filter,
                            config.default_provider.as_deref(),
                            config.default_model.as_deref(),
                        );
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
    filter: &str,
    note: &str,
) {
    let area = f.area();

    // Background fill pure black
    let bg_block = Block::default().style(Style::default().bg(Theme::dark_bg()));
    f.render_widget(bg_block, area);

    let shown = filter_models(models, filter);
    let content_rows = if models.is_empty() {
        16
    } else {
        shown.len() as u16 + 8
    };
    let dialog_area = picker_bounds(area, content_rows);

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

    let help = if filter.is_empty() {
        " [Up/Down/j/k] Move | Type to filter | [Enter] Select | [Esc/q] Cancel "
    } else {
        " [Up/Down] Move | Type to filter | [Backspace] Edit | [Enter] Select | [Esc] Clear "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Theme::primary_dark()))
        .style(Style::default().bg(Theme::dark_bg()))
        .title(Span::styled(
            picker_title(models.len(), shown.len(), filter, false),
            Style::default()
                .fg(Theme::primary_dark())
                .add_modifier(Modifier::BOLD),
        ))
        .title_bottom(Span::styled(help, Style::default().fg(Theme::text_dim())));

    if shown.is_empty() {
        let text = vec![
            Line::raw(""),
            Line::from(vec![Span::styled(
                format!("  No models match \"{filter}\"."),
                Style::default().fg(Theme::warning()),
            )]),
        ];
        let paragraph = Paragraph::new(text).block(block);
        f.render_widget(paragraph, dialog_area);
        return;
    }

    let active_model = config.default_model.as_deref().unwrap_or("");
    let active_provider = config.default_provider.as_deref().unwrap_or("");
    let (lines, selected_line) =
        model_picker_lines(&shown, selected_index, active_provider, active_model, note);
    let viewport = dialog_area.height.saturating_sub(2) as usize;
    let scroll = model_list_scroll(selected_line, lines.len(), viewport);
    let paragraph = Paragraph::new(lines).block(block).scroll((scroll, 0));
    f.render_widget(paragraph, dialog_area);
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

    #[test]
    fn live_catalog_replaces_the_builtin_list_and_keeps_failed_providers() {
        let config = Config {
            openai_api_key: Some("openai_key".to_string()),
            gemini_api_key: Some("gemini_key".to_string()),
            ..Default::default()
        };
        let openai_models = vec![
            ModelInfo {
                id: "gpt-5.1".to_string(),
                name: Some("GPT-5.1".to_string()),
                description: None,
                context_length: Some(256_000),
            },
            ModelInfo {
                id: "gpt-4.1-mini".to_string(),
                name: None,
                description: Some("small".to_string()),
                context_length: None,
            },
        ];
        let loaded = assemble_loaded_models(
            &config,
            [
                ("openai", ProviderModels::Ready(openai_models)),
                ("gemini", ProviderModels::Failed("HTTP 503".to_string())),
                ("openrouter", ProviderModels::Unconfigured),
                ("mistral", ProviderModels::Unconfigured),
            ],
        );

        assert!(loaded.from_api);
        assert_eq!(
            loaded
                .models
                .iter()
                .filter(|model| model.provider == "openai")
                .map(|model| model.model_id.as_str())
                .collect::<Vec<_>>(),
            vec!["gpt-5.1", "gpt-4.1-mini"]
        );
        assert!(loaded
            .models
            .iter()
            .any(|model| model.provider == "gemini" && model.model_id == "gemini-2.5-pro"));
        assert!(!loaded
            .models
            .iter()
            .any(|model| model.provider == "openrouter"));
        assert!(loaded.note.unwrap().contains("Gemini"));
    }

    #[test]
    fn filter_and_scroll_follow_the_full_list() {
        let models = vec![
            ModelOption {
                provider: "openai".to_string(),
                model_id: "gpt-4o".to_string(),
                description: "flagship".to_string(),
                is_configured: true,
            },
            ModelOption {
                provider: "openai".to_string(),
                model_id: "gpt-5.1".to_string(),
                description: "newer".to_string(),
                is_configured: true,
            },
            ModelOption {
                provider: "mistral".to_string(),
                model_id: "codestral-latest".to_string(),
                description: "coding".to_string(),
                is_configured: true,
            },
        ];
        let filtered = filter_models(&models, "5.1");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].model_id, "gpt-5.1");

        let (lines, selected_line) =
            model_picker_lines(&models, 2, "mistral", "codestral-latest", "");
        assert!(selected_line > 0);
        assert!(selected_line < lines.len());
        let scroll = model_list_scroll(selected_line, lines.len(), 2) as usize;
        assert!(scroll <= selected_line);
        assert!(selected_line < scroll + 2);
        assert_eq!(model_list_scroll(0, 3, 10), 0);
    }
}

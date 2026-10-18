use crate::theme::Theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

pub struct MarkdownRenderer;

impl MarkdownRenderer {
    /// Render markdown text into ratatui Lines using the active theme.
    /// NEVER uses any emojis.
    pub fn render(content: &str) -> Vec<Line<'static>> {
        let mut lines = Vec::new();
        let mut in_code_block = false;
        let mut code_lang = String::new();

        for raw_line in content.lines() {
            let trimmed = raw_line.trim_start();

            // Handle code block fences
            if trimmed.starts_with("```") {
                if in_code_block {
                    // Closing fence
                    in_code_block = false;
                    code_lang.clear();
                    lines.push(Line::from(vec![Span::styled(
                        "  +------------------------------------------------",
                        Style::default().fg(Theme::border()),
                    )]));
                } else {
                    // Opening fence
                    in_code_block = true;
                    let lang = trimmed.trim_start_matches('`').trim();
                    code_lang = if lang.is_empty() {
                        "code".to_string()
                    } else {
                        lang.to_string()
                    };
                    let header =
                        format!("  +--- [{}] ---------------------------------", code_lang);
                    lines.push(Line::from(vec![Span::styled(
                        header,
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    )]));
                }
                continue;
            }

            // Inside code block
            if in_code_block {
                lines.push(Self::render_code_line(raw_line));
                continue;
            }

            // Empty line
            if raw_line.trim().is_empty() {
                lines.push(Line::raw(""));
                continue;
            }

            // Horizontal rule (--- or *** or ___)
            if (trimmed.starts_with("---")
                || trimmed.starts_with("***")
                || trimmed.starts_with("___"))
                && trimmed
                    .chars()
                    .all(|c| c == '-' || c == '*' || c == '_' || c.is_whitespace())
                && trimmed.len() >= 3
            {
                lines.push(Line::from(vec![Span::styled(
                    "  ------------------------------------------------",
                    Style::default().fg(Theme::border()),
                )]));
                continue;
            }

            // Headings
            if trimmed.starts_with("# ") {
                let text = trimmed.strip_prefix("# ").unwrap_or(trimmed);
                lines.push(Line::from(vec![
                    Span::styled(
                        "  ## ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        text.to_string(),
                        Style::default()
                            .fg(Theme::text_bright())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                continue;
            }
            if trimmed.starts_with("## ") {
                let text = trimmed.strip_prefix("## ").unwrap_or(trimmed);
                lines.push(Line::from(vec![
                    Span::styled(
                        "  ### ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        text.to_string(),
                        Style::default()
                            .fg(Theme::text_bright())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                continue;
            }
            if trimmed.starts_with("### ") {
                let text = trimmed.strip_prefix("### ").unwrap_or(trimmed);
                lines.push(Line::from(vec![
                    Span::styled(
                        "  #### ",
                        Style::default()
                            .fg(Theme::primary_muted())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        text.to_string(),
                        Style::default()
                            .fg(Theme::text_bright())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                continue;
            }
            if trimmed.starts_with("#### ") {
                let text = trimmed.strip_prefix("#### ").unwrap_or(trimmed);
                lines.push(Line::from(vec![
                    Span::styled(
                        "  ##### ",
                        Style::default()
                            .fg(Theme::text_muted())
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        text.to_string(),
                        Style::default()
                            .fg(Theme::text_bright())
                            .add_modifier(Modifier::BOLD),
                    ),
                ]));
                continue;
            }

            // Blockquotes
            if trimmed.starts_with("> ") {
                let text = trimmed.strip_prefix("> ").unwrap_or(trimmed);
                lines.push(Line::from(vec![
                    Span::styled("  | ", Style::default().fg(Theme::primary_dark())),
                    Span::styled(
                        text.to_string(),
                        Style::default()
                            .fg(Theme::text_muted())
                            .add_modifier(Modifier::ITALIC),
                    ),
                ]));
                continue;
            }

            // Unordered lists (- or *)
            if (trimmed.starts_with("- ") || trimmed.starts_with("* "))
                && !trimmed.starts_with("---")
                && !trimmed.starts_with("***")
            {
                let indent_count = raw_line.len() - trimmed.len();
                let text = &trimmed[2..];
                let prefix_spaces = " ".repeat(indent_count + 2);
                let mut spans = vec![
                    Span::raw(prefix_spaces),
                    Span::styled(
                        "* ",
                        Style::default()
                            .fg(Theme::primary_dark())
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                spans.extend(Self::render_inline_spans(text));
                lines.push(Line::from(spans));
                continue;
            }

            // Ordered lists (1. or 2.)
            if let Some(pos) = trimmed.find(". ") {
                let num_part = &trimmed[..pos];
                if num_part.chars().all(|c| c.is_ascii_digit()) && !num_part.is_empty() {
                    let indent_count = raw_line.len() - trimmed.len();
                    let text = &trimmed[pos + 2..];
                    let prefix_spaces = " ".repeat(indent_count + 2);
                    let mut spans = vec![
                        Span::raw(prefix_spaces),
                        Span::styled(
                            format!("{}. ", num_part),
                            Style::default()
                                .fg(Theme::primary_muted())
                                .add_modifier(Modifier::BOLD),
                        ),
                    ];
                    spans.extend(Self::render_inline_spans(text));
                    lines.push(Line::from(spans));
                    continue;
                }
            }

            // Diff lines
            if trimmed.starts_with('+') && !trimmed.starts_with("+++") {
                lines.push(Line::from(vec![
                    Span::styled("  + ", Style::default().fg(Theme::diff_add())),
                    Span::styled(
                        trimmed[1..].to_string(),
                        Style::default().fg(Theme::diff_add()),
                    ),
                ]));
                continue;
            }
            if trimmed.starts_with('-') && !trimmed.starts_with("---") {
                lines.push(Line::from(vec![
                    Span::styled("  - ", Style::default().fg(Theme::diff_remove())),
                    Span::styled(
                        trimmed[1..].to_string(),
                        Style::default().fg(Theme::diff_remove()),
                    ),
                ]));
                continue;
            }
            if trimmed.starts_with("@@") {
                lines.push(Line::from(vec![Span::styled(
                    format!("  {}", trimmed),
                    Style::default()
                        .fg(Theme::diff_hunk())
                        .add_modifier(Modifier::BOLD),
                )]));
                continue;
            }

            // Standard paragraph with inline formatting
            let mut spans = vec![Span::raw("  ")];
            spans.extend(Self::render_inline_spans(raw_line.trim()));
            lines.push(Line::from(spans));
        }

        // If code block was not closed, close it gracefully
        if in_code_block {
            lines.push(Line::from(vec![Span::styled(
                "  +------------------------------------------------",
                Style::default().fg(Theme::border()),
            )]));
        }

        lines
    }

    /// Render a single line inside a code block with basic syntax styling.
    fn render_code_line(line: &str) -> Line<'static> {
        let trimmed = line.trim();

        // Comments
        if trimmed.starts_with("//") || trimmed.starts_with('#') || trimmed.starts_with("--") {
            return Line::from(vec![
                Span::styled("  | ", Style::default().fg(Theme::border())),
                Span::styled(
                    line.to_string(),
                    Style::default()
                        .fg(Theme::text_dim())
                        .add_modifier(Modifier::ITALIC),
                ),
            ]);
        }

        // Keywords detection
        let keywords = [
            "fn ",
            "let ",
            "mut ",
            "pub ",
            "struct ",
            "enum ",
            "impl ",
            "match ",
            "if ",
            "else ",
            "return ",
            "async ",
            "await ",
            "use ",
            "mod ",
            "def ",
            "class ",
            "import ",
            "from ",
            "const ",
            "function ",
            "var ",
            "export ",
            "while ",
            "for ",
            "in ",
            "trait ",
            "type ",
            "where ",
            "Self ",
            "self",
        ];

        let has_keyword = keywords.iter().any(|&kw| line.contains(kw));

        if has_keyword {
            Line::from(vec![
                Span::styled("  | ", Style::default().fg(Theme::border())),
                Span::styled(line.to_string(), Style::default().fg(Theme::text_bright())),
            ])
        } else if trimmed.starts_with('"') && trimmed.ends_with('"') {
            Line::from(vec![
                Span::styled("  | ", Style::default().fg(Theme::border())),
                Span::styled(line.to_string(), Style::default().fg(Theme::success())),
            ])
        } else {
            Line::from(vec![
                Span::styled("  | ", Style::default().fg(Theme::border())),
                Span::styled(
                    line.to_string(),
                    Style::default().fg(Theme::primary_light()),
                ),
            ])
        }
    }

    /// Parse inline formatting: backticks `code`, bold **text**, and plain text.
    fn render_inline_spans(text: &str) -> Vec<Span<'static>> {
        let mut spans = Vec::new();
        let mut remaining = text;

        while !remaining.is_empty() {
            // Find earliest backtick or bold marker
            let backtick_idx = remaining.find('`');
            let bold_idx = remaining.find("**");

            match (backtick_idx, bold_idx) {
                (Some(bt), Some(bd)) if bt < bd => {
                    // Backtick comes first
                    if bt > 0 {
                        spans.push(Span::styled(
                            remaining[..bt].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                    }
                    let after_open = &remaining[bt + 1..];
                    if let Some(close_idx) = after_open.find('`') {
                        let code_content = &after_open[..close_idx];
                        spans.push(Span::styled(
                            format!(" `{}` ", code_content),
                            Style::default().fg(Theme::primary_light()),
                        ));
                        remaining = &after_open[close_idx + 1..];
                    } else {
                        // Unclosed backtick
                        spans.push(Span::styled(
                            remaining[bt..].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                        break;
                    }
                }
                (Some(_), Some(bd)) => {
                    // Bold comes first
                    if bd > 0 {
                        spans.push(Span::styled(
                            remaining[..bd].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                    }
                    let after_open = &remaining[bd + 2..];
                    if let Some(close_idx) = after_open.find("**") {
                        let bold_content = &after_open[..close_idx];
                        spans.push(Span::styled(
                            bold_content.to_string(),
                            Style::default()
                                .fg(Theme::text_bright())
                                .add_modifier(Modifier::BOLD),
                        ));
                        remaining = &after_open[close_idx + 2..];
                    } else {
                        // Unclosed bold
                        spans.push(Span::styled(
                            remaining[bd..].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                        break;
                    }
                }
                (Some(bt), None) => {
                    if bt > 0 {
                        spans.push(Span::styled(
                            remaining[..bt].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                    }
                    let after_open = &remaining[bt + 1..];
                    if let Some(close_idx) = after_open.find('`') {
                        let code_content = &after_open[..close_idx];
                        spans.push(Span::styled(
                            format!(" `{}` ", code_content),
                            Style::default().fg(Theme::primary_light()),
                        ));
                        remaining = &after_open[close_idx + 1..];
                    } else {
                        spans.push(Span::styled(
                            remaining[bt..].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                        break;
                    }
                }
                (None, Some(bd)) => {
                    if bd > 0 {
                        spans.push(Span::styled(
                            remaining[..bd].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                    }
                    let after_open = &remaining[bd + 2..];
                    if let Some(close_idx) = after_open.find("**") {
                        let bold_content = &after_open[..close_idx];
                        spans.push(Span::styled(
                            bold_content.to_string(),
                            Style::default()
                                .fg(Theme::text_bright())
                                .add_modifier(Modifier::BOLD),
                        ));
                        remaining = &after_open[close_idx + 2..];
                    } else {
                        spans.push(Span::styled(
                            remaining[bd..].to_string(),
                            Style::default().fg(Theme::text_main()),
                        ));
                        break;
                    }
                }
                (None, None) => {
                    spans.push(Span::styled(
                        remaining.to_string(),
                        Style::default().fg(Theme::text_main()),
                    ));
                    break;
                }
            }
        }

        spans
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_markdown_rendering() {
        let md = "# Title\n\nSome paragraph with `inline code` and **bold text**.\n\n```rust\nfn main() {\n    // comment\n    println!(\"hello\");\n}\n```\n\n- item 1\n- item 2\n\n> A quote\n\n+ added line\n- removed line\n@@ -1,3 +1,4 @@";
        let lines = MarkdownRenderer::render(md);
        assert!(!lines.is_empty());

        // Verify NO emojis anywhere in the rendered text
        for line in &lines {
            for span in &line.spans {
                let text = span.content.as_ref();
                for ch in text.chars() {
                    // Ensure no emoji range characters
                    let code = ch as u32;
                    let is_emoji = (0x1F300..=0x1F9FF).contains(&code)
                        || (0x2600..=0x26FF).contains(&code)
                        || (0x2700..=0x27BF).contains(&code);
                    assert!(
                        !is_emoji,
                        "Found emoji character: '{}' ({:#X}) in '{}'",
                        ch, code, text
                    );
                }
            }
        }
    }
}

//! The status line, queued prompts, prompt input and slash-command suggestions.

use app::{Command, Session, Status};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Enter, Escape, IndentInline, InputEvent, MoveDown, MoveUp, Textarea, TextareaState},
    shimmer::ShimmerText,
    tooltip::Tooltip,
    v_flex, ActiveTheme as _, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::chat::COLUMN_WIDTH;
use crate::dots;
use crate::models;
use crate::theme::Palette;

/// A line the user sent. The workspace decides what to do with it.
pub struct Submitted(pub String);

pub struct Composer {
    session: Entity<Session>,
    input: Entity<TextareaState>,
    /// Highlighted suggestion.
    selected: usize,
    /// Set by Escape until the text changes again.
    dismissed: bool,
    suggestion_scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Submitted> for Composer {}

impl Composer {
    pub fn new(session: Entity<Session>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 10)
                .submit_on_enter(true)
                .placeholder("Ask anything...")
        });
        let subscriptions = vec![
            cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Change => {
                    this.selected = 0;
                    this.dismissed = false;
                    cx.notify();
                }
                _ => {}
            }),
            cx.observe(&session, |_, _, cx| cx.notify()),
        ];
        Self {
            session,
            input,
            selected: 0,
            dismissed: false,
            suggestion_scroll: ScrollHandle::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.selected = 0;
        cx.emit(Submitted(text));
        cx.notify();
    }

    /// Commands matching a partly typed `/name`.
    fn suggestions(&self, cx: &App) -> Vec<&'static Command> {
        if self.dismissed {
            return Vec::new();
        }
        let value = self.input.read(cx).value();
        if !value.starts_with('/') || value.contains(char::is_whitespace) {
            return Vec::new();
        }
        self.session
            .read(cx)
            .commands()
            .iter()
            .filter(|command| command.name.starts_with(value.as_ref()))
            .collect()
    }

    fn complete(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{name} ");
        self.input.update(cx, |input, cx| {
            input.set_value("", window, cx);
            // Inserting, unlike setting, leaves the caret after the text.
            input.insert(text, window, cx);
            input.focus(window, cx);
        });
        self.dismissed = true;
        cx.notify();
    }

    fn move_selection(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.suggestions(cx).len();
        if count == 0 {
            return;
        }
        let current = self.selected.min(count - 1);
        self.selected = if down {
            (current + 1) % count
        } else {
            (current + count - 1) % count
        };
        self.suggestion_scroll.scroll_to_item(self.selected);
        cx.stop_propagation();
        cx.notify();
    }

    /// Completes the highlighted suggestion. With `keep_exact`, a fully typed
    /// command is left alone so that Enter sends it.
    fn accept(&mut self, keep_exact: bool, window: &mut Window, cx: &mut Context<Self>) {
        let suggestions = self.suggestions(cx);
        let Some(command) = suggestions.get(self.selected.min(suggestions.len().wrapping_sub(1)))
        else {
            return;
        };
        if keep_exact && command.name == self.input.read(cx).value().as_ref() {
            return;
        }
        cx.stop_propagation();
        self.complete(command.name, window, cx);
    }

    /// What the agent is doing. Nothing is shown while it is idle.
    fn render_status(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let status = self.session.read(cx).status();
        let indicator = |label: String, cx: &App| {
            h_flex()
                .items_center()
                .gap_2()
                .child(dots::working(cx))
                .child(ShimmerText::new(label))
        };
        let content = match status {
            Status::Idle => return None,
            Status::Reasoning => indicator("thinking".into(), cx),
            Status::ExecutingTool(name) => indicator(format!("running {name}"), cx),
            Status::AwaitingApproval => self.render_approval(cx)?,
            Status::Paused => h_flex()
                .items_center()
                .gap_2()
                .child(dots::dot(7., cx.theme().warning))
                .child("paused"),
        };
        Some(
            content
                .px_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground),
        )
    }

    /// The command the agent wants to run, with Approve and Deny buttons.
    fn render_approval(&self, cx: &mut Context<Self>) -> Option<Div> {
        let request = self.session.read(cx).pending_approval()?;
        let theme = cx.theme();
        let answer = |approved: bool| {
            cx.listener(move |this: &mut Self, _, _, cx| {
                this.session.update(cx, |session, cx| {
                    session.answer_approval(approved);
                    cx.notify();
                });
            })
        };
        Some(
            v_flex()
                .gap_1()
                .child(
                    h_flex()
                        .items_center()
                        .gap_2()
                        .child(dots::dot(7., theme.warning))
                        .child(format!("Run this command? {}", request.reason)),
                )
                .child(
                    div()
                        .pl_4()
                        .font_family(theme.mono_font_family.clone())
                        .text_color(theme.foreground)
                        .child(request.command),
                )
                .child(
                    h_flex()
                        .pl_4()
                        .gap_2()
                        .child(
                            Button::new("approve")
                                .small()
                                .primary()
                                .label("Approve")
                                .on_click(answer(true)),
                        )
                        .child(
                            Button::new("deny")
                                .small()
                                .outline()
                                .label("Deny")
                                .on_click(answer(false)),
                        ),
                ),
        )
    }

    /// The row under the text: model, provider and, while working, pause.
    fn render_toolbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        let paused = session.is_paused();
        let busy = session.status() != Status::Idle;
        let configured = session.is_configured();
        let model: SharedString = if configured {
            session.model().to_string().into()
        } else {
            "Choose a model".into()
        };
        let provider = configured.then(|| session.provider_name().to_string());
        // Green when ready, amber when paused or not set up.
        let state = if !configured || paused {
            cx.theme().warning
        } else if busy {
            cx.theme().primary
        } else {
            cx.theme().success
        };

        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_2()
            .child(div().pl_2().child(dots::dot(7., state)))
            .child(
                div().min_w_0().overflow_hidden().child(
                    Button::new("model")
                        .ghost()
                        .xsmall()
                        .label(model)
                        .tooltip("Switch model (Cmd+K)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            models::open(this.session.clone(), window, cx);
                        })),
                ),
            )
            .children(provider.map(|provider| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(provider)
            }))
            .child(div().flex_1())
            .when(busy, |this| {
                this.child(
                    Button::new("pause")
                        .ghost()
                        .xsmall()
                        .label(if paused { "Resume" } else { "Pause" })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.update(cx, |session, cx| {
                                let paused = session.is_paused();
                                session.set_paused(!paused);
                                cx.notify();
                            });
                        })),
                )
            })
    }

    /// Key hints, and the usage once there is any.
    fn render_hints(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let usage = self.session.read(cx).usage();
        let tokens = u64::from(usage.prompt_tokens) + u64::from(usage.completion_tokens);
        let usage_text = (tokens > 0).then(|| {
            format!(
                "{} tokens  ${:.4}",
                compact(tokens),
                usage.estimated_cost_usd
            )
        });
        let usage_detail: SharedString = format!(
            "{} in, {} out, {} cached. {} turns, {} tool calls. Cost is an estimate.",
            usage.prompt_tokens,
            usage.completion_tokens,
            usage.cached_tokens,
            usage.total_turns,
            usage.tool_calls_executed
        )
        .into();
        let dim = cx.global::<Palette>().text_dim;

        h_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .text_xs()
            .text_color(dim)
            .children(usage_text.map(|text| {
                div()
                    .id("usage")
                    .min_w_0()
                    .truncate()
                    .child(text)
                    .tooltip(move |window, cx| Tooltip::new(usage_detail.clone()).build(window, cx))
            }))
            .child(div().flex_1())
            .child("enter send")
            .child("/ commands")
            .child("\u{2318}K models")
    }

    fn render_queue(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let queue = self.session.read(cx).queue();
        if queue.is_empty() {
            return None;
        }
        let can_clear = self
            .session
            .read(cx)
            .commands()
            .iter()
            .any(|command| command.name == "/clear-queue");
        let muted = cx.theme().muted_foreground;

        Some(
            v_flex()
                .gap_1()
                .px_3()
                .py_2()
                .rounded(cx.theme().radius)
                .border_1()
                .border_color(cx.theme().warning.opacity(0.4))
                .text_xs()
                .child(
                    h_flex()
                        .justify_between()
                        .items_center()
                        .child(
                            div()
                                .text_color(cx.theme().warning)
                                .child(format!("Queued prompts ({})", queue.len())),
                        )
                        .when(can_clear, |this| {
                            this.child(
                                Button::new("clear-queue")
                                    .ghost()
                                    .xsmall()
                                    .label("Clear queue")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.emit(Submitted("/clear-queue".into()));
                                    })),
                            )
                        }),
                )
                .child(
                    v_flex()
                        .id("queue")
                        .max_h(px(96.))
                        .overflow_y_scroll()
                        .children(queue.into_iter().enumerate().map(|(index, prompt)| {
                            let line = prompt.lines().next().unwrap_or_default();
                            div()
                                .flex_shrink_0()
                                .truncate()
                                .text_color(muted)
                                .child(format!("{}. {line}", index + 1))
                        })),
                ),
        )
    }

    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let suggestions = self.suggestions(cx);
        if suggestions.is_empty() {
            return None;
        }
        let selected = self.selected.min(suggestions.len() - 1);
        let theme = cx.theme().clone();
        let bright = cx.global::<Palette>().text_bright;

        Some(
            v_flex()
                .id("suggestions")
                .track_scroll(&self.suggestion_scroll)
                .max_h(px(220.))
                .overflow_y_scroll()
                .p_1()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.input)
                .bg(theme.popover)
                .text_sm()
                .children(suggestions.into_iter().enumerate().map(|(index, command)| {
                    h_flex()
                        .id(command.name)
                        .flex_shrink_0()
                        .gap_3()
                        .px_2()
                        .py_1()
                        .rounded(theme.radius)
                        .cursor_pointer()
                        .when(index == selected, |this| this.bg(theme.accent))
                        .hover(|style| style.bg(theme.accent))
                        .child(
                            div()
                                .w(px(120.))
                                .flex_shrink_0()
                                .font_family(theme.mono_font_family.clone())
                                .text_color(bright)
                                .child(command.name),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(command.description),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.complete(command.name, window, cx);
                        }))
                })),
        )
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let theme = cx.theme().clone();
        let surface = cx.global::<Palette>().card;

        let prompt_box = v_flex()
            .w_full()
            .gap_1()
            .p_2()
            .rounded(theme.radius_lg)
            .border_1()
            .border_color(if focused {
                theme.muted_foreground.opacity(0.6)
            } else {
                theme.border
            })
            .bg(surface)
            // Captured before the input sees them, and only consumed
            // while suggestions are showing.
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_selection(false, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_selection(true, cx);
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                this.accept(false, window, cx);
            }))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if !action.shift && !action.secondary {
                    this.accept(true, window, cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if !this.suggestions(cx).is_empty() {
                    this.dismissed = true;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .child(Textarea::new(&self.input).appearance(false))
            .child(self.render_toolbar(cx));

        div()
            .flex()
            .flex_shrink_0()
            .justify_center()
            .w_full()
            .px_6()
            .pt_2()
            .pb_4()
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(COLUMN_WIDTH))
                    .min_w_0()
                    .gap_2()
                    .children(self.render_status(cx))
                    .children(self.render_queue(cx))
                    .children(self.render_suggestions(cx))
                    .child(prompt_box)
                    .child(self.render_hints(cx)),
            )
    }
}

/// `12345` as `12.3k`.
fn compact(value: u64) -> String {
    match value {
        0..1_000 => value.to_string(),
        1_000..1_000_000 => format!("{:.1}k", value as f64 / 1_000.),
        _ => format!("{:.1}M", value as f64 / 1_000_000.),
    }
}

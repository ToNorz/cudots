//! The conversation transcript.

use std::rc::Rc;

use app::{EntryKind, Session};
use gpui_kit::base::SelectableText;
use gpui_kit::component::{
    clipboard::Clipboard,
    h_flex,
    message_scroller::{MessageScroller, MessageScrollerState},
    text::TextView,
    v_flex, ActiveTheme as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::dots::dot;
use crate::theme::Palette;

/// Widest the conversation and the prompt box grow.
pub const COLUMN_WIDTH: f32 = 780.;

/// Longest tool, system or error text drawn at once. Copying keeps all of it.
const MAX_PLAIN_BYTES: usize = 12_000;

#[derive(PartialEq)]
struct Row {
    kind: EntryKind,
    content: SharedString,
    timestamp: SharedString,
}

pub struct Chat {
    session: Entity<Session>,
    rows: Vec<Rc<Row>>,
    scroller: Entity<MessageScrollerState>,
    /// Set once the user has sent something.
    started: bool,
}

impl Chat {
    pub fn new(session: Entity<Session>, cx: &mut Context<Self>) -> Self {
        // The scroller follows the newest row until the user scrolls up.
        let scroller = cx.new(|cx| MessageScrollerState::new(0, cx));
        cx.observe(&session, |this, _, cx| this.sync(cx)).detach();
        let mut this = Self {
            session,
            rows: Vec::new(),
            scroller,
            started: false,
        };
        this.sync(cx);
        this
    }

    /// True until there is a conversation to show. Startup notices alone do
    /// not count.
    pub fn is_fresh(&self) -> bool {
        self.rows.is_empty()
            || (!self.started && self.rows.iter().all(|row| row.kind == EntryKind::System))
    }

    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.started = true;
        self.scroller
            .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        cx.notify();
    }

    /// Copies changed entries and tells the list which rows to measure again.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let entries = self.session.read(cx).entries();
        let old_len = self.rows.len();
        let new_len = entries.len();
        let mut changed = Vec::new();

        for (index, entry) in entries.iter().enumerate() {
            let same = self.rows.get(index).is_some_and(|row| {
                row.kind == entry.kind
                    && row.content.as_ref() == entry.content
                    && row.timestamp.as_ref() == entry.timestamp
            });
            if same {
                continue;
            }
            let row = Rc::new(Row {
                kind: entry.kind,
                content: entry.content.clone().into(),
                timestamp: entry.timestamp.clone().into(),
            });
            if index < old_len {
                self.rows[index] = row;
                changed.push(index);
            } else {
                self.rows.push(row);
            }
        }
        self.rows.truncate(new_len);

        if new_len == old_len && changed.is_empty() {
            return;
        }
        self.scroller.update(cx, |scroller, cx| {
            if new_len < old_len {
                scroller.reset(new_len, cx);
                return;
            }
            for index in changed {
                scroller.remeasure_items(index..index + 1, cx);
            }
            if new_len > old_len {
                scroller.append(new_len - old_len, cx);
            }
        });
        cx.notify();
    }
}

impl Render for Chat {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let chat = cx.entity().downgrade();
        MessageScroller::new("transcript", self.scroller.clone(), move |index, _, cx| {
            let row = chat
                .upgrade()
                .and_then(|chat| chat.read(cx).rows.get(index).cloned());
            match row {
                Some(row) => {
                    let content = render_row(index, &row, cx);
                    column(threaded(row.kind, content, cx).into_any_element()).into_any_element()
                }
                None => div().into_any_element(),
            }
        })
        .with_row_style(StyleRefinement::default().px_6().pb_0().pt_0())
        .size_full()
    }
}

/// Centers content in the reading column.
fn column(content: AnyElement) -> Div {
    div().w_full().flex().justify_center().child(
        div()
            .w_full()
            .max_w(px(COLUMN_WIDTH))
            .min_w_0()
            .child(content),
    )
}

/// Puts an entry on the thread: a line down the left with a dot whose look
/// says what kind of entry it is.
fn threaded(kind: EntryKind, content: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    let palette = *cx.global::<Palette>();
    let mark = match kind {
        EntryKind::User => dot(9., theme.primary),
        EntryKind::Assistant => dot(9., theme.background)
            .border_1()
            .border_color(palette.text_bright),
        EntryKind::Tool => dot(5., theme.muted_foreground),
        EntryKind::System => dot(5., palette.text_dim.opacity(0.6)),
        EntryKind::Queued => dot(9., theme.warning),
        EntryKind::Error => dot(9., theme.danger),
    };

    h_flex()
        .w_full()
        .items_stretch()
        .gap_3()
        .child(
            div()
                .relative()
                .w(px(11.))
                .flex_shrink_0()
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(px(5.))
                        .w(px(1.))
                        .bg(palette.border_muted),
                )
                // Centered on the first line of text.
                .child(
                    div()
                        .absolute()
                        .top(px(10.))
                        .left_0()
                        .w(px(11.))
                        .h(px(11.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark),
                ),
        )
        .child(div().flex_1().min_w_0().py_1p5().child(content))
}

/// Splits the session's trailing metrics line from a reply.
fn split_metrics(content: &str) -> (&str, Option<&str>) {
    match content.rsplit_once("\n\n  [metrics] ") {
        Some((body, metrics)) if !metrics.contains('\n') => (body, Some(metrics)),
        _ => (content, None),
    }
}

fn render_row(index: usize, row: &Row, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let palette = *cx.global::<Palette>();
    let copy = |value: SharedString| {
        Clipboard::new(("copy-entry", index))
            .value(value)
            .tooltip("Copy message")
    };
    let plain = || SelectableText::new(("entry-text", index), clipped(&row.content));
    let time = || {
        div()
            .text_xs()
            .text_color(palette.text_dim)
            .child(row.timestamp.clone())
    };

    match row.kind {
        EntryKind::User => h_flex()
            .group("message")
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.text_bright)
            .child(div().flex_1().min_w_0().child(plain()))
            .child(
                div()
                    .invisible()
                    .group_hover("message", |style| style.visible())
                    .child(copy(row.content.clone())),
            )
            .into_any_element(),
        EntryKind::Assistant => {
            let (body, metrics) = split_metrics(&row.content);
            let body: SharedString = body.to_string().into();
            div()
                .group("message")
                .w_full()
                .min_w_0()
                .child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .text_color(palette.text_main)
                        .child(
                            TextView::markdown(("assistant", index), body.clone())
                                .selectable(true)
                                // Links come from the model: only open web and mail ones.
                                .on_link_click(|url, _, _, cx| {
                                    let lower = url.to_ascii_lowercase();
                                    if ["https://", "http://", "mailto:"]
                                        .iter()
                                        .any(|scheme| lower.starts_with(scheme))
                                    {
                                        cx.open_url(url);
                                    }
                                })
                                .code_block_actions(|block, _, _| {
                                    let code = block.code();
                                    // Keyed by content so each block keeps its own "copied" mark.
                                    Clipboard::new(SharedString::from(format!(
                                        "copy-code-{}",
                                        hash(&code)
                                    )))
                                    .value(code)
                                    .tooltip("Copy code")
                                }),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(copy(body))
                                .children(metrics.map(|metrics| {
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(palette.text_dim)
                                        .child(metrics.to_string())
                                }))
                                .child(
                                    time()
                                        .invisible()
                                        .group_hover("message", |style| style.visible()),
                                ),
                        ),
                )
                .into_any_element()
        }
        EntryKind::Tool => div()
            .w_full()
            .min_w_0()
            .pt_0p5()
            .text_xs()
            .font_family(theme.mono_font_family.clone())
            .text_color(theme.muted_foreground)
            .child(plain())
            .into_any_element(),
        EntryKind::System => h_flex()
            .group("message")
            .w_full()
            .min_w_0()
            .items_start()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pt_0p5()
                    .text_xs()
                    // Command output relies on aligned columns.
                    .font_family(theme.mono_font_family.clone())
                    .text_color(theme.muted_foreground)
                    .child(plain()),
            )
            .child(
                div()
                    .invisible()
                    .group_hover("message", |style| style.visible())
                    .child(copy(row.content.clone())),
            )
            .into_any_element(),
        EntryKind::Queued | EntryKind::Error => {
            let queued = row.kind == EntryKind::Queued;
            let color = if queued { theme.warning } else { theme.danger };
            h_flex()
                .w_full()
                .min_w_0()
                .items_start()
                .gap_2()
                .text_sm()
                .child(div().flex_1().min_w_0().text_color(color).child(plain()))
                .when(!queued, |this| this.child(copy(row.content.clone())))
                .into_any_element()
        }
    }
}

fn hash(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

fn clipped(text: &SharedString) -> SharedString {
    if text.len() <= MAX_PLAIN_BYTES {
        return text.clone();
    }
    let mut end = MAX_PLAIN_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!(
        "{}\n... {} more bytes not shown",
        &text[..end],
        text.len() - end
    )
    .into()
}

#[cfg(test)]
mod tests {
    use super::split_metrics;

    #[test]
    fn metrics_line_is_split_from_the_reply() {
        assert_eq!(
            split_metrics("Done.\n\n  [metrics] tokens: 3"),
            ("Done.", Some("tokens: 3"))
        );
        assert_eq!(split_metrics("Done."), ("Done.", None));
    }
}

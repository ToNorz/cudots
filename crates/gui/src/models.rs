//! The model picker dialog.

use app::{ModelOption, Session};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState, MoveDown, MoveUp},
    scroll::ScrollableElement as _,
    spinner::Spinner,
    v_flex, ActiveTheme as _, Icon, IconName, Sizable as _, WindowExt as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::Palette;

const ROW_HEIGHT: f32 = 44.;

struct ModelPicker {
    session: Entity<Session>,
    filter: Entity<InputState>,
    /// Indices into `Session::models` that match the filter.
    matches: Vec<usize>,
    selected: usize,
    error: Option<SharedString>,
    scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

pub fn open(session: Entity<Session>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    session.update(cx, |session, cx| {
        if !session.is_loading_models() {
            session.refresh_models();
            cx.notify();
        }
    });
    let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter models"));
    let view = cx.new(|cx| {
        let subscriptions = vec![
            cx.subscribe_in(
                &filter,
                window,
                |this: &mut ModelPicker, _, event, window, cx| match event {
                    InputEvent::Change => {
                        this.selected = 0;
                        this.refilter(cx);
                        this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    InputEvent::PressEnter { .. } => this.choose(this.selected, window, cx),
                    _ => {}
                },
            ),
            cx.observe(&session, |this: &mut ModelPicker, _, cx| this.refilter(cx)),
        ];
        let mut picker = ModelPicker {
            session: session.clone(),
            filter: filter.clone(),
            matches: Vec::new(),
            selected: 0,
            error: None,
            scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        picker.refilter(cx);
        picker
    });

    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("Switch model")
            .w(px(580.))
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
    filter.update(cx, |filter, cx| filter.focus(window, cx));
}

impl ModelPicker {
    /// Every word of the filter must appear in the provider, id or label.
    fn refilter(&mut self, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).value().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        self.matches = self
            .session
            .read(cx)
            .models()
            .iter()
            .enumerate()
            .filter(|(_, model)| {
                let text =
                    format!("{} {} {}", model.provider, model.model_id, model.label).to_lowercase();
                words.iter().all(|word| text.contains(word))
            })
            .map(|(index, _)| index)
            .collect();
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        cx.notify();
    }

    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let count = self.matches.len();
        if count == 0 {
            return;
        }
        self.selected = if down {
            (self.selected + 1) % count
        } else {
            (self.selected + count - 1) % count
        };
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.stop_propagation();
        cx.notify();
    }

    fn choose(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(model) = self
            .matches
            .get(row)
            .and_then(|&index| self.session.read(cx).models().get(index))
            .cloned()
        else {
            return;
        };
        let result = self.session.update(cx, |session, cx| {
            let result = session.select_model(&model.provider, &model.model_id);
            cx.notify();
            result
        });
        match result {
            Ok(()) => window.close_dialog(cx),
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let session = self.session.read(cx);
        let Some(model): Option<ModelOption> = self
            .matches
            .get(row)
            .and_then(|&index| session.models().get(index))
            .cloned()
        else {
            return div().h(px(ROW_HEIGHT)).into_any_element();
        };
        let active = session.model() == model.model_id;
        let theme = cx.theme();
        let bright = cx.global::<Palette>().text_bright;

        h_flex()
            .id(("model", row))
            .w_full()
            .h(px(ROW_HEIGHT))
            .items_center()
            .gap_2()
            .px_2()
            .rounded(theme.radius)
            .cursor_pointer()
            .when(row == self.selected, |this| this.bg(theme.accent))
            .hover(|style| style.bg(theme.accent))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(bright)
                            .child(model.label.clone()),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} / {}", model.provider, model.model_id)),
                    ),
            )
            .when(active, |this| {
                this.child(Icon::new(IconName::Check).small().text_color(theme.success))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.choose(row, window, cx)))
            .into_any_element()
    }
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let session = self.session.read(cx);
        let loading = session.is_loading_models();
        let note: SharedString = session.models_note().to_string().into();
        let total = session.models().len();
        let muted = cx.theme().muted_foreground;
        let count = self.matches.len();

        v_flex()
            .gap_2()
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.step(false, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.step(true, cx)))
            .child(Input::new(&self.filter).cleanable(true))
            .child(
                h_flex()
                    .items_center()
                    .gap_2()
                    .text_xs()
                    .text_color(muted)
                    .when(loading, |this| this.child(Spinner::new().small()))
                    .child(div().flex_1().min_w_0().child(if loading {
                        "Loading models...".to_string()
                    } else {
                        format!("{count} of {total} models")
                    }))
                    .child(
                        Button::new("refresh-models")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .label("Refresh")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.session.update(cx, |session, cx| {
                                    session.refresh_models();
                                    cx.notify();
                                });
                            })),
                    ),
            )
            .when(!note.is_empty(), |this| {
                this.child(div().text_xs().text_color(cx.theme().warning).child(note))
            })
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .child(
                div()
                    .relative()
                    .h(px(ROW_HEIGHT * 8.))
                    .w_full()
                    .child(
                        uniform_list(
                            "models",
                            count,
                            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                                range
                                    .map(|row| this.render_row(row, cx))
                                    .collect::<Vec<_>>()
                            }),
                        )
                        .track_scroll(&self.scroll)
                        .size_full(),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

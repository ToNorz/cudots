//! The API key dialog. Keys are only ever handed to `Session::set_api_key`.

use app::{Session, PROVIDERS};
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex, ActiveTheme as _, IconName, Selectable as _, Sizable as _, WindowExt as _,
};
use gpui_kit::*;

struct KeySetup {
    session: Entity<Session>,
    input: Entity<InputState>,
    provider: usize,
    error: Option<SharedString>,
    _subscription: Subscription,
}

/// Opens the dialog, optionally with a provider already chosen.
pub fn open(session: Entity<Session>, provider: Option<&str>, window: &mut Window, cx: &mut App) {
    if window.has_active_dialog(cx) {
        return;
    }
    let wanted = provider.map(str::to_owned).unwrap_or_else(|| {
        // Default to the provider in use, if any.
        let name = session.read(cx).provider_name().to_lowercase();
        PROVIDERS
            .iter()
            .find(|choice| name.contains(choice.id))
            .map_or_else(String::new, |choice| choice.id.to_string())
    });
    let provider = PROVIDERS
        .iter()
        .position(|choice| choice.id.eq_ignore_ascii_case(&wanted))
        .unwrap_or(0);

    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .masked(true)
            .placeholder("Paste your API key")
    });
    let view = cx.new(|cx| KeySetup {
        session,
        _subscription: cx.subscribe_in(
            &input,
            window,
            |this: &mut KeySetup, _, event, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save(window, cx),
                InputEvent::Change => {
                    this.error = None;
                    cx.notify();
                }
                _ => {}
            },
        ),
        input: input.clone(),
        provider,
        error: None,
    });

    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .title("API key setup")
            .w(px(560.))
            .overlay_closable(false)
            // Enter in the input saves; it must not also close the dialog.
            .on_ok(|_, _, _| false)
            .child(view.clone())
    });
    input.update(cx, |input, cx| input.focus(window, cx));
}

impl KeySetup {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = self.input.read(cx).value().trim().to_string();
        if key.is_empty() {
            self.error = Some("Enter an API key first.".into());
            cx.notify();
            return;
        }
        let id = PROVIDERS[self.provider].id;
        let result = self.session.update(cx, |session, cx| {
            let result = session.set_api_key(id, &key);
            cx.notify();
            result
        });
        match result {
            Ok(()) => {
                self.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                window.close_dialog(cx);
            }
            Err(error) => {
                // Defensive: never show the key back, whatever the error says.
                self.error = Some(error.replace(&key, "[key]").into());
                cx.notify();
            }
        }
    }
}

impl Render for KeySetup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choice = &PROVIDERS[self.provider];
        let muted = cx.theme().muted_foreground;
        let url = choice.key_url;

        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(muted)
                    .child("Choose a provider, create a key on its website and paste it here."),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .children(PROVIDERS.iter().enumerate().map(|(index, choice)| {
                        let selected = index == self.provider;
                        let button = Button::new(choice.id)
                            .small()
                            .label(choice.name)
                            .selected(selected)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.provider != index {
                                    // A key belongs to one provider.
                                    this.input
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                }
                                this.provider = index;
                                this.error = None;
                                cx.notify();
                            }));
                        if selected {
                            button.primary()
                        } else {
                            button.outline()
                        }
                    })),
            )
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("Default model: {}", choice.default_model)),
                    )
                    .child(
                        Button::new("open-key-page")
                            .small()
                            .outline()
                            .icon(IconName::ExternalLink)
                            .label("Open key page")
                            .tooltip(url)
                            .on_click(move |_, _, cx| cx.open_url(url)),
                    ),
            )
            .child(Input::new(&self.input).mask_toggle())
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-key")
                            .ghost()
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("save-key")
                            .primary()
                            .label("Save key")
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

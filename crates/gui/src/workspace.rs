//! The main window: top bar, conversation and code graph.

use std::time::Duration;

use app::Session;
use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex,
    menu::{DropdownMenu as _, PopupMenuItem},
    resizable::{h_resizable, resizable_panel},
    v_flex, ActiveTheme as _, IconName, Selectable as _, Sizable as _, TitleBar,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::chat::Chat;
use crate::composer::{Composer, Submitted};
use crate::dots;
use crate::graph_panel::{self, GraphPanel};
use crate::sidebar::Sidebar;
use crate::theme::{self, Palette};
use crate::{keys, models, OpenKeys, OpenModels, ToggleGraph};

const POLL_INTERVAL: Duration = Duration::from_millis(30);

pub struct Workspace {
    session: Entity<Session>,
    project: SharedString,
    sidebar: Entity<Sidebar>,
    chat: Entity<Chat>,
    composer: Entity<Composer>,
    graph: Entity<GraphPanel>,
    show_graph: bool,
    theme: &'static str,
    /// The session's theme when last seen, to notice commands that change it.
    saved_theme: &'static str,
    focus: FocusHandle,
    _poll: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl Workspace {
    pub fn new(
        session: Entity<Session>,
        project: SharedString,
        sidebar: Entity<Sidebar>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chat = cx.new(|cx| Chat::new(session.clone(), cx));
        let composer = cx.new(|cx| Composer::new(session.clone(), window, cx));
        let graph = cx.new(|cx| GraphPanel::new(session.clone(), window, cx));

        let subscriptions = vec![
            cx.observe(&chat, |_, _, cx| cx.notify()),
            cx.observe(&session, |this, session, cx| {
                // A command may have changed the theme.
                let saved = theme::normalize(session.read(cx).theme());
                if saved != this.saved_theme {
                    this.saved_theme = saved;
                    this.theme = saved;
                    theme::apply(saved, cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&composer, window, |this, _, Submitted(text), window, cx| {
                this.submit(text, window, cx)
            }),
            cx.subscribe_in(
                &graph,
                window,
                |this, _, _: &graph_panel::Closed, window, cx| {
                    this.set_graph(false, window, cx);
                },
            ),
        ];

        let poll = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(POLL_INTERVAL).await;
            let alive = this.update(cx, |this, cx| {
                this.session.update(cx, |session, cx| {
                    if session.poll() {
                        cx.notify();
                    }
                });
            });
            if alive.is_err() {
                break;
            }
        });

        // Dialogs need the window root, which exists only after this returns.
        cx.defer_in(window, |this, window, cx| {
            this.composer
                .update(cx, |composer, cx| composer.focus(window, cx));
            if !this.session.read(cx).is_configured() {
                keys::open(this.session.clone(), None, window, cx);
            }
        });

        let theme = theme::normalize(session.read(cx).theme());
        Self {
            session,
            project,
            sidebar,
            chat,
            composer,
            graph,
            show_graph: false,
            theme,
            saved_theme: theme,
            focus: cx.focus_handle(),
            _poll: poll,
            _subscriptions: subscriptions,
        }
    }

    pub fn session(&self) -> &Entity<Session> {
        &self.session
    }

    /// Handles the commands that open part of the window, and sends the rest
    /// to the session.
    fn submit(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let mut words = text.split_whitespace();
        let command = words.next().unwrap_or_default();
        let argument = words.next();
        let more = words.next().is_some();
        match command {
            "/exit" | "/quit" | "/q" => cx.quit(),
            // Without a key, ask for it in the masked field. A full
            // `/key <provider> <key>` goes to the session, which masks it.
            "/key" | "/auth" | "/add-provider" | "/login" if !more => {
                keys::open(self.session.clone(), argument, window, cx);
            }
            "/dashboard" => self.set_graph(true, window, cx),
            "/model" if argument.is_none() => models::open(self.session.clone(), window, cx),
            _ => {
                self.session.update(cx, |session, cx| {
                    session.submit(text);
                    cx.notify();
                });
                self.chat.update(cx, |chat, cx| chat.scroll_to_end(cx));
            }
        }
    }

    fn set_graph(&mut self, show: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.show_graph = show;
        self.graph
            .update(cx, |graph, cx| graph.set_visible(show, window, cx));
        if !show {
            self.composer
                .update(cx, |composer, cx| composer.focus(window, cx));
        }
        cx.notify();
    }

    fn set_theme(&mut self, slug: &'static str, cx: &mut Context<Self>) {
        // The session reports each switch, so ignore the theme already in use.
        if slug == self.theme {
            return;
        }
        self.theme = slug;
        theme::apply(slug, cx);
        self.session.update(cx, |session, cx| {
            session.set_theme(slug);
            cx.notify();
        });
        cx.notify();
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let configured = self.session.read(cx).is_configured();
        let muted = cx.theme().muted_foreground;
        let bright = cx.global::<Palette>().text_bright;
        let current = self.theme;
        let workspace = cx.entity().downgrade();
        let theme_icon = if current == "day" {
            IconName::Sun
        } else {
            IconName::Moon
        };

        TitleBar::new().child(
            h_flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .pr_2()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(bright)
                        .child("cudots"),
                )
                .child(div().text_sm().text_color(muted).child("/"))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .text_color(muted)
                        .child(self.project.clone()),
                )
                .child(div().flex_1())
                .child(
                    title_bar_control().child(
                        Button::new("graph")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Network)
                            .label("graph")
                            .tooltip("Code graph (Cmd+G)")
                            .selected(self.show_graph)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.set_graph(!this.show_graph, window, cx);
                            })),
                    ),
                )
                .child(
                    title_bar_control().child(
                        Button::new("theme")
                            .ghost()
                            .xsmall()
                            .icon(theme_icon)
                            .tooltip("Theme")
                            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                                theme::THEMES.iter().fold(menu, |menu, &(slug, label)| {
                                    let workspace = workspace.clone();
                                    menu.item(
                                        PopupMenuItem::new(label)
                                            .checked(current == slug)
                                            .on_click(move |_, _, cx| {
                                                workspace
                                                    .update(cx, |this, cx| this.set_theme(slug, cx))
                                                    .ok();
                                            }),
                                    )
                                })
                            }),
                    ),
                )
                .child(title_bar_control().child({
                    let button = Button::new("keys")
                        .xsmall()
                        .icon(IconName::Settings)
                        .tooltip("Set up API keys (Cmd+,)")
                        .on_click(cx.listener(|this, _, window, cx| {
                            keys::open(this.session.clone(), None, window, cx);
                        }));
                    if configured {
                        button.ghost()
                    } else {
                        button.primary().label("add API key")
                    }
                })),
        )
    }
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let conversation = v_flex().size_full().min_w_0().min_h_0();
        let conversation = if self.chat.read(cx).is_fresh() {
            let folder: SharedString = self
                .sidebar
                .read(cx)
                .current()
                .map(|folder| folder.display().to_string())
                .unwrap_or_default()
                .into();
            let dim = cx.global::<Palette>().text_dim;
            conversation
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .justify_center()
                        .items_center()
                        .gap_6()
                        .child(dots::logo(cx))
                        .child(self.composer.clone()),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .px_4()
                        .py_2()
                        .text_xs()
                        .text_color(dim)
                        .child(folder),
                )
        } else {
            conversation
                .child(div().flex_1().min_h_0().pt_2().child(self.chat.clone()))
                .child(self.composer.clone())
        };

        v_flex()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &ToggleGraph, window, cx| {
                this.set_graph(!this.show_graph, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenModels, window, cx| {
                models::open(this.session.clone(), window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenKeys, window, cx| {
                keys::open(this.session.clone(), None, window, cx);
            }))
            .child(self.render_top_bar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .items_stretch()
                    .child(self.sidebar.clone())
                    .child(div().flex_1().min_w_0().h_full().map(|body| {
                        if self.show_graph {
                            body.child(
                                h_resizable("main")
                                    .child(resizable_panel().child(conversation))
                                    .child(
                                        resizable_panel()
                                            .size(px(480.))
                                            .size_range(px(300.)..px(900.))
                                            .child(self.graph.clone()),
                                    ),
                            )
                        } else {
                            body.child(conversation)
                        }
                    })),
            )
    }
}

/// A holder for controls in the title bar, so that pressing one neither drags
/// nor zooms the window.
fn title_bar_control() -> Div {
    div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

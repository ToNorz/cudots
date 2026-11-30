//! The window's content: the home screen or one open project.

use std::path::{Path, PathBuf};

use app::Status;
use gpui_kit::component::{
    button::Button, h_flex, v_flex, ActiveTheme as _, TitleBar, WindowExt as _,
};
use gpui_kit::*;

use crate::dots;
use crate::sidebar::{folder_name, ProjectEvent, Sidebar};
use crate::theme::{self, Palette};
use crate::workspace::Workspace;
use crate::OpenFolder;

pub struct Shell {
    sidebar: Entity<Sidebar>,
    /// `None` shows the home screen.
    workspace: Option<Entity<Workspace>>,
    /// Why the last folder could not be opened.
    error: Option<SharedString>,
    focus: FocusHandle,
    _subscription: Subscription,
}

impl Shell {
    pub fn new(folder: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let sidebar = cx.new(|_| Sidebar::new());
        let subscription = cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| {
            this.handle(event, window, cx)
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        window.set_window_title("Cudots");
        let shell = Self {
            sidebar,
            workspace: None,
            error: None,
            focus,
            _subscription: subscription,
        };
        if let Some(folder) = folder {
            // Dialogs need the window root, which exists only after this returns.
            cx.defer_in(window, move |this, window, cx| {
                this.open(&folder, window, cx)
            });
        }
        shell
    }

    fn handle(&mut self, event: &ProjectEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ProjectEvent::Pick => self.pick(window, cx),
            ProjectEvent::Open(folder) => self.request_open(folder.clone(), window, cx),
            ProjectEvent::Remove(folder) => {
                if let Err(error) = app::forget_project(folder) {
                    self.error = Some(format!("Could not update the list: {error}").into());
                }
                self.refresh_sidebar(cx);
                cx.notify();
            }
        }
    }

    /// Asks for a folder with the system dialog.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = paths.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(Ok(Some(paths))) => {
                    if let Some(folder) = paths.into_iter().next() {
                        this.request_open(folder, window, cx);
                    }
                }
                // Cancelled.
                Ok(Ok(None)) | Err(_) => {}
                Ok(Err(error)) => {
                    this.error = Some(format!("Could not show the folder dialog: {error}").into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a folder, asking first if that would stop unfinished work.
    fn request_open(&mut self, folder: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_open(&folder, cx) {
            return;
        }
        let busy = self.workspace.as_ref().is_some_and(|workspace| {
            let session = workspace.read(cx).session().read(cx);
            session.status() != Status::Idle || !session.queue().is_empty()
        });
        if !busy {
            self.open(&folder, window, cx);
            return;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "Stop the current work?",
            Some("Switching projects ends this conversation, including queued prompts."),
            &["Switch project", "Cancel"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(0) {
                this.update_in(cx, |this, window, cx| this.open(&folder, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn is_open(&self, folder: &Path, cx: &App) -> bool {
        self.sidebar
            .read(cx)
            .current()
            .is_some_and(|current| folder.canonicalize().is_ok_and(|folder| folder == current))
    }

    /// Replaces the open project. On failure the current one stays.
    fn open(&mut self, folder: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let (root, session) = match open_session(folder) {
            Ok(opened) => opened,
            Err(error) => {
                let message = format!("Could not open '{}': {error:#}", folder.display());
                if self.workspace.is_some() {
                    window.push_notification(message.clone(), cx);
                }
                self.error = Some(message.into());
                cx.notify();
                return;
            }
        };
        window.close_all_dialogs(cx);
        self.error = app::remember_project(&root)
            .err()
            .map(|error| format!("Could not save the project list: {error}").into());
        let name = folder_name(&root);
        window.set_window_title(&format!("Cudots - {name}"));
        theme::apply(session.theme(), cx);
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.refresh(Some(root), cx));
        let sidebar = self.sidebar.clone();
        let session = cx.new(|_| session);
        self.workspace =
            Some(cx.new(|cx| Workspace::new(session, name.into(), sidebar, window, cx)));
        cx.notify();
    }

    fn refresh_sidebar(&self, cx: &mut Context<Self>) {
        self.sidebar.update(cx, |sidebar, cx| {
            let current = sidebar.current().map(Path::to_path_buf);
            sidebar.refresh(current, cx);
        });
    }

    fn render_home(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let palette = *cx.global::<Palette>();
        let projects = self.sidebar.read(cx).projects().to_vec();

        let rows = projects
            .into_iter()
            .take(5)
            .enumerate()
            .map(|(index, folder)| {
                let name = folder_name(&folder);
                let path: SharedString = folder.display().to_string().into();
                h_flex()
                    .id(("recent", index))
                    .w_full()
                    .items_center()
                    .gap_4()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .text_sm()
                    .hover(|style| style.bg(theme.accent))
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(relative(0.4))
                            .truncate()
                            .text_color(palette.text_bright)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(palette.text_dim)
                            .child(path),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.request_open(folder.clone(), window, cx);
                    }))
            })
            .collect::<Vec<_>>();

        v_flex()
            .id("home")
            .flex_1()
            .h_full()
            .min_w_0()
            .overflow_y_scroll()
            .items_center()
            .justify_center()
            .gap_3()
            .px_6()
            .child(dots::logo(cx))
            .child(
                Button::new("home-open-folder")
                    .outline()
                    .label("open folder  \u{2318}O")
                    .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx))),
            )
            .children(self.error.clone().map(|error| {
                div()
                    .max_w(px(480.))
                    .text_sm()
                    .text_color(theme.danger)
                    .child(error)
            }))
            .child(
                v_flex()
                    .w_full()
                    .max_w(px(480.))
                    .gap_2()
                    .pt_4()
                    .children(rows),
            )
    }
}

fn open_session(folder: &Path) -> anyhow::Result<(PathBuf, app::Session)> {
    // Resolve before opening: `Session::open` changes the current directory.
    let root = folder.canonicalize()?;
    anyhow::ensure!(root.is_dir(), "{} is not a folder", root.display());
    let session = app::Session::open(&root)?;
    Ok((root, session))
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div()
            .size_full()
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenFolder, window, cx| this.pick(window, cx)));

        if let Some(workspace) = &self.workspace {
            return root.child(workspace.clone());
        }

        let bright = cx.global::<Palette>().text_bright;
        root.child(
            v_flex()
                .size_full()
                .child(
                    TitleBar::new().child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(bright)
                            .child("cudots"),
                    ),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .child(self.sidebar.clone())
                        .child(self.render_home(cx)),
                ),
        )
    }
}

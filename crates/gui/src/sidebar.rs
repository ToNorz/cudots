//! The project list on the left.

use std::path::{Path, PathBuf};

use gpui_kit::component::{
    button::{Button, ButtonVariants as _},
    h_flex, v_flex, ActiveTheme as _, IconName, Sizable as _,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::dots;
use crate::theme::Palette;

const WIDTH: f32 = 200.;

/// What the user asked for in a list of projects.
pub enum ProjectEvent {
    /// Choose a folder with the system dialog.
    Pick,
    Open(PathBuf),
    Remove(PathBuf),
}

pub struct Sidebar {
    projects: Vec<PathBuf>,
    current: Option<PathBuf>,
}

impl EventEmitter<ProjectEvent> for Sidebar {}

impl Sidebar {
    pub fn new() -> Self {
        Self {
            projects: app::recent_projects(),
            current: None,
        }
    }

    pub fn projects(&self) -> &[PathBuf] {
        &self.projects
    }

    /// Reads the list again and marks the open project.
    pub fn refresh(&mut self, current: Option<PathBuf>, cx: &mut Context<Self>) {
        self.projects = app::recent_projects();
        self.current = current;
        cx.notify();
    }

    pub fn current(&self) -> Option<&Path> {
        self.current.as_deref()
    }
}

/// The last part of a path, or all of it for a root folder.
pub fn folder_name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| folder.display().to_string())
}

impl Render for Sidebar {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let palette = *cx.global::<Palette>();

        let rows = self
            .projects
            .iter()
            .enumerate()
            .map(|(index, folder)| {
                let name = folder_name(folder);
                let active = self.current.as_deref() == Some(folder.as_path());
                let open = folder.clone();
                let remove = folder.clone();

                h_flex()
                    .id(("project", index))
                    .group("project")
                    .w_full()
                    .flex_shrink_0()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1p5()
                    .rounded(theme.radius)
                    .cursor_pointer()
                    .when(active, |this| this.bg(theme.accent))
                    .hover(|style| style.bg(theme.accent))
                    .child(dots::dot(
                        6.,
                        if active { theme.primary } else { theme.border },
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_sm()
                            .text_color(if active {
                                palette.text_bright
                            } else {
                                palette.text_main
                            })
                            .child(name),
                    )
                    .when(!active, |this| {
                        this.child(
                            div()
                                .invisible()
                                .group_hover("project", |style| style.visible())
                                // Removing must not also open the row.
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .child(
                                    Button::new(("remove-project", index))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .tooltip("Remove from this list")
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            cx.stop_propagation();
                                            cx.emit(ProjectEvent::Remove(remove.clone()));
                                        })),
                                ),
                        )
                    })
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ProjectEvent::Open(open.clone()));
                    }))
            })
            .collect::<Vec<_>>();

        v_flex()
            .w(px(WIDTH))
            .h_full()
            .flex_shrink_0()
            .gap_2()
            .p_2()
            .border_r_1()
            .border_color(palette.border_muted)
            .bg(theme.background)
            .child(
                Button::new("open-folder")
                    .ghost()
                    .small()
                    .w_full()
                    .label("+ open folder")
                    .tooltip("Open a project folder (Cmd+O)")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProjectEvent::Pick))),
            )
            .child(
                div()
                    .px_2()
                    .pt_2()
                    .text_xs()
                    .text_color(palette.text_dim)
                    .child("projects"),
            )
            .child(
                v_flex()
                    .id("projects")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap_0p5()
                    .children(rows),
            )
    }
}

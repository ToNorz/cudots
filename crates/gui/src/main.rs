//! `cudots`: the desktop window for Cudots. All application logic lives in
//! the `app` crate; this crate only draws it and forwards user input.

mod chat;
mod composer;
mod dots;
mod graph_panel;
mod keys;
mod models;
mod shell;
mod sidebar;
mod theme;
mod workspace;

use std::path::PathBuf;

use gpui_kit::component::{input, TitleBar};
use gpui_kit::*;

actions!(
    cudots,
    [Quit, OpenFolder, ToggleGraph, OpenModels, OpenKeys]
);

fn main() {
    // Without a folder argument the window starts on the home screen. Resolve
    // now, while the current directory is still the one used to launch.
    let folder = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .map(|folder| std::path::absolute(&folder).unwrap_or(folder));

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            setup_app(cx);
            theme::apply(&app::saved_theme(), cx);

            let options = window_options(size(px(1240.), px(820.)), cx);
            gpui_kit::open_window(options, cx, |window, cx| {
                cx.new(|cx| shell::Shell::new(folder, window, cx))
            })
            .expect("failed to open window");
            cx.activate(true);
        });
}

fn window_options(window_size: Size<Pixels>, cx: &mut App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, window_size, cx)),
        window_min_size: Some(size(px(620.), px(300.))),
        ..TitleBar::window_options()
    }
}

/// Library setup, the menu bar and the application-wide shortcuts.
fn setup_app(cx: &mut App) {
    gpui_kit::init(cx);

    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", Quit, None),
        KeyBinding::new("cmd-o", OpenFolder, None),
        KeyBinding::new("cmd-g", ToggleGraph, None),
        KeyBinding::new("cmd-k", OpenModels, None),
        KeyBinding::new("cmd-,", OpenKeys, None),
    ]);
    cx.set_menus([
        Menu::new("Cudots").items([
            MenuItem::action("API Keys...", OpenKeys),
            MenuItem::separator(),
            MenuItem::action("Quit Cudots", Quit),
        ]),
        Menu::new("File").items([MenuItem::action("Open Folder...", OpenFolder)]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", input::Undo, OsAction::Undo),
            MenuItem::os_action("Redo", input::Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", input::Cut, OsAction::Cut),
            MenuItem::os_action("Copy", input::Copy, OsAction::Copy),
            MenuItem::os_action("Paste", input::Paste, OsAction::Paste),
            MenuItem::os_action("Select All", input::SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("View").items([
            MenuItem::action("Switch Model...", OpenModels),
            MenuItem::action("Code Graph", ToggleGraph),
        ]),
    ]);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

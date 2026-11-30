//! The Night, Day and Taffy themes.

use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{px, rgb, App, Global, Hsla};

pub const THEMES: &[(&str, &str)] = &[("night", "Night"), ("day", "Day"), ("taffy", "Taffy")];

/// Colors that the component theme has no field for.
#[derive(Clone, Copy)]
pub struct Palette {
    /// Cards and the side panel.
    pub card: Hsla,
    pub text_main: Hsla,
    pub text_dim: Hsla,
    pub text_bright: Hsla,
    pub border_muted: Hsla,
    /// Accent for the assistant's name and active marks.
    pub accent_text: Hsla,
}

impl Global for Palette {}

/// The slug of a known theme; unknown values resolve to Night.
pub fn normalize(slug: &str) -> &'static str {
    THEMES
        .iter()
        .find(|(known, _)| *known == slug)
        .map_or("night", |(known, _)| known)
}

struct Colors {
    background: u32,
    card: u32,
    surface: u32,
    hover: u32,
    text_main: u32,
    text_muted: u32,
    text_dim: u32,
    text_bright: u32,
    border: u32,
    border_muted: u32,
    primary: u32,
    primary_dark: u32,
    primary_darker: u32,
    on_primary: u32,
    accent_text: u32,
    success: u32,
    error: u32,
    warning: u32,
    info: u32,
}

const NIGHT: Colors = Colors {
    background: 0x0a0a0a,
    card: 0x141414,
    surface: 0x101010,
    hover: 0x1f1f1f,
    text_main: 0xc4c4c4,
    text_muted: 0x808080,
    text_dim: 0x5c5c5c,
    text_bright: 0xeeeeee,
    border: 0x2e2e2e,
    border_muted: 0x1c1c1c,
    primary: 0xeeeeee,
    primary_dark: 0xd4d4d4,
    primary_darker: 0xb8b8b8,
    on_primary: 0x0a0a0a,
    accent_text: 0xeeeeee,
    success: 0x7fb88f,
    error: 0xe06c75,
    warning: 0xd5a65c,
    info: 0x7a9ec2,
};

const DAY: Colors = Colors {
    background: 0xfdfdfd,
    card: 0xf3f3f3,
    surface: 0xf8f8f8,
    hover: 0xe9e9e9,
    text_main: 0x333333,
    text_muted: 0x6e6e6e,
    text_dim: 0x949494,
    text_bright: 0x111111,
    border: 0xd6d6d6,
    border_muted: 0xe8e8e8,
    primary: 0x171717,
    primary_dark: 0x2e2e2e,
    primary_darker: 0x454545,
    on_primary: 0xfdfdfd,
    accent_text: 0x171717,
    success: 0x2f7d4a,
    error: 0xc0394b,
    warning: 0x946a12,
    info: 0x33689a,
};

const TAFFY: Colors = Colors {
    primary: 0xf569a3,
    primary_dark: 0xff7db3,
    primary_darker: 0xea4a8c,
    on_primary: 0x1a0710,
    accent_text: 0xff8abb,
    ..NIGHT
};

/// Applies a theme to every window.
pub fn apply(slug: &str, cx: &mut App) {
    let slug = normalize(slug);
    let (colors, mode) = match slug {
        "day" => (DAY, ThemeMode::Light),
        "taffy" => (TAFFY, ThemeMode::Dark),
        _ => (NIGHT, ThemeMode::Dark),
    };
    let color = |value: u32| -> Hsla { rgb(value).into() };

    cx.set_global(Palette {
        card: color(colors.card),
        text_main: color(colors.text_main),
        text_dim: color(colors.text_dim),
        text_bright: color(colors.text_bright),
        border_muted: color(colors.border_muted),
        accent_text: color(colors.accent_text),
    });

    // Switching the mode loads that mode's defaults, so colors are set after it.
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.radius = px(6.);
        theme.radius_lg = px(10.);
        theme.font_size = px(14.);

        let background = color(colors.background);
        let card = color(colors.card);
        let surface = color(colors.surface);
        let hover = color(colors.hover);
        let text = color(colors.text_main);
        let bright = color(colors.text_bright);
        let muted_text = color(colors.text_muted);
        let border = color(colors.border);
        let border_muted = color(colors.border_muted);
        let primary = color(colors.primary);
        let primary_dark = color(colors.primary_dark);
        let primary_darker = color(colors.primary_darker);
        let on_primary = color(colors.on_primary);

        let c = &mut theme.colors;
        c.background = background;
        c.foreground = text;
        c.border = border_muted;
        c.input = border;
        c.ring = primary;
        c.caret = bright;
        c.selection = primary.opacity(0.3);

        c.muted = hover;
        c.muted_foreground = muted_text;
        c.accent = hover;
        c.accent_foreground = bright;
        c.popover = surface;
        c.popover_foreground = text;

        c.primary = primary;
        c.primary_hover = primary_dark;
        c.primary_active = primary_darker;
        c.primary_foreground = on_primary;
        c.button_primary = primary;
        c.button_primary_hover = primary_dark;
        c.button_primary_active = primary_darker;
        c.button_primary_foreground = on_primary;

        c.secondary = card;
        c.secondary_hover = hover;
        c.secondary_active = border_muted;
        c.secondary_foreground = bright;
        c.button_secondary = card;
        c.button_secondary_hover = hover;
        c.button_secondary_active = border_muted;
        c.button_secondary_foreground = bright;
        c.button = card;
        c.button_hover = hover;
        c.button_active = border_muted;
        c.button_foreground = bright;

        c.success = color(colors.success);
        c.success_foreground = background;
        c.danger = color(colors.error);
        c.danger_foreground = background;
        c.warning = color(colors.warning);
        c.warning_foreground = background;
        c.info = color(colors.info);
        c.info_foreground = background;
        c.link = color(colors.info);
        c.link_hover = color(colors.info);
        c.link_active = color(colors.info);

        c.list = background;
        c.list_hover = hover;
        c.list_active = hover;
        c.list_active_border = primary;
        c.title_bar = surface;
        c.title_bar_border = border_muted;
        c.scrollbar = background.opacity(0.);
        c.scrollbar_thumb = border.opacity(0.8);
        c.scrollbar_thumb_hover = muted_text;
        c.drag_border = primary;
    });
}

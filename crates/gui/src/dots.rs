//! The dot motif: the logo, status marks and the working indicator.

use std::time::Duration;

use gpui_kit::component::{h_flex, ActiveTheme as _};
use gpui_kit::*;

use crate::theme::Palette;

const LOGO_DOT: f32 = 5.;
const LOGO_GAP: f32 = 3.;

/// The letters of "cudots" on a grid five dots wide and seven high.
const LETTERS: [[&str; 7]; 6] = [
    [
        ".....", ".....", ".####", "#....", "#....", "#....", ".####",
    ],
    [
        ".....", ".....", "#...#", "#...#", "#...#", "#...#", ".####",
    ],
    [
        "....#", "....#", ".####", "#...#", "#...#", "#...#", ".####",
    ],
    [
        ".....", ".....", ".###.", "#...#", "#...#", "#...#", ".###.",
    ],
    [
        ".#...", ".#...", "####.", ".#...", ".#...", ".#...", "..##.",
    ],
    [
        ".....", ".....", ".####", "#....", ".###.", "....#", "####.",
    ],
];

pub fn dot(size: f32, color: Hsla) -> Div {
    div()
        .flex_shrink_0()
        .size(px(size))
        .rounded_full()
        .bg(color)
}

/// The product name drawn in dots, over a faint grid.
pub fn logo(cx: &App) -> Div {
    let palette = *cx.global::<Palette>();
    let unlit = palette.text_dim.opacity(0.1);

    h_flex()
        .gap(px(LOGO_DOT + LOGO_GAP))
        .children(LETTERS.iter().enumerate().map(|(index, letter)| {
            // "cu" is quieter than "dots".
            let lit = if index < 2 {
                cx.theme().muted_foreground
            } else {
                palette.text_bright
            };
            div()
                .flex()
                .flex_col()
                .gap(px(LOGO_GAP))
                .children(letter.iter().map(|row| {
                    div().flex().gap(px(LOGO_GAP)).children(
                        row.chars()
                            .map(|cell| dot(LOGO_DOT, if cell == '#' { lit } else { unlit })),
                    )
                }))
        }))
}

/// Three dots that light up in turn while the agent works.
pub fn working(cx: &App) -> impl IntoElement {
    let color = cx.theme().primary;
    let still = cx.reduce_motion();

    h_flex().gap_1().children((0..3).map(move |index| {
        let dot = dot(5., color);
        if still {
            return dot.into_any_element();
        }
        dot.with_animation(
            ("working", index as usize),
            Animation::new(Duration::from_millis(1100)).repeat(),
            move |dot, delta| {
                let phase = (delta - index as f32 * 0.18).rem_euclid(1.);
                let glow = (phase * std::f32::consts::PI).sin().max(0.);
                dot.opacity(0.2 + 0.8 * glow * glow)
            },
        )
        .into_any_element()
    }))
}

#[cfg(test)]
mod tests {
    use super::LETTERS;

    #[test]
    fn logo_letters_fill_their_grid() {
        for row in LETTERS.iter().flatten() {
            assert_eq!(row.len(), 5);
            assert!(row.chars().all(|cell| cell == '#' || cell == '.'));
        }
    }
}

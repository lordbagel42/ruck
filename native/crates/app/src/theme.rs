//! Slack's dark colours and the text styles, in one place.

use rune::{Color, Family, TextStyle};

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Geist-Variable.ttf"),
    include_bytes!("../assets/fonts/Geist-Italic-Variable.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Variable.ttf"),
];

/// An sRGB colour. Rune stores colours as linear light.
const fn hex(rgb: u32) -> Color {
    Color {
        r: linear((rgb >> 16) & 0xff),
        g: linear((rgb >> 8) & 0xff),
        b: linear(rgb & 0xff),
        a: 1.0,
    }
}

/// The sRGB transfer function. `powf` is not const, so `x^2.4` is the twelfth power of a fifth root.
const fn linear(byte: u32) -> f32 {
    let c = byte as f64 / 255.0;
    if c <= 0.04045 {
        return (c / 12.92) as f32;
    }
    let x = (c + 0.055) / 1.055;
    let mut root = 1.0;
    let mut step = 0;
    while step < 24 {
        root -= (root * root * root * root * root - x) / (5.0 * root * root * root * root);
        step += 1;
    }
    let cube = root * root * root;
    (cube * cube * cube * cube) as f32
}

/// White at an opacity, for borders and hover fills over any surface.
pub const fn white(a: f32) -> Color {
    Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a,
    }
}

pub const BG: Color = hex(0x1a1d21);
pub const SIDEBAR: Color = hex(0x121016);
pub const RAISED: Color = hex(0x222529);
pub const TEXT: Color = hex(0xd1d2d3);
pub const STRONG: Color = hex(0xf8f8f8);
pub const MUTED: Color = hex(0xababad);
pub const LINK: Color = hex(0x1d9bd1);
pub const SELECTED: Color = hex(0x1164a3);
pub const GREEN: Color = hex(0x007a5a);
pub const RED: Color = hex(0xe01e5a);
pub const ORANGE: Color = hex(0xe8912d);
pub const BORDER: Color = white(0.13);
pub const HOVER: Color = white(0.06);
pub const PRESS: Color = white(0.1);

/// Message text.
pub const BODY: TextStyle = style(15.0, 400.0, 22.0);
pub const BODY_BOLD: TextStyle = style(15.0, 700.0, 22.0);
pub const TITLE: TextStyle = style(18.0, 700.0, 24.0);
pub const LABEL: TextStyle = style(13.0, 400.0, 18.0);
pub const LABEL_BOLD: TextStyle = style(13.0, 700.0, 18.0);
pub const SMALL: TextStyle = style(12.0, 400.0, 16.0);
pub const CODE: TextStyle = TextStyle {
    family: Family::Mono,
    ..style(12.5, 400.0, 18.0)
};

const fn style(size: f32, weight: f32, line_height: f32) -> TextStyle {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line_height;
    style
}

/// Reads `#rrggbb` or a colour name that plugins use.
pub fn color(name: &str) -> Option<Color> {
    Some(match name {
        "muted" => MUTED,
        "red" => RED,
        "orange" => ORANGE,
        "green" => hex(0x2bac76),
        "blue" => LINK,
        _ => {
            let digits = name.trim_start_matches('#');
            if digits.len() != 6 {
                return None;
            }
            hex(u32::from_str_radix(digits, 16).ok()?)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_agrees_with_rune() {
        for rgb in [0x00_00_00, 0x1a_1d_21, 0x0b_0a_0c, 0xe0_1e_5a, 0xff_ff_ff] {
            let (ours, runes) = (hex(rgb), Color::srgb(rgb));
            for (a, b) in [(ours.r, runes.r), (ours.g, runes.g), (ours.b, runes.b)] {
                assert!((a - b).abs() < 1e-5, "{rgb:06x}: {a} is not {b}");
            }
        }
    }
}

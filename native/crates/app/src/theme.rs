//! Slack's dark colours and the text styles, in one place.

use rune::{Color, Family, TextStyle};

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Lato-Regular.ttf"),
    include_bytes!("../assets/fonts/Lato-Italic.ttf"),
    include_bytes!("../assets/fonts/Lato-Bold.ttf"),
    include_bytes!("../assets/fonts/Lato-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/Lato-Black.ttf"),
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

/// A colour at an opacity.
const fn alpha(color: Color, a: f32) -> Color {
    Color { a, ..color }
}

/// White at an opacity.
pub const fn white(a: f32) -> Color {
    Color {
        r: 1.0,
        g: 1.0,
        b: 1.0,
        a,
    }
}

// Slack's own names are in the comments. `native/scripts/slack-reference --dt_color` lists them.

/// `base-pry`: the page.
pub const BG: Color = hex(0x1a1d21);
/// `base-ter`: menus, dialogs, pills and hovered rows.
pub const RAISED: Color = hex(0x212428);
/// `content-pry`: names, titles and message text.
pub const TEXT: Color = hex(0xf8f8f8);
pub const STRONG: Color = TEXT;
/// `content-sec`: times, descriptions and icons.
pub const MUTED: Color = hex(0xb9babd);
/// `content-ter`: placeholders.
pub const FAINT: Color = hex(0x9a9b9e);
/// `content-hgl-1`.
pub const LINK: Color = hex(0x2ba5ce);
/// The row under the keyboard in menus and lists. The sidebar has its own, in `Chrome`.
pub const SELECTED: Color = hex(0x1164a3);
/// `base-inv-hgl-2`: primary buttons.
pub const GREEN: Color = hex(0x177e56);
/// `base-inv-imp`: danger buttons and badges.
pub const RED: Color = hex(0xd3305d);
pub const ORANGE: Color = hex(0xdea700);
/// `otl-ter`: dividers.
pub const BORDER: Color = alpha(hex(0x797c81), 0.3);
/// `otl-sec`: edges of inputs, menus and buttons.
pub const EDGE: Color = alpha(hex(0x797c81), 0.5);
/// `otl-pry`: edges of text inputs.
pub const INPUT_EDGE: Color = hex(0x797c81);
/// `base-inv-hgl-1`: checked boxes and the open tab in dialogs.
pub const ACCENT: Color = hex(0x0a77a7);
/// `base-pry-hover` and `base-pry-pressed`.
pub const HOVER: Color = alpha(hex(0xf8f8f8), 0.08);
pub const PRESS: Color = alpha(hex(0xf8f8f8), 0.18);
/// `content-imp`: the text of actions that destroy something.
pub const DANGER: Color = hex(0xe8_6a_8a);
/// What lies behind cards in a dialog.
pub const CANVAS: Color = hex(0x16_18_1b);
/// The dot of a person who is there.
pub const ACTIVE: Color = hex(0x3daa7c);
pub const YELLOW: Color = hex(0xecb22e);
/// What lies under a dialog.
pub const SCRIM: Color = alpha(hex(0x000000), 0.6);
pub const SHADOW: Color = alpha(hex(0x000000), 0.5);

/// The colours around the pages: the tab rail, the top bar and the sidebar. The user picks them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    pub name: &'static str,
    /// The window, with the rail and the top bar.
    pub window: Color,
    pub sidebar: Color,
    /// The open conversation in the sidebar and the text on it.
    pub selected: Color,
    pub on_selected: Color,
    /// Text of what is read. What waits for the user is `TEXT`.
    pub text: Color,
    pub badge: Color,
    pub on_badge: Color,
}

/// The first one is the default, as in Slack.
pub const CHROMES: &[Chrome] = &[Chrome {
    name: "Aubergine",
    window: hex(0x43_13_49),
    sidebar: hex(0x24_12_29),
    selected: hex(0x7d_39_86),
    on_selected: hex(0xef_e1_f5),
    text: alpha(hex(0xe3_ce_eb), 0.8),
    badge: hex(0xcf_a1_de),
    on_badge: hex(0x20_02_21),
}];

/// Titles and icons on the window and the sidebar.
pub const ON_CHROME: Color = TEXT;
pub const CHROME_HOVER: Color = white(0.1);
pub const CHROME_EDGE: Color = white(0.13);

/// Message text.
pub const BODY: TextStyle = style(15.0, 400.0, 22.0);
pub const BODY_BOLD: TextStyle = style(15.0, 700.0, 22.0);
/// An author's name.
pub const NAME: TextStyle = style(15.0, 900.0, 22.0);
pub const TITLE: TextStyle = style(18.0, 900.0, 24.0);
pub const DISPLAY: TextStyle = style(32.0, 900.0, 40.0);
pub const HEADING: TextStyle = style(22.0, 900.0, 28.0);
/// The label under a tab of the rail.
pub const TINY_BOLD: TextStyle = style(11.0, 700.0, 12.0);
pub const LABEL: TextStyle = style(13.0, 400.0, 18.0);
pub const LABEL_BOLD: TextStyle = style(13.0, 700.0, 18.0);
pub const SMALL: TextStyle = style(12.0, 400.0, 16.0);
pub const SMALL_BOLD: TextStyle = style(12.0, 700.0, 16.0);
pub const CODE: TextStyle = TextStyle {
    family: Family::Mono,
    ..style(12.0, 400.0, 18.0)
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
        "green" => ACTIVE,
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

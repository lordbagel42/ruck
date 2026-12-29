//! Slack's colours and the text styles, in one place.

use std::cell::Cell;
use std::sync::OnceLock;

use rune::{Color, Family, TextStyle};
use serde::{Deserialize, Serialize};

pub const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/Lato-Regular.ttf"),
    include_bytes!("../assets/fonts/Lato-Italic.ttf"),
    include_bytes!("../assets/fonts/Lato-Bold.ttf"),
    include_bytes!("../assets/fonts/Lato-BoldItalic.ttf"),
    include_bytes!("../assets/fonts/Lato-Black.ttf"),
    include_bytes!("../assets/fonts/GeistMono-Variable.ttf"),
];

/// An sRGB colour. Rune stores colours as linear light.
pub const fn hex(rgb: u32) -> Color {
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
pub const fn alpha(color: Color, a: f32) -> Color {
    Color { a, ..color }
}

/// White at an opacity.
pub const fn white(a: f32) -> Color {
    alpha(hex(0xff_ff_ff), a)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Dark,
    Light,
    /// What the system uses.
    System,
}

thread_local! {
    static NOW: Cell<&'static Palette> = const { Cell::new(&DARK) };
    static PAGE: Cell<&'static Palette> = const { Cell::new(&DARK) };
    static FOCUS: Cell<bool> = const { Cell::new(false) };
}

/// Uses the dark or the light colours from the next view on.
pub fn set_light(light: bool) {
    PAGE.set(if light { &LIGHT } else { &DARK });
    NOW.set(PAGE.get());
}

/// Uses the gray rail and sidebar of focus mode from the next view on.
pub fn set_focus(on: bool) {
    FOCUS.set(on);
}

pub fn is_focus() -> bool {
    FOCUS.get()
}

/// Whether the page is light, also inside [`Chrome::draw`], where the colours can be the others.
pub fn is_page_light() -> bool {
    std::ptr::eq(PAGE.get(), &LIGHT)
}

/// Draws a part on a dark list with the colours of the page.
pub fn as_page<R>(view: impl FnOnce() -> R) -> R {
    let list = NOW.replace(PAGE.get());
    let out = view();
    NOW.set(list);
    out
}

pub fn is_light() -> bool {
    std::ptr::eq(NOW.get(), &LIGHT)
}

/// Makes a function for each colour. It answers with the first value in dark mode and with the
/// second in light mode.
macro_rules! palette {
    ($($(#[$doc:meta])* $name:ident: $dark:expr, $light:expr;)*) => {
        struct Palette { $($name: Color,)* }
        static DARK: Palette = Palette { $($name: $dark,)* };
        static LIGHT: Palette = Palette { $($name: $light,)* };
        $($(#[$doc])* pub fn $name() -> Color { NOW.get().$name })*
    };
}

pub const INK: Color = hex(0x1d_1c_1d);

// Slack's own names are in the comments. `scripts/slack-reference --dt_color` lists them.
palette! {
    /// `base-pry`: the page.
    bg: hex(0x1a_1d_21), hex(0xff_ff_ff);
    /// `ctr-pry`: menus, dialogs and cards on the page.
    raised: hex(0x21_24_28), hex(0xff_ff_ff);
    /// `base-ter`: pills, and what lies behind cards.
    canvas: hex(0x21_24_28), hex(0xf8_f8_f8);
    /// `content-pry`: names, titles and message text.
    text: hex(0xf8_f8_f8), INK;
    /// `content-sec`: times, descriptions and icons.
    muted: hex(0xb9_ba_bd), hex(0x45_44_47);
    /// `content-ter`: placeholders.
    faint: hex(0x9a_9b_9e), hex(0x5e_5d_60);
    /// `content-hgl-1`.
    link: hex(0x2b_a5_ce), hex(0x12_64_a3);
    /// `sk_highlight`: the card of a chosen person.
    highlight: hex(0x1d_9b_d1), hex(0x12_64_a3);
    /// The row under the keyboard in menus and lists. The text on it is `on_color`.
    selected: hex(0x11_64_a3), hex(0x12_64_a3);
    /// The button of a huddle that runs, and the mark on its message.
    huddle: hex(0x25_9b_69), hex(0x00_7a_5a);
    /// The row of a huddle that runs.
    green_wash: hex(0x05_24_1b), hex(0xe3_ff_f3);
    huddle_badge: hex(0x8d_d2_b5), hex(0x00_7a_5a);
    on_huddle_badge: hex(0x05_24_1b), hex(0xff_ff_ff);
    /// Text on `selected`, `green`, `red` and `accent`.
    on_color: hex(0xf8_f8_f8), hex(0xff_ff_ff);
    /// `base-inv-hgl-1`: checked boxes and the open tab in dialogs.
    accent: hex(0x0a_77_a7), hex(0x12_64_a3);
    /// The pill for new messages.
    pill: hex(0x12_64_a3), hex(0x12_64_a3);
    /// `base-inv-hgl-2`: primary buttons.
    green: hex(0x17_7e_56), hex(0x00_7a_5a);
    /// `base-inv-imp`: danger buttons.
    red: hex(0xd3_30_5d), hex(0xe0_1e_5a);
    /// `content-imp`: the text of what destroys something.
    danger: hex(0xde_67_8a), hex(0xc0_13_43);
    /// What lies behind an icon in that colour.
    danger_wash: hex(0x30_00_05), alpha(hex(0xc0_13_43), 0.1);
    /// `content-hgl-3`: mentions of the user.
    orange: hex(0xde_a7_00), hex(0x6b_50_00);
    /// `base-hgl-1` and `base-hgl-3`: the backgrounds of coloured text.
    blue_wash: hex(0x00_1a_2d), hex(0xe3_f8_ff);
    yellow_wash: hex(0x2f_1e_00), hex(0xff_fa_e0);
    /// Behind the icon of an item of a list.
    list_plate: hex(0xc4_83_05), hex(0xc4_83_05);
    /// `surf-hgl-3`: the mark on what is late.
    late: hex(0x4d_2c_00), hex(0xff_f0_c2);
    /// `otl-hgl-3`: the edge of a warning.
    warning_edge: hex(0xd2_9c_00), hex(0xc7_96_00);
    /// `plt-horchata-0` in light mode: the introduction to work with other companies.
    hero: alpha(hex(0x4c_bf_9d), 0.1), hex(0xf4_ed_e4);
    /// A strip over the message box that warns.
    warning_wash: alpha(hex(0xe8_91_2d), 0.12), alpha(hex(0xe8_91_2d), 0.1);
    /// `otl-ter`: dividers.
    border: alpha(hex(0x79_7c_81), 0.3), alpha(hex(0x5e_5d_60), 0.13);
    /// `otl-sec`: edges of menus and buttons.
    edge: alpha(hex(0x79_7c_81), 0.5), alpha(hex(0x5e_5d_60), 0.45);
    /// `otl-pry`: edges of inputs.
    input_edge: hex(0x79_7c_81), hex(0x7c_7a_7f);
    /// `base-pry-hover` and `base-pry-pressed`.
    hover: alpha(hex(0xf8_f8_f8), 0.08), alpha(hex(0x45_44_47), 0.06);
    press: alpha(hex(0xf8_f8_f8), 0.18), alpha(hex(0x45_44_47), 0.13);
    /// `surf-pry` and `surf-sec`: fills of quiet parts, such as reactions.
    surface: alpha(hex(0xf8_f8_f8), 0.06), alpha(INK, 0.06);
    surface_strong: alpha(hex(0xf8_f8_f8), 0.25), alpha(INK, 0.15);
    /// The categories of the emoji picker.
    category: hex(0x81_83_85), hex(0x86_86_86);
    /// A button that cannot be pressed.
    off: hex(0x21_24_28), hex(0xea_ea_ea);
    /// `content-hgl-2`: the dot of a person who is there.
    active: hex(0x3d_aa_7c), hex(0x00_7a_5a);
    /// `plt-jade-70`, `plt-honeycomb-90` and `plt-flamingo-80`: how well something works.
    good: hex(0x63_c2_9a), hex(0x00_7a_5a);
    weak: hex(0xed_d1_99), hex(0x73_49_00);
    bad: hex(0xe6_a7_ba), hex(0x9e_0b_2e);
    yellow: hex(0xec_b2_2e), hex(0xec_b2_2e);
    /// The star of a starred conversation.
    star: hex(0xec_b2_2e), hex(0xaa_80_00);
    /// The edge of the message box.
    box_edge: hex(0x56_58_56), alpha(hex(0x5e_5d_60), 0.45);
    // The browser draws the checkbox of a reply, in its own colours.
    check_empty: hex(0x3b_3b_3b), hex(0xff_ff_ff);
    check_edge: hex(0x85_85_85), hex(0x76_76_76);
    check_fill: hex(0x99_c8_ff), hex(0x00_75_ff);
    check_mark: hex(0x1a_1d_21), hex(0xff_ff_ff);
    /// Selected text in a field.
    selection: alpha(hex(0x2b_a5_ce), 0.35), alpha(hex(0x12_64_a3), 0.25);
    /// Inline code.
    code: hex(0xe8_91_2d), hex(0xc0_13_43);
    /// The words of a snippet, from Slack's editor themes for the two modes.
    code_keyword: hex(0x00_a7_aa), hex(0x77_00_88);
    code_string: hex(0xe6_db_74), hex(0xaa_11_11);
    code_constant: hex(0xf3_9b_35), hex(0x22_11_99);
    code_number: hex(0xa0_6f_ca), hex(0x11_66_44);
    code_name: hex(0x98_e3_42), hex(0x00_00_ff);
    code_comment: hex(0x69_6d_70), hex(0xaa_55_00);
    code_operator: hex(0xfc_43_84), hex(0x11_77_00);
    /// `sk_primary_foreground`: the text of messages.
    body: hex(0xd1_d2_d3), INK;
    /// `sk_foreground_max`: times and small print in messages.
    time: hex(0xab_ab_ad), hex(0x61_60_61);
    /// `(edited)`.
    edited: hex(0x81_83_85), hex(0x86_86_86);
    /// Behind a mention of the user, whose text is `orange`.
    mention_wash: alpha(hex(0xa0_73_00), 0.18), alpha(hex(0xf2_c7_44), 0.2);
    /// `plt-grass-0`: a callout.
    callout: hex(0x15_22_03), hex(0xf4_ff_db);
    /// The same over `bg`, for cells that others move under.
    changed: hex(0x32_2d_1b), hex(0xfc_f4_da);
    /// Behind a mention of somebody else, whose text is `link`.
    link_wash: alpha(hex(0x03_66_96), 0.25), alpha(hex(0x1d_9b_d1), 0.1);
    /// The words that the reader looks for in a thread, and those in the message where they are.
    found: alpha(hex(0x2b_a5_ce), 0.45), alpha(hex(0x12_64_a3), 0.35);
    found_here: alpha(hex(0x2b_a5_ce), 0.7), alpha(hex(0x12_64_a3), 0.55);
    link_wash_hover: alpha(hex(0x1d_9b_d1), 0.2), alpha(hex(0x1d_9b_d1), 0.2);
    /// The row of a custom response of Slackbot.
    custom_wash: alpha(hex(0x1d_9b_d1), 0.1), alpha(hex(0x1d_9b_d1), 0.1);
    /// The row of a message that is pinned, saved or also sent to the channel.
    pinned: alpha(hex(0xf2_c7_44), 0.1), alpha(hex(0xf2_c7_44), 0.2);
    /// The row of a message that the user edits, and the light on one that they jumped to.
    edit_wash: alpha(hex(0xf2_c7_44), 0.2), alpha(hex(0xf2_c7_44), 0.2);
    /// The light on a message that the user just took back.
    unsent_wash: alpha(hex(0xd3_30_5d), 0.3), alpha(hex(0xe0_1e_5a), 0.2);
    /// The line above new messages.
    new_line: hex(0xde_4e_2b), hex(0xe0_1e_5a);
    /// What lies under a dialog.
    scrim: alpha(hex(0x00_00_00), 0.6), alpha(hex(0x00_00_00), 0.4);
    shadow: alpha(hex(0x00_00_00), 0.5), alpha(hex(0x00_00_00), 0.15);
}

/// The send button.
pub const SEND: Color = hex(0x00_7a_5a);
pub const SEND_HOVER: Color = hex(0x14_85_67);
/// The dot on a button that has news.
pub const DOT: Color = hex(0xe0_1e_5a);
/// A colour from its hue in degrees, and its saturation, lightness and opacity from 0 to 1.
pub fn hsl(hue: f32, saturation: f32, lightness: f32, seen: f32) -> Color {
    let reach = saturation * lightness.min(1.0 - lightness);
    let part = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        lightness - reach * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)
    };
    let byte = |n: f32| (part(n) * 255.0).round() as u32;
    alpha(hex(byte(0.0) << 16 | byte(8.0) << 8 | byte(4.0)), seen)
}

pub const WHITE: Color = hex(0xff_ff_ff);
pub const BLACK: Color = hex(0x1d_1c_1d);
/// Behind a mark on a picture.
pub const OVERLAY: Color = alpha(hex(0x1d_1c_1d), 0.65);
pub const CLEAR: Color = alpha(hex(0x00_00_00), 0.0);
/// Behind the emoji that the pointer is on, in turn.
pub const PASTELS: [Color; 6] = [
    alpha(hex(0x9b_df_58), 0.7),
    alpha(hex(0x95_d3_fe), 0.7),
    alpha(hex(0xf7_e9_22), 0.7),
    alpha(hex(0xee_a6_fc), 0.7),
    alpha(hex(0xff_d5_8f), 0.7),
    alpha(hex(0xd3_d1_ff), 0.7),
];

/// The colours around the pages: the tab rail, the top bar and the sidebar. The user picks them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chrome {
    /// The window, with the rail and the top bar, and what is on it.
    pub window: Color,
    pub on_window: Color,
    pub sidebar: Color,
    /// Titles in the sidebar, and what waits for the user.
    pub strong: Color,
    /// Text of what is read.
    pub text: Color,
    /// The open conversation in the sidebar and the text on it.
    pub selected: Color,
    pub on_selected: Color,
    pub badge: Color,
    pub on_badge: Color,
    /// The dot of a person who is there.
    pub presence: Color,
    /// The line under the open tab of a page.
    pub line: Color,
}

impl Chrome {
    /// The row under the pointer in the sidebar.
    pub fn hover(&self) -> Color {
        alpha(self.strong, 0.08)
    }

    pub fn edge(&self) -> Color {
        alpha(self.strong, 0.16)
    }

    /// Draws a list on the sidebar with the colours that one can read there, because it can be dark
    /// beside a light page.
    pub fn draw<R>(&self, view: impl FnOnce() -> R) -> R {
        let page = NOW.replace(if self.strong.g > 0.5 { &DARK } else { &LIGHT });
        let out = view();
        NOW.set(page);
        out
    }

    /// The fill of a quiet part on the window, from 0 to 1.
    pub fn plate(&self, strength: f32) -> Color {
        alpha(self.on_window, strength)
    }

    /// The fill of a button that is on: nearly white, with a breath of the window's colour.
    pub fn pressed(&self) -> Color {
        let most = self.window.r.max(self.window.g).max(self.window.b);
        if most < 0.01 || self.on_window.g < 0.5 {
            return self.plate(0.85);
        }
        let tint = |part: f32| 0.83 * (0.7 + 0.3 * part / most);
        Color {
            r: tint(self.window.r),
            g: tint(self.window.g),
            b: tint(self.window.b),
            a: 1.0,
        }
    }
}

/// A theme of the user's choice, for the light and the dark mode.
pub struct Look {
    pub name: &'static str,
    pub light: Chrome,
    pub dark: Chrome,
}

/// The corners of the cards that hold the page. As in Slack, they follow the windows of macOS 26.
pub fn card_radius() -> f32 {
    static RADIUS: OnceLock<f32> = OnceLock::new();
    *RADIUS.get_or_init(|| {
        let file = "/System/Library/CoreServices/SystemVersion.plist";
        let round = cfg!(target_os = "macos")
            && std::fs::read_to_string(file).is_ok_and(|text| has_round_windows(&text));
        if round { 12.0 } else { 6.0 }
    })
}

/// macOS calls itself 16 when it talks to an app that was built for an older one.
fn has_round_windows(plist: &str) -> bool {
    let version = plist.split("<key>ProductVersion</key>").nth(1);
    let version = version.and_then(|rest| rest.split("<string>").nth(1));
    let major = version.and_then(|rest| rest.split('.').next());
    major.is_some_and(|major| major.trim().parse().is_ok_and(|major: u32| major >= 16))
}

/// Makes the fill and the icon colour of each round plate in the create menu.
macro_rules! plates {
    ($($name:ident: $fill:expr, $ink:expr, $light_fill:expr, $light_ink:expr;)*) => {
        $(pub fn $name() -> [Color; 2] {
            if is_light() {
                [hex($light_fill), hex($light_ink)]
            } else {
                [hex($fill), hex($ink)]
            }
        })*
    };
}

// `plt-*-20` and `plt-*-90` in dark mode, `plt-*-5` and `plt-*-80` in light mode.
plates! {
    aubergine_plate: 0x5f_25_65, 0xe3_ce_eb, 0xf6_e4_ff, 0x61_1f_69;
    gray_plate: 0x32_35_38, 0xe0_e0_e0, 0xea_ea_ea, 0x33_31_33;
    jade_plate: 0x00_55_3d, 0xb0_e4_ce, 0xc3_f6_e0, 0x0e_67_4d;
    ocean_plate: 0x0b_43_79, 0xb0_d3_ed, 0xc2_e6_fd, 0x0b_4c_8c;
    honeycomb_plate: 0x7c_4c_00, 0xed_d1_99, 0xfd_e3_aa, 0x8e_5b_00;
    lagoon_plate: 0x00_2f_4b, 0x87_cc_e3, 0xe6_f5_fe, 0x12_64_a3;
    tomato_plate: 0x82_1d_0b, 0xef_c2_c0, 0xff_d6_d5, 0x92_22_0c;
}

/// The shade over a picture in the viewer, under its buttons and words.
pub const VIEWER_SHADE: Color = alpha(hex(0x1d_1c_1d), 0.6);

/// Message text.
pub const BODY: TextStyle = style(15.0, 400.0, 22.5);
pub const BODY_BOLD: TextStyle = style(15.0, 700.0, 22.5);
/// An author's name.
pub const NAME: TextStyle = style(15.0, 900.0, 22.5);
pub const TITLE: TextStyle = style(18.0, 900.0, 24.0);
/// A person's title, and large fields.
pub const SUBTITLE: TextStyle = style(18.0, 400.0, 27.0);
pub const DISPLAY: TextStyle = style(32.0, 900.0, 40.0);
/// The title of a group in the preferences.
pub const PREFS_TITLE: TextStyle = style(18.0, 700.0, 22.5);
pub const PREFS: TextStyle = style(15.0, 400.0, 22.5);
pub const PREFS_BOLD: TextStyle = style(15.0, 700.0, 22.5);
pub const HEADING: TextStyle = style(22.0, 900.0, 28.0);
pub const HEADING_PLAIN: TextStyle = style(22.0, 400.0, 28.0);
pub const TINY_BOLD: TextStyle = style(11.0, 700.0, 12.0);
pub const HEADER: TextStyle = style(18.0, 900.0, 22.0);
pub const HEADER_MEDIUM: TextStyle = style(16.0, 900.0, 22.0);
/// The name of a conversation where it begins.
pub const INTRO: TextStyle = style(28.0, 900.0, 34.0);
pub const LABEL: TextStyle = style(13.0, 400.0, 18.0);
/// The words and the title on the card of a link.
pub const CAPTION: TextStyle = style(13.0, 400.0, 16.25);
pub const CAPTION_BOLD: TextStyle = style(13.0, 700.0, 16.25);
pub const CARD_TITLE: TextStyle = style(15.0, 700.0, 18.75);
pub const LABEL_BLACK: TextStyle = style(13.0, 900.0, 18.0);
pub const LABEL_BOLD: TextStyle = style(13.0, 700.0, 18.0);
pub const SMALL: TextStyle = style(12.0, 400.0, 16.0);
pub const SMALL_BOLD: TextStyle = style(12.0, 700.0, 16.0);
/// The line under the message box.
pub const HINT: TextStyle = style(11.0, 400.0, 16.0);
pub const HINT_BOLD: TextStyle = style(11.0, 700.0, 16.0);
/// The `APP` mark.
pub const BADGE: TextStyle = style(10.0, 700.0, 12.0);
pub const CODE: TextStyle = TextStyle {
    family: Family::Mono,
    ..style(12.0, 400.0, 18.0)
};

const fn style(size: f32, weight: f32, line_height: f32) -> TextStyle {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line_height;
    // Slack's font keeps the letters of "fi" apart.
    style.features = "'liga' 0";
    style
}

/// Reads `#rrggbb` or a colour name that plugins use.
pub fn color(name: &str) -> Option<Color> {
    Some(match name {
        "muted" => muted(),
        "red" => red(),
        "orange" => orange(),
        "green" => active(),
        "blue" => link(),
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

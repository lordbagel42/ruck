//! The Appearance page: the font, dark or light, and the theme of the sidebar.

use std::f32::consts::FRAC_PI_4;

use rune::{Color, Cursor, Cx, El, Tx, el, row, text};
use serde_json::{Value, json};

use super::{Part, custom_theme, parts, select, set};
use crate::icons::Icon;
use crate::looks::LOOKS;
use crate::own_theme;
use crate::state::State;
use crate::theme::{self, Look, Mode, alpha, hex};
use crate::ui;

/// Slack's fonts: the name in the menu and the families to look for on this computer.
const FONTS: &[(&str, &str)] = &[
    ("Lato (Default)", "Lato"),
    ("Arial", "Arial, Helvetica, Lato"),
    (
        "Atkinson Hyperlegible Next",
        "Atkinson Hyperlegible Next, Atkinson Hyperlegible, Lato",
    ),
    ("Comic Sans", "Comic Sans MS, Comic Neue, Lato"),
    ("Georgia", "Georgia, Lato"),
    ("Noto Sans", "Noto Sans, Lato"),
    ("OpenDyslexic", "OpenDyslexic, Lato"),
    ("Roboto Mono", "Roboto Mono, Geist Mono"),
    ("Verdana", "Verdana, DejaVu Sans, Lato"),
];

/// Uses the font that the user picked, at the start and after each change.
pub fn sync_font(s: &mut State, tx: &mut Tx) {
    if s.settings.font == s.prefs.font {
        return;
    }
    s.settings.font.clone_from(&s.prefs.font);
    let font = FONTS.iter().find(|(name, _)| *name == s.prefs.font);
    tx.set_font_families(font.map_or("Lato", |(_, families)| families), "Geist Mono");
}

/// What Slack keeps of a theme besides the colours in `looks::LOOKS`.
struct Finish {
    name: &'static str,
    /// What the window's colour runs into in the dark mode, and the 2 colours of its circle.
    fade: Color,
    swatch: [Color; 2],
    brightness: u8,
    inverted: bool,
    /// Slack's names for its colours: primary, two highlights and important. `name#hex` has its
    /// own colour.
    palettes: [&'static str; 4],
}

const fn finish(
    name: &'static str,
    colors: [u32; 3],
    brightness: u8,
    inverted: bool,
    palettes: [&'static str; 4],
) -> Finish {
    Finish {
        name,
        fade: hex(colors[0]),
        swatch: [hex(colors[1]), hex(colors[2])],
        brightness,
        inverted,
        palettes,
    }
}

/// In the order of `looks::LOOKS`.
#[rustfmt::skip]
const FINISHES: [Finish; 28] = [
    // Single color
    finish("Aubergine", [0x43_13_49, 0x20_02_21, 0x43_13_49], 6, true, ["aubergine", "aubergine", "jade", "aubergine"]),
    finish("Clementine", [0x7a_25_00, 0x38_10_00, 0x7a_25_00], 4, false, ["tangerine", "tangerine", "jade", "tangerine"]),
    finish("Banana", [0x67_48_00, 0x2f_1e_00, 0x67_48_00], 2, false, ["sunflower", "sunflower", "jade", "sunflower"]),
    finish("Jade", [0x08_3f_2e, 0x05_24_1b, 0x08_3f_2e], 4, false, ["jade", "jade", "jade", "jade"]),
    finish("Lagoon", [0x00_3d_61, 0x00_1a_2d, 0x00_3d_61], 5, true, ["lagoon", "lagoon", "jade", "lagoon"]),
    finish("Barbra", [0x6b_05_18, 0x30_00_05, 0x6b_05_18], 3, false, ["flamingo", "flamingo", "jade", "flamingo"]),
    finish("Gray", [0x21_24_28, 0x10_12_14, 0x21_24_28], 2, false, ["gray", "gray", "jade", "flamingo"]),
    finish("Mood Indigo", [0x12_20_6c, 0x04_0b_3d, 0x12_20_6c], 6, true, ["indigo", "indigo", "jade", "indigo"]),
    // Vision assistive
    finish("Tritanopia", [0x00_00_00, 0x4d_4d_4d, 0x00_00_00], 6, true, ["aubergine#000000", "jade#F8F8F8", "jade#20A271", "paprika#EF3E75"]),
    finish("Protanopia & Deuteranopia", [0x2d_00_33, 0x6c_4d_70, 0x2d_00_33], 6, true, ["aubergine#2D0033", "grass#F9EDFF", "grass#20A271", "aubergine#EABDFB"]),
    // Fun and new
    finish("Raspberry Beret", [0x30_00_05, 0x20_02_21, 0x6b_05_18], 3, false, ["aubergine", "flamingo", "aubergine", "flamingo"]),
    finish("Big Business", [0x04_0b_3d, 0x10_12_14, 0x12_20_6c], 4, true, ["gray", "indigo", "indigo", "indigo"]),
    finish("POG", [0x36_1e_00, 0x32_00_15, 0x69_3f_00], 3, true, ["sangria", "honeycomb", "sunflower", "sunflower"]),
    finish("Mint Chip", [0x04_0b_3d, 0x10_23_10, 0x12_20_6c], 3, false, ["cilantro", "indigo", "indigo", "horchata"]),
    finish("PB&J", [0x32_00_15, 0x2a_17_07, 0x59_18_36], 3, false, ["horchata", "sangria", "sangria", "flamingo"]),
    finish("Chill Vibes", [0x01_1c_23, 0x05_24_1b, 0x05_3c_48], 4, true, ["jade", "aquarium", "jade", "aquarium"]),
    finish("Forest Floor", [0x2a_17_07, 0x15_22_03, 0x48_2a_0f], 4, false, ["grass", "horchata", "sunflower", "sunflower"]),
    finish("Slackr", [0x00_1a_2d, 0x30_00_05, 0x00_3d_61], 3, true, ["flamingo", "lagoon", "mojito", "flamingo"]),
    finish("Sea Glass", [0x20_02_21, 0x01_1c_23, 0x43_13_49], 3, false, ["aquarium", "aubergine", "aquarium", "aubergine"]),
    finish("Lemon Lime", [0x10_23_10, 0x2f_1e_00, 0x16_40_12], 4, false, ["sunflower", "cilantro", "aubergine", "cilantro"]),
    finish("Falling Leaves", [0x2f_1e_00, 0x2a_17_07, 0x67_48_00], 4, true, ["horchata", "sunflower", "tangerine", "tomato"]),
    finish("Sunrise", [0x30_00_05, 0x38_10_00, 0x6b_05_18], 2, false, ["tangerine", "flamingo", "campfire", "honeycomb"]),
    // Updated classics
    finish("Choco Mint", [0x05_24_1b, 0x2a_17_07, 0x08_3f_2e], 5, true, ["horchata", "jade", "gray", "jade"]),
    finish("CMYK", [0x30_00_05, 0x00_1a_2d, 0x6b_05_18], 3, false, ["lagoon", "flamingo", "sunflower", "lagoon"]),
    finish("Haberdashery", [0x2f_1e_00, 0x00_1a_2d, 0x67_48_00], 6, true, ["lagoon", "sunflower", "cilantro", "rose"]),
    finish("Hoth", [0x00_1a_2d, 0x10_12_14, 0x00_3d_61], 1, false, ["gray", "lagoon", "cilantro", "rose"]),
    finish("Ochin", [0x07_33_68, 0x08_15_36, 0x07_33_68], 5, false, ["ocean", "ocean", "cilantro", "mojito"]),
    finish("Sweet Treat", [0x6e_15_07, 0x35_08_03, 0x6e_15_07], 2, false, ["tomato", "tomato", "horchata", "jade"]),
];

impl Finish {
    fn of(name: &str) -> &'static Self {
        let found = FINISHES.iter().find(|finish| finish.name == name);
        found.unwrap_or(&FINISHES[0])
    }

    /// The window's colour in the light mode and what it runs into: the colour of the theme that
    /// has only the second palette.
    fn light(&self) -> [Color; 2] {
        let window = |name: &str| LOOKS.iter().find(|look| look.name == name);
        let own = window(self.name).unwrap_or(&LOOKS[0]).light.window;
        let second = self.palettes[1];
        let plain = |finish: &&Self| finish.palettes[0] == second && finish.palettes[1] == second;
        let other = FINISHES.iter().find(plain);
        let other = other.and_then(|finish| window(finish.name));
        [other.map_or(own, |look| look.light.window), own]
    }

    fn swatch(&self) -> [Color; 2] {
        if theme::is_light() {
            self.light()
        } else {
            self.swatch
        }
    }

    /// The theme as Slack saves it, so that Slack's other apps show the same one.
    fn saved(&self) -> String {
        let part = |name: &str| match name.split_once('#') {
            Some((palette, hex)) => json!({"palette": palette, "custom": format!("#{hex}")}),
            None => json!({"palette": name}),
        };
        let [primary, first, second, important] = self.palettes.map(part);
        json!({
            "primary": primary,
            "highlight1": first,
            "highlight2": second,
            "important": important,
            "brightness": self.brightness,
            "sidebarInverted": self.inverted,
            "useCustomHex": self.palettes[0].contains('#'),
        })
        .to_string()
    }
}

/// A theme of Slack's as Slack saves it.
pub fn saved(name: &str) -> String {
    Finish::of(name).saved()
}

/// The name of the theme that Slack saved.
pub fn find(saved: &str) -> Option<&'static str> {
    let saved: Value = serde_json::from_str(saved).ok()?;
    let parts = ["primary", "highlight1", "highlight2", "important"];
    let custom = saved["useCustomHex"] == true;
    let names = parts.map(|part| {
        let name = saved[part]["palette"].as_str().unwrap_or_default();
        match saved[part]["custom"].as_str().filter(|_| custom) {
            Some(hex) => format!("{name}{hex}"),
            None => name.to_owned(),
        }
    });
    let found = FINISHES.iter().find(|finish| finish.palettes == names);
    found.map(|finish| finish.name)
}

/// What lies behind the whole window: one colour, or two that run into each other.
pub fn backdrop(s: &State, size: (f32, f32)) -> El {
    let light = theme::is_light();
    let own = own_theme::cached(&s.prefs.sidebar_theme, |_, own| own.fade(light));
    let [from, to] = own.unwrap_or_else(|| {
        let finish = Finish::of(&s.prefs.sidebar_theme);
        let from = if light {
            finish.light()[0]
        } else {
            finish.fade
        };
        [from, s.prefs.chrome().window]
    });
    let blends = s.store().pref_on("window_background_gradients", true);
    let layer = || el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let base = layer().key("backdrop").fill(to);
    if from == to || !blends || theme::is_focus() {
        return base;
    }
    let sweep = [
        (0.0, from),
        (0.25, to),
        (0.5, from),
        (0.75, to),
        (1.0, from),
    ];
    let corner = (size.0 / 2.0).hypot(size.1 / 2.0).max(1.0);
    let glow = [
        (0.0, to),
        (0.2, to),
        (0.8, alpha(to, 0.0)),
        (1.0, alpha(to, 0.0)),
    ];
    base.conic_gradient([0.5, 0.5], FRAC_PI_4, sweep)
        .child(layer().radial_gradient([0.5, 0.5], corner, glow))
}

const GROUPS: &[(&str, std::ops::Range<usize>)] = &[
    ("Single color", 0..8),
    ("Vision assistive", 8..10),
    ("Fun and new", 10..22),
    ("Updated classics", 22..28),
];

const TOP: &[Part] = &[
    Part::Head("Font"),
    Part::Gap(4.0),
    Part::Own(|s, _| {
        let now = FONTS.iter().find(|(name, _)| *name == s.prefs.font);
        let now = now.unwrap_or(&FONTS[0]).0;
        let items = FONTS.iter().map(|(name, _)| {
            let pick = move |s: &mut State, _: &mut Tx| s.prefs.font = (*name).to_owned();
            ((*name).to_owned(), *name == now, pick)
        });
        select("font", 252.0, now, items.collect())
    }),
    Part::Line,
    Part::Gap(8.0),
    Part::Head("Color Mode"),
    Part::Text(
        "Choose if Taut Native’s appearance should be light or dark, or follow your computer’s settings.",
    ),
    Part::Gap(6.0),
    Part::Own(modes),
    Part::Gap(28.0),
];

pub fn view(s: &State, cx: &mut Cx<State>) -> Vec<El> {
    let mut out = parts(s, cx, TOP);
    let own = s.prefs.sidebar_theme.starts_with('{');
    let custom = s.settings.custom.tab.unwrap_or(own);
    let tab = |label: &'static str, to: bool| {
        ui::tab(label, label, custom == to).on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.settings.custom.tab = Some(to);
        })
    };
    let tabs = [tab("Slack themes", false), tab("Custom theme", true)];
    out.push(ui::tabs(tabs).px(0.0).mb(20.0));
    if custom {
        out.extend(custom_theme::view(s));
        return out;
    }
    let now = if own {
        ""
    } else {
        Finish::of(&s.prefs.sidebar_theme).name
    };
    for (name, range) in GROUPS {
        out.push(
            text(*name)
                .role("heading")
                .font(theme::LABEL_BOLD)
                .color(theme::text())
                .pb(12.0),
        );
        for (at, three) in LOOKS[range.clone()].chunks(3).enumerate() {
            let cards = three.iter().map(|look| card(look, look.name == now));
            // An empty place keeps the last row in the same columns.
            let empty = (three.len()..3).map(|_| el().w(0.0).px(9.0).grow(1.0));
            let row = row().key(format!("{name}-{at}")).w_full().gap(8.0).pb(8.0);
            out.push(row.children(cards).children(empty));
        }
    }
    out
}

fn modes(s: &State, _: &mut Cx<State>) -> El {
    let choices = [
        (Mode::Light, "Light", Icon::Sun),
        (Mode::Dark, "Dark", Icon::Moon),
        (Mode::System, "System", Icon::Laptop),
    ];
    row()
        .role("radiogroup")
        .w_full()
        .gap(8.0)
        .children(choices.map(|(mode, label, icon)| {
            let on = s.prefs.mode == mode;
            row()
                .key(label)
                .role("radio")
                .label(label)
                .checked(on)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w(0.0)
                .grow(1.0)
                .h(40.0)
                .gap(8.0)
                .center()
                .radius(8.0)
                .border(
                    if on { 2.0 } else { 1.0 },
                    if on { theme::accent() } else { theme::edge() },
                )
                .hover_fill(theme::hover())
                .child(icon.el(18.0, theme::text()))
                .child(text(label).font(theme::LABEL_BOLD).color(theme::text()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    tx.instant();
                    s.prefs.mode = mode;
                })
        }))
}

/// Slack's card for one theme.
fn card(look: &'static Look, on: bool) -> El {
    let [from, to] = Finish::of(look.name).swatch();
    let swatch = el()
        .size(40.0, 40.0)
        .radius(20.0)
        .border(1.0, theme::border())
        .linear_gradient(
            3.0 * FRAC_PI_4,
            [(0.0, from), (0.2, from), (0.8, to), (1.0, to)],
        );
    row()
        .key(look.name)
        .role("radio")
        .label(look.name)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w(0.0)
        .grow(1.0)
        .h(58.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(4.0)
        .border(
            if on { 2.0 } else { 1.0 },
            if on { theme::accent() } else { theme::edge() },
        )
        .hover_fill(theme::hover())
        .child(swatch)
        .child(
            text(look.name)
                .font(theme::LABEL_BOLD)
                .color(theme::text())
                .shrink()
                .wrap(),
        )
        .on_press(move |s: &mut State, _: &mut Tx| {
            s.prefs.sidebar_theme = look.name.to_owned();
            set(s, "ia_theme", &Finish::of(look.name).saved());
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slack_gives_each_theme_back() {
        for (look, finish) in LOOKS.iter().zip(&FINISHES) {
            assert_eq!(look.name, finish.name);
            assert_eq!(find(&finish.saved()), Some(look.name));
        }
    }
}

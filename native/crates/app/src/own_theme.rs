//! A theme of the user's own colours. Slack makes 12 shades of each colour, and picks from them
//! what the rail, the sidebar and its marks need.

use std::cell::RefCell;

use material_colors::color::Rgb;
use material_colors::hct::Hct;
use material_colors::palette::TonalPalette;
use rune::Color;
use serde_json::{Value, json};

use crate::theme::{Chrome, alpha, hex};

/// Slack's names for the four colours: the window, what is selected, who is there, and what waits.
pub const PARTS: [&str; 4] = ["primary", "highlight1", "highlight2", "important"];

/// The lightness of the shades 0, 5, 10, 20 and on to 100. The dark mode turns them around.
const TONES: [i32; 12] = [97, 91, 85, 78, 69, 57, 45, 38, 28, 19, 11, 4];
const DARK_TONES: [i32; 12] = [4, 11, 19, 28, 38, 45, 57, 69, 78, 85, 91, 97];

/// Slack's named colours, for a theme that uses them in a way that no theme of `LOOKS` does. The
/// shades that come from these are close to Slack's own.
const NAMED: [(&str, u32); 20] = [
    ("aquarium", 0x0d_6a_7b),
    ("aubergine", 0xd3_89_e7),
    ("campfire", 0xcf_6c_02),
    ("cilantro", 0x94_d8_74),
    ("flamingo", 0xd3_30_5d),
    ("grass", 0x55_77_12),
    ("gray", 0x9a_9b_9e),
    ("honeycomb", 0xaa_6c_00),
    ("horchata", 0xbf_96_68),
    ("indigo", 0x4d_65_c5),
    ("jade", 0x00_7a_5a),
    ("lagoon", 0x0e_9d_d3),
    ("mojito", 0x18_5f_34),
    ("ocean", 0x30_7e_c0),
    ("paprika", 0xae_44_22),
    ("rose", 0xfa_7c_86),
    ("sangria", 0xb6_60_87),
    ("sunflower", 0xd2_9c_00),
    ("tangerine", 0x98_2e_00),
    ("tomato", 0xed_62_46),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Named(&'static str),
    Hex(u32),
}

/// What Slack keeps in its setting `ia_theme`.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    parts: [Part; 4],
    /// From 1 for a very light window to 6 for a very dark one.
    brightness: u8,
    /// The sidebar is dark too, in the light mode.
    pub inverted: bool,
}

/// The 12 shades of one colour.
struct Shades(TonalPalette);

impl Shades {
    fn of(rgb: u32) -> Self {
        Self(TonalPalette::from_hct(hct(rgb)))
    }

    /// The shade at an index of [`TONES`].
    fn at(&self, index: usize, light: bool) -> u32 {
        let tones = if light { &TONES } else { &DARK_TONES };
        let color = self.0.tone(tones[index]);
        u32::from(color.red) << 16 | u32::from(color.green) << 8 | u32::from(color.blue)
    }
}

fn hct(rgb: u32) -> Hct {
    let [_, red, green, blue] = rgb.to_be_bytes();
    Hct::new(Rgb::new(red, green, blue))
}

/// The index of the shade that is as light as this colour.
fn closest(rgb: u32, light: bool) -> usize {
    let tone = hct(rgb).get_tone();
    let tones = if light { &TONES } else { &DARK_TONES };
    let far = |index: &usize| ((f64::from(tones[*index]) - tone).abs() * 1000.0) as i64;
    (0..tones.len()).min_by_key(far).unwrap_or(0)
}

/// The brightness of a window with this colour.
fn brightness(rgb: u32) -> u8 {
    closest(rgb, true) as u8 / 2 + 1
}

fn blend(under: u32, over: u32, a: f32) -> u32 {
    let channel = |shift: u32| {
        let part = |rgb: u32| (rgb >> shift & 0xff) as f32;
        ((part(under) * (1.0 - a) + part(over) * a).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// Reads `#1a2b3c`, with or without the mark.
pub fn read_hex(text: &str) -> Option<u32> {
    let digits = text.trim().trim_start_matches('#');
    let fits = digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
    fits.then(|| u32::from_str_radix(digits, 16).ok()).flatten()
}

impl Theme {
    /// Reads what Slack saved. `None` where it is no theme.
    pub fn read(saved: &str) -> Option<Self> {
        let saved: Value = serde_json::from_str(saved).ok()?;
        let custom = saved["useCustomHex"] == true;
        let mut parts = [Part::Hex(0); 4];
        for (part, name) in parts.iter_mut().zip(PARTS) {
            let own = saved[name]["custom"].as_str().and_then(read_hex);
            let palette = saved[name]["palette"].as_str().unwrap_or_default();
            let named = NAMED.iter().find(|(name, _)| *name == palette);
            *part = match (own.filter(|_| custom), named) {
                (Some(rgb), _) => Part::Hex(rgb),
                (None, Some((name, _))) => Part::Named(name),
                (None, None) => return None,
            };
        }
        Some(Self {
            parts,
            brightness: saved["brightness"].as_u64().unwrap_or(5).clamp(1, 6) as u8,
            inverted: saved["sidebarInverted"] == true,
        })
    }

    /// The theme as Slack saves it.
    pub fn save(&self) -> String {
        let mut out = json!({
            "brightness": self.brightness,
            "sidebarInverted": self.inverted,
            "useCustomHex": self.parts.iter().any(|part| matches!(part, Part::Hex(_))),
        });
        for (part, name) in self.parts.iter().zip(PARTS) {
            out[name] = match part {
                Part::Named(palette) => json!({"palette": palette}),
                // Slack's client wants a palette beside each colour of the user's own.
                Part::Hex(rgb) => json!({"palette": "aubergine", "custom": format!("#{rgb:06X}")}),
            };
        }
        out.to_string()
    }

    /// Reads a theme that somebody shared: 4 colours, or the 8 or 10 of Slack's older themes.
    pub fn import(text: &str) -> Option<Self> {
        let colors: Option<Vec<u32>> = text.split(',').map(read_hex).collect();
        let colors = colors?;
        let picks = match colors.len() {
            4 => [0, 1, 2, 3],
            8 | 10 => [0, 2, 6, 7],
            _ => return None,
        };
        Some(Self::of(picks.map(|at| colors[at])))
    }

    fn of(colors: [u32; 4]) -> Self {
        let brightness = brightness(colors[0]);
        Self {
            parts: colors.map(Part::Hex),
            brightness,
            inverted: brightness > 3,
        }
    }

    /// A theme by chance.
    pub fn surprise(seed: u64) -> Self {
        let mut seed = seed | 1;
        let mut next = |most: usize| {
            // Xorshift: enough for a pick that nobody has to guess.
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 20) as usize % most
        };
        let parts = [(); 4].map(|()| Part::Named(NAMED[next(NAMED.len())].0));
        let brightness = next(6) as u8 + 1;
        Self {
            parts,
            brightness,
            inverted: brightness > 3,
        }
    }

    /// The lightest and the darkest shade of a colour, for a field that shows it.
    pub fn plate(rgb: u32, light: bool) -> [Color; 2] {
        let shades = Shades::of(rgb);
        [0, 11].map(|shade| hex(shades.at(shade, light)))
    }

    /// Changes one of the four colours.
    pub fn set(&mut self, part: usize, rgb: u32) {
        self.parts[part] = Part::Hex(rgb);
        if part == 0 {
            self.brightness = brightness(rgb);
        }
    }

    /// Whether the user can pick between a light and a dark sidebar.
    pub fn can_invert(&self) -> bool {
        self.brightness > 3
    }

    fn is_inverted(&self, light: bool) -> bool {
        light && self.inverted && self.brightness > 3
    }

    fn base(&self, part: usize) -> u32 {
        match self.parts[part] {
            Part::Hex(rgb) => rgb,
            Part::Named(name) => NAMED
                .iter()
                .find(|(known, _)| *known == name)
                .map_or(0, |(_, rgb)| *rgb),
        }
    }

    /// The index of the shade behind the whole window.
    fn window_shade(&self, light: bool) -> usize {
        let shade = |brightness: u8, inverted: bool| match (light, brightness, inverted) {
            (false, ..) => 2,
            (_, 1..=3, _) => usize::from(brightness) - 1,
            (_, level, false) => usize::from(level) + 3,
            (_, level, true) => usize::from(level) + 4,
        };
        let inverted = self.is_inverted(light);
        let Part::Hex(rgb) = self.parts[0] else {
            // The dark sidebar's window takes the shade of the other end.
            return shade(self.brightness, inverted) + usize::from(inverted);
        };
        let level = brightness(rgb);
        let (least, most) = (shade(level, inverted), fade_shade(light, level));
        let own = closest(rgb, light);
        match light {
            false => own.min(least),
            true if most <= own => most,
            true => own.max(least),
        }
    }

    /// The colour behind the window and the one it runs into.
    pub fn fade(&self, light: bool) -> [Color; 2] {
        let shade = self.window_shade(light);
        let to = Shades::of(self.base(0)).at(shade, light);
        let from = match (light, self.parts[1]) {
            (false, _) => 0,
            (true, Part::Named(_)) => fade_shade(light, self.brightness),
            (true, Part::Hex(_)) => match shade {
                0 => 2,
                1 => 3,
                2..=5 => 4,
                6 | 7 => 9,
                8 => 10,
                _ => 11,
            },
        };
        [hex(Shades::of(self.base(1)).at(from, light)), hex(to)]
    }

    /// One of the four colours as the user sees and shares it.
    pub fn color(&self, part: usize, light: bool) -> u32 {
        if let Part::Hex(rgb) = self.parts[part] {
            return rgb;
        }
        let shades = Shades::of(self.base(part));
        let inverted = self.is_inverted(light);
        let shade = match (part, light, inverted) {
            (0, ..) => return shades.at(self.window_shade(true), true),
            (1, false, _) => 4,
            (1, true, true) => 0,
            (1, true, false) => 9,
            (2, false, _) => 7,
            (2, true, true) => 4,
            (2, true, false) => 8,
            (_, true, true) => 3,
            _ => 8,
        };
        shades.at(shade, light)
    }

    /// The text on one of the colours.
    fn on(&self, part: usize, light: bool) -> u32 {
        let shades = Shades::of(self.base(part));
        let shade = match self.parts[part] {
            Part::Hex(rgb) => (hct(rgb).get_tone() >= 66.0) == light,
            // The dark mode's marks are light, and its open row is dark.
            Part::Named(_) if light => self.is_inverted(light),
            Part::Named(_) => part == 1,
        };
        shades.at(if shade { 11 } else { 0 }, light)
    }

    /// The colours of the rail and the sidebar.
    pub fn chrome(&self, light: bool) -> Chrome {
        let primary = Shades::of(self.base(0));
        let window = primary.at(self.window_shade(light), light);
        let white = if light { 0xff_ff_ff } else { 0xf8_f8_f8 };
        let inverted = self.is_inverted(light);
        let dark_window = !light || self.brightness > 3;
        let ink = primary.at(11, light);
        let (sidebar, strong, text) = match (light, inverted) {
            (false, _) => {
                let text = alpha(hex(primary.at(10, light)), 0.8);
                (blend(window, 0x10_12_14, 0.6), white, text)
            }
            (true, true) => {
                let text = alpha(hex(primary.at(1, light)), 0.9);
                (blend(window, white, 0.1), white, text)
            }
            (true, false) => (blend(window, white, 0.9), ink, alpha(hex(ink), 0.8)),
        };
        Chrome {
            window: hex(window),
            on_window: hex(if dark_window { white } else { ink }),
            sidebar: hex(sidebar),
            strong: hex(strong),
            text,
            selected: hex(self.color(1, light)),
            on_selected: hex(self.on(1, light)),
            badge: hex(self.color(3, light)),
            on_badge: hex(self.on(3, light)),
            presence: hex(self.color(2, light)),
            line: hex(primary.at(if light { 8 } else { 10 }, light)),
        }
    }
}

/// The index of the shade that the window's colour runs into, by the brightness.
fn fade_shade(light: bool, brightness: u8) -> usize {
    match (light, brightness) {
        (false, _) => 0,
        (true, 1..=3) => usize::from(brightness) + 1,
        (true, brightness) => usize::from(brightness) + 5,
    }
}

type Cached = (String, Option<([Chrome; 2], Theme)>);

thread_local! {
    /// The last theme, because each row of the sidebar asks for it.
    static LAST: RefCell<Cached> = RefCell::default();
}

/// Gives the theme that this text holds, with its colours in the dark and in the light mode.
pub fn cached<T>(saved: &str, of: impl FnOnce(&[Chrome; 2], &Theme) -> T) -> Option<T> {
    LAST.with_borrow_mut(|(known, theme)| {
        if known != saved {
            saved.clone_into(known);
            let read = Theme::read(saved);
            *theme = read.map(|theme| ([theme.chrome(false), theme.chrome(true)], theme));
        }
        theme.as_ref().map(|(chrome, theme)| of(chrome, theme))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::looks::LOOKS;

    fn near(a: Color, b: Color) -> bool {
        let far = |a: f32, b: f32| (a - b).abs() > 0.004;
        !(far(a.r, b.r) || far(a.g, b.g) || far(a.b, b.b) || far(a.a, b.a))
    }

    #[test]
    fn own_colors_give_what_slack_shows() {
        // Slack ships two themes that it makes from four colours.
        for (name, colors) in [
            ("Tritanopia", "#000000,#F8F8F8,#20A271,#EF3E75"),
            (
                "Protanopia & Deuteranopia",
                "#2D0033,#F9EDFF,#20A271,#EABDFB",
            ),
        ] {
            let look = LOOKS.iter().find(|look| look.name == name).unwrap();
            let theme = Theme::import(colors).unwrap();
            for (light, known) in [(true, look.light), (false, look.dark)] {
                let made = theme.chrome(light);
                for (what, a, b) in [
                    ("window", made.window, known.window),
                    ("on_window", made.on_window, known.on_window),
                    ("sidebar", made.sidebar, known.sidebar),
                    ("strong", made.strong, known.strong),
                    ("text", made.text, known.text),
                    ("selected", made.selected, known.selected),
                    ("on_selected", made.on_selected, known.on_selected),
                    ("badge", made.badge, known.badge),
                    ("on_badge", made.on_badge, known.on_badge),
                    ("presence", made.presence, known.presence),
                    ("line", made.line, known.line),
                ] {
                    assert!(near(a, b), "{name} {light} {what}: {a:?} is not {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_theme_reads_back() {
        for theme in [
            Theme::import("#124426, #350D36, #EEB317, #392104").unwrap(),
            Theme::surprise(7),
        ] {
            assert_eq!(Theme::read(&theme.save()), Some(theme));
        }
        let old = "#F8F8FA,#F8F8FA,#2D9EE0,#FFFFFF,#FFFFFF,#383F45,#60D156,#DC5960";
        let old = Theme::import(old).unwrap();
        assert_eq!(old.color(1, true), 0x2d_9e_e0);
        assert_eq!(old.color(3, true), 0xdc_59_60);
        assert!(!old.inverted, "a light window has a light sidebar");
        for bad in [
            "",
            "#123",
            "#124426,#350D36",
            "#124426,#350D36,#EEB317,#39210é",
        ] {
            assert_eq!(Theme::import(bad), None, "{bad}");
        }
    }
}

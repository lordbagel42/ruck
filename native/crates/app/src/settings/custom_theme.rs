//! The tab for a theme of the user's own colours, with a colour picker and themes as text.

use rune::{
    Align, Color, Cursor, Drag, El, Phase, Side, TextEdit, Tx, col, el, row, text, text_input,
};

use super::{appearance, option, set};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::own_theme::{Theme, read_hex};
use crate::state::State;
use crate::theme::{self, alpha, hex};
use crate::ui::{self, Look};

/// What each colour is for, in the order of `own_theme::PARTS`.
const LABELS: [&str; 4] = [
    "System navigation",
    "Selected items",
    "Presence indication",
    "Notifications",
];
const GRADIENTS: &str = "window_background_gradients";
/// The square of the picker and the slider under it.
const SQUARE: [f32; 2] = [232.0, 150.0];
const SLIDER: f32 = 12.0;

#[derive(Default)]
pub struct Ui {
    /// The tab that the user picked. At first it is the one that has the theme.
    pub tab: Option<bool>,
    /// The colour that the user picks: its place, its hue, saturation and value, and its text.
    pick: Option<(usize, [f32; 3], TextEdit)>,
    import: TextEdit,
    bad_import: bool,
    /// The theme that the user copied, for the word on the button.
    copied: String,
}

/// The theme of now, also where it is one of Slack's.
fn current(s: &State) -> Theme {
    let name = &s.prefs.sidebar_theme;
    let own = Theme::read(name).or_else(|| Theme::read(&appearance::saved(name)));
    own.unwrap_or_else(|| Theme::surprise(1))
}

fn show(s: &mut State, theme: &Theme) {
    s.prefs.sidebar_theme = theme.save();
}

/// Shows a theme and gives it to Slack.
fn keep(s: &mut State, theme: &Theme) {
    show(s, theme);
    set(s, "ia_theme", &theme.save());
}

pub fn view(s: &State) -> Vec<El> {
    let light = theme::is_light();
    let theme = current(s);
    let colors = [0, 1, 2, 3].map(|part| format!("#{:06X}", theme.color(part, light)));
    let shared = colors.join(",");
    let copied = s.settings.custom.copied == shared;
    let button = |key: &'static str, icon: Icon, label: &str| {
        ui::small_button(key, label, Look::Plain)
            .gap(6.0)
            .child(icon.el(16.0, theme::text()))
    };
    let share = if copied {
        button("theme-share", Icon::Check, "Copied")
    } else {
        button("theme-share", Icon::Forward, "Share")
    };
    let buttons = row()
        .w_full()
        .gap(8.0)
        .pb(16.0)
        .child(share.on_press(move |s: &mut State, tx: &mut Tx| {
            tx.copy(shared.clone());
            s.settings.custom.copied = shared.clone();
        }))
        .child(button("theme-import", Icon::ArrowUp, "Import").on_press(
            |s: &mut State, tx: &mut Tx| {
                s.settings.custom.import = TextEdit::default();
                s.settings.custom.bad_import = false;
                overlay::push(s, Overlay::ThemeImport);
                tx.focus_when_shown("theme-text", false);
            },
        ))
        .child(
            button("theme-surprise", Icon::Ball, "Surprise me").on_press(|s: &mut State| {
                keep(s, &Theme::surprise(taut_slack::Ts::now().0));
            }),
        );
    let mut out = vec![
        text("Theme colors")
            .role("heading")
            .font(theme::LABEL_BOLD)
            .color(theme::text())
            .pb(12.0),
        buttons,
    ];
    for pair in [[0, 1], [2, 3]] {
        let fields = pair.map(|part| color_field(part, &colors[part], light));
        out.push(row().w_full().gap(16.0).pb(16.0).children(fields));
    }
    let gradient = s.store().pref_on(GRADIENTS, true);
    let note =
        "Blend *Window background* and *Selected items* colors together in window backgrounds.";
    out.push(
        option("gradients", "Window gradient", note, gradient, false).on_press(
            move |s: &mut State| {
                set(s, GRADIENTS, if gradient { "false" } else { "true" });
            },
        ),
    );
    if light && theme.can_invert() {
        let note = "Use this setting to choose whether you want light or dark sidebars.";
        out.push(
            option("inverted", "Darker sidebars", note, theme.inverted, false).on_press(
                move |s: &mut State| {
                    let mut theme = theme.clone();
                    theme.inverted = !theme.inverted;
                    keep(s, &theme);
                },
            ),
        );
    }
    out
}

fn color_field(part: usize, value: &str, light: bool) -> El {
    let label = LABELS[part];
    let rgb = read_hex(value).unwrap_or(0);
    let [plate, ink] = Theme::plate(rgb, light);
    let key = format!("theme-color-{part}");
    let anchor = key.clone();
    let open = move |s: &mut State, tx: &mut Tx| {
        let edit = TextEdit::new(format!("{rgb:06X}"));
        s.settings.custom.pick = Some((part, hsv(rgb), edit));
        tx.instant();
        overlay::push(s, Overlay::Color(anchor.clone()));
    };
    col()
        .w(0.0)
        .grow(1.0)
        .gap(6.0)
        .child(text(label).font(theme::LABEL_BOLD).color(theme::text()))
        .child(
            row()
                .key(key)
                .role("button")
                .label(format!("Edit {label} color, {value}"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(40.0)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .radius(8.0)
                .fill(plate)
                .border(1.0, theme::edge())
                .on_press(open)
                .child(
                    el().size(24.0, 24.0)
                        .radius(12.0)
                        .fill(hex(rgb))
                        .border(1.0, alpha(ink, 0.3)),
                )
                .child(
                    text(value.to_owned())
                        .font(theme::BODY)
                        .color(ink)
                        .grow(1.0),
                )
                .child(Icon::Edit.el(16.0, ink)),
        )
}

/// The window that picks one colour.
pub fn pick_view(s: &State, anchor: &str) -> El {
    let Some((_, [hue, saturation, value], edit)) = &s.settings.custom.pick else {
        return el();
    };
    let pure = hex(rgb([*hue, 1.0, 1.0]));
    let layer = || {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(6.0)
    };
    let knob = |x: f32, y: f32, fill: u32| {
        let left = Some(x - 7.0);
        el().size(14.0, 14.0)
            .radius(7.0)
            .fill(hex(fill))
            .border(2.0, Color::WHITE)
            .shadow(1.0, 3.0, Color::BLACK.alpha(0.5))
            .pin(left, Some(y - 7.0), None, None)
    };
    let shown = rgb([*hue, *saturation, *value]);
    let square = el()
        .key("theme-square")
        .role("slider")
        .label("Color wheel")
        .size(SQUARE[0], SQUARE[1])
        .cursor(Cursor::Crosshair)
        .child(layer().linear_gradient(
            std::f32::consts::FRAC_PI_2,
            [(0.0, Color::WHITE), (1.0, pure)],
        ))
        .child(layer().linear_gradient(
            std::f32::consts::PI,
            [(0.0, alpha(Color::BLACK, 0.0)), (1.0, Color::BLACK)],
        ))
        .child(knob(
            saturation * SQUARE[0],
            (1.0 - value) * SQUARE[1],
            shown,
        ))
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let part = |at: f32, size: f32| (at / size.max(1.0)).clamp(0.0, 1.0);
            let (x, y) = (part(drag.x, drag.w), part(drag.y, drag.h));
            tx.instant();
            choose(s, |old| [old[0], x, 1.0 - y], drag.phase == Phase::Up);
        });
    let rainbow = (0..=6).map(|at| {
        let at = at as f32 / 6.0;
        (at, hex(rgb([at * 360.0, 1.0, 1.0])))
    });
    let slider = el()
        .key("theme-hue")
        .role("slider")
        .label("Hue")
        .range_value(f64::from(*hue), 0.0, 359.0)
        .focusable(true)
        .on_step(|s: &mut State, by, _: &mut Tx| {
            let turn = |old: [f32; 3]| [(old[0] + by as f32).clamp(0.0, 359.0), old[1], old[2]];
            choose(s, turn, true);
        })
        .size(SQUARE[0], SLIDER)
        .cursor(Cursor::Pointer)
        .child(layer().linear_gradient(std::f32::consts::FRAC_PI_2, rainbow.collect::<Vec<_>>()))
        .child(knob(
            hue / 360.0 * SQUARE[0],
            SLIDER / 2.0,
            rgb([*hue, 1.0, 1.0]),
        ))
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let hue = (drag.x / drag.w.max(1.0) * 360.0).clamp(0.0, 359.0);
            tx.instant();
            choose(s, |old| [hue, old[1], old[2]], drag.phase == Phase::Up);
        });
    let typed = |s: &mut State, _: &mut Tx| {
        let Some((_, _, edit)) = &s.settings.custom.pick else {
            return;
        };
        if let Some(rgb) = read_hex(&edit.text) {
            let own = hsv(rgb);
            choose(s, move |_| own, true);
        }
    };
    let field = row()
        .w_full()
        .h(36.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, 0.0, theme::link())
        .child(Icon::Hash.el(16.0, theme::muted()))
        .child(
            text_input(edit, theme::BODY)
                .key("theme-hex")
                .label("Color hex code")
                .color(theme::text())
                .single_line()
                .align_y(Align::Center)
                .grow(1.0)
                .h(34.0)
                .on_edit(|s: &mut State| match &mut s.settings.custom.pick {
                    Some((_, _, edit)) => edit,
                    None => &mut s.settings.custom.import,
                })
                .on_submit(typed)
                .on_focus_lost(typed),
        );
    ui::surface(col())
        .key("theme-pick")
        .role("dialog")
        .label("Pick a color")
        .anchored_fit(anchor.to_owned(), Side::Right, Align::End, 8.0)
        .focus_return(anchor.to_owned())
        .modal_tx(true, |s: &mut State, tx: &mut Tx| {
            s.settings.custom.pick = None;
            overlay::close(s, tx);
        })
        .padding(16.0)
        .gap(14.0)
        .child(
            text("Pick a color")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(square)
        .child(slider)
        .child(field)
}

/// Changes the picked colour. The theme follows at once, and Slack hears it at the end.
fn choose(s: &mut State, change: impl FnOnce([f32; 3]) -> [f32; 3], done: bool) {
    let Some((part, color, edit)) = &mut s.settings.custom.pick else {
        return;
    };
    *color = change(*color);
    let (part, rgb) = (*part, rgb(*color));
    *edit = TextEdit::new(format!("{rgb:06X}"));
    let mut theme = current(s);
    theme.set(part, rgb);
    if done {
        keep(s, &theme);
    } else {
        show(s, &theme);
    }
}

/// The window that takes a theme as text.
pub fn import_view(s: &State) -> El {
    let ui = &s.settings.custom;
    let apply = |s: &mut State, tx: &mut Tx| match Theme::import(&s.settings.custom.import.text) {
        Some(theme) => {
            keep(s, &theme);
            set(s, GRADIENTS, "false");
            overlay::close(s, tx);
        }
        None => s.settings.custom.bad_import = true,
    };
    let field = ui::labeled_field(
        "theme-text",
        "Paste in a theme string",
        "#124426, #350D36, #EEB317, #392104",
        &ui.import,
        |s: &mut State| Some(&mut s.settings.custom.import),
    );
    let (hint, ink) = if ui.bad_import {
        ("Invalid theme string", theme::danger())
    } else {
        let hint = "Import Slack theme strings. We’ll adapt the colors as best we can to preserve contrast.";
        (hint, theme::muted())
    };
    ui::modal(
        "theme-import-dialog",
        "Import theme",
        520.0,
        vec![
            field,
            text(hint).font(theme::LABEL).color(ink).w_full().wrap(),
        ],
        vec![
            ui::button("theme-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("theme-apply", "Apply", Look::Primary)
                .default_button()
                .on_press(apply),
        ],
        overlay::close,
    )
}

/// Hue up to 360, saturation and value up to 1.
fn hsv(rgb: u32) -> [f32; 3] {
    let [_, r, g, b] = rgb.to_be_bytes().map(|byte| f32::from(byte) / 255.0);
    let (most, least) = (r.max(g).max(b), r.min(g).min(b));
    let range = most - least;
    let sixth = if range == 0.0 {
        0.0
    } else if most == r {
        ((g - b) / range).rem_euclid(6.0)
    } else if most == g {
        (b - r) / range + 2.0
    } else {
        (r - g) / range + 4.0
    };
    let saturation = if most == 0.0 { 0.0 } else { range / most };
    [sixth * 60.0, saturation, most]
}

fn rgb([hue, saturation, value]: [f32; 3]) -> u32 {
    let channel = |offset: f32| {
        let k = (offset + hue / 60.0).rem_euclid(6.0);
        let part = value - value * saturation * k.min(4.0 - k).clamp(0.0, 1.0);
        (part * 255.0).round() as u32
    };
    channel(5.0) << 16 | channel(3.0) << 8 | channel(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_survive_the_picker() {
        for color in [
            0, 0xff_ff_ff, 0x12_44_26, 0x35_0d_36, 0xee_b3_17, 0x80_80_80, 0x00_1a_2d,
        ] {
            assert_eq!(rgb(hsv(color)), color, "{color:06x}");
        }
        assert_eq!(rgb([240.0, 1.0, 1.0]), 0x00_00_ff);
    }
}

//! What the user shows to the others in a huddle: reactions, and effects over the whole
//! window.

use rune::{El, Spring, SpringPair, Transition, Tx, col, el, row, spacer, text};
use taut_slack::huddles::{self, Peer, ReactionKind};

use super::Live;
use crate::gifs::{self, Gif};
use crate::icons::Icon;
use crate::messages::body;
use crate::overlay;
use crate::state::State;
use crate::{theme, ui};

/// Slack's effects for the whole year, with its words for them.
const EFFECTS: [(&str, &str); 9] = [
    ("tada", "Confetti"),
    ("clap", "Applause"),
    ("heart", "Hearts"),
    ("sparkles", "Sparkles"),
    ("trophy", "Great job!"),
    ("dolphin", "Dolphin"),
    ("rocket", "Rocket"),
    ("alarm_clock", "Time check"),
    ("unicorn_face", "Unicorn"),
];
/// How many seconds the pieces of an effect stay before they fly off.
const STAY: f64 = 2.2;
const PIECES: usize = 26;
const PAPERS: usize = 70;

/// The parts of the picker behind the smiley.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mood {
    #[default]
    Reactions,
    Effects,
    Gifs,
}

/// Things that fly over the window.
pub struct Effect {
    id: u64,
    emoji: String,
    pub until: f64,
}

/// The part that was open last shows again.
pub fn opened(s: &mut State, tx: &mut Tx) {
    if s.huddle.mood == Mood::Gifs {
        super::at_home(s, |s| gifs::open(s, send_gif, tx));
    }
}

/// Puts Slack's tabs over the emoji, whose list comes in `emoji`. `low` is for the small window.
pub fn picker(s: &State, picker: El, low: bool, emoji: impl FnOnce() -> Vec<El>) -> El {
    let now = s.huddle.mood;
    let tab = |mood: Mood, label: &str| {
        ui::tab(format!("huddle-mood-{label}"), label, mood == now).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.huddle.mood = mood;
                opened(s, tx);
                tx.instant();
            },
        )
    };
    let head = row()
        .w_full()
        .h(43.0)
        .pl(8.0)
        .pr(6.0)
        .gap(4.0)
        .items_end()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            row()
                .role("tablist")
                .focus_group()
                .label("Huddle reactions and effects menu")
                .h_full()
                .items_end()
                .gap(4.0)
                .child(tab(Mood::Reactions, "Reactions"))
                .child(tab(Mood::Effects, "Effects"))
                .children(gifs::are_on(s).then(|| tab(Mood::Gifs, "GIFs"))),
        )
        .child(spacer())
        .child(row().h_full().center_y().child(
            ui::icon_button("huddle-mood-close", "Close", Icon::Close).on_press(overlay::close),
        ));
    let picker = picker.h(if low { 243.0 } else { 303.0 }).child(head);
    match now {
        Mood::Reactions => picker.children(emoji()),
        Mood::Effects => picker.child(effects(s)),
        Mood::Gifs => picker.children(gifs::view(s)),
    }
}

fn effects(s: &State) -> El {
    let button = |(emoji, word): &(&'static str, &'static str)| {
        let emoji = *emoji;
        ui::plain_button(format!("huddle-effect-{emoji}"), word)
            .w(86.0)
            .mb(8.0)
            .child(
                col()
                    .items_center()
                    .gap(6.0)
                    .child(
                        el().size(56.0, 56.0)
                            .radius(28.0)
                            .center()
                            .hover_fill(theme::hover())
                            .child(body::emoji(s, emoji, 24.0)),
                    )
                    .child(text(*word).font(theme::LABEL_BOLD).color(theme::text())),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                show(s, emoji);
            })
    };
    let lines = EFFECTS.chunks(4);
    ui::scroller("huddle-effects")
        .grow(1.0)
        .shrink()
        .pt(16.0)
        .px(8.0)
        .children(lines.map(|line| {
            row()
                .w_full()
                .justify_center()
                .children(line.iter().map(button))
        }))
}

/// Shows a GIF to everyone.
pub fn send_gif(s: &mut State, gif: &Gif, tx: &mut Tx) {
    overlay::close(s, tx);
    let now = super::clock(s);
    if let Some(live) = &mut s.huddle.live {
        let me = live.me.clone();
        let peer = Peer::react(&live.attendee, &gif.url, ReactionKind::Gif);
        live.tell(huddles::MOMENTS, &peer);
        super::show_gif(live, &me, &gif.url, now);
    }
}

/// Shows an effect to everyone.
pub fn show(s: &mut State, emoji: &str) {
    let now = super::clock(s);
    if let Some(live) = &mut s.huddle.live {
        let me = live.me.clone();
        let peer = Peer::react(&live.attendee, emoji, ReactionKind::Effect);
        live.tell(huddles::MOMENTS, &peer);
        play(live, emoji, now);
        super::react_from(live, &me, emoji, now);
    }
}

/// Starts an effect in this window.
pub fn play(live: &mut Live, emoji: &str, now: f64) {
    live.count += 1;
    live.effects.push(Effect {
        id: live.count,
        emoji: emoji.trim_matches(':').to_owned(),
        until: now + STAY,
    });
    // Many at once are only work.
    if live.effects.len() > 3 {
        live.effects.remove(0);
    }
}

/// The pieces of the effects over a window of this size. The compositor moves them, so they cost
/// no views.
pub fn flying(s: &State, live: &Live, (width, height): (f32, f32)) -> El {
    let pieces = live.effects.iter().flat_map(|effect| {
        let paper = effect.emoji == "tada";
        let count = if paper { PAPERS } else { PIECES };
        (0..count).map(move |at| {
            // Spread evenly, but not in order.
            let part = |step: f32| ((at as f32 + effect.id as f32) * step).fract();
            let x = part(0.618_034) * (width - 40.0);
            let y = part(0.754_878) * (height - 40.0);
            let (piece, way) = if paper {
                let inks = theme::PASTELS;
                let paper = el()
                    .size(7.0 + 5.0 * part(0.37), 12.0)
                    .radius(1.5)
                    .rotate(part(0.41) * std::f32::consts::TAU)
                    .fill(inks[at % inks.len()]);
                (paper, 1.0)
            } else {
                (
                    body::emoji(s, &effect.emoji, 26.0 + 26.0 * part(0.37)),
                    -1.0,
                )
            };
            let far = height + 80.0;
            let moves = |from: f32| Transition::offset(0.0, from * way * far).fade_last(0.05);
            let springs = SpringPair::new(
                Spring::new(1.1 + 0.7 * part(0.29), 0.0),
                Spring::new(1.6, 0.0),
            );
            let wait = 0.8 * part(0.53);
            el().key(format!("huddle-effect-{}-{at}", effect.id))
                .child(piece)
                .transition(Transition::asymmetric(moves(-1.0), moves(1.0)).springs(springs))
                .enter_delay(wait)
                .exit_delay(wait * 0.5)
                .pin(Some(x), Some(y), None, None)
        })
    });
    // Without a key, because it covers the window: a click must not count as one on this.
    el().inert()
        .animated_changes()
        .size(width, height)
        .clip_rounded(0.0)
        .pin(Some(0.0), Some(0.0), None, None)
        .children(pieces)
}

//! The reactions under a message.

use rune::{Align, Cursor, El, Side, Span, Tx, col, el, rich, row, text};
use taut_plugins::{Hook, Place};
use taut_slack::model::{Message, Reaction};
use taut_slack::{Id, Ts};

use super::body;
use crate::icons::Icon;
use crate::state::State;
use crate::{emoji_picker, plugin_ui, theme};

/// Names that a tooltip lists before it counts the rest.
const MAX_NAMES: usize = 40;
/// How long the pointer rests on a reaction before its names show.
const DELAY: f64 = 0.3;

/// The reaction under the pointer.
pub struct Hint {
    /// The key of its button.
    anchor: String,
    channel: Id,
    ts: Ts,
    name: String,
    since: f64,
    pub shown: bool,
}

impl Hint {
    /// Returns whether the names show from now on.
    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.shown {
            return false;
        }
        let at = self.since + DELAY;
        self.shown = now >= at;
        if !self.shown {
            tx.wake_at(at);
        }
        self.shown
    }
}

/// Who gave the reaction under the pointer, over its button.
pub fn hint(s: &State) -> Option<El> {
    let hint = s.messages.hint.as_ref().filter(|hint| hint.shown)?;
    let message = s.store().message(&hint.channel, hint.ts).cloned()?;
    let reaction = message.reactions.iter().find(|r| r.name == hint.name)?;
    let me = s.store().me.clone();
    let names = who(s, reaction, &me);
    let end = names.len();
    let words = format!("{names} reacted with :{}:", hint.name);
    Some(
        col()
            .key("reaction-hint")
            .role("tooltip")
            .anchored(hint.anchor.clone(), Side::Top, Align::Center, 7.0)
            .inert()
            .w(201.0)
            .padding(8.0)
            .gap(4.0)
            .items_center()
            .radius(8.0)
            .fill(theme::raised())
            .border(1.0, theme::border())
            .shadow(4.0, 12.0, theme::shadow())
            .child(
                el().padding(4.0)
                    .radius(4.0)
                    .fill(theme::on_color())
                    .child(body::emoji(s, &hint.name, 56.0)),
            )
            .child(
                rich(
                    words,
                    vec![Span::new(0, end).weight(700.0).color(theme::text())],
                )
                .font(rune::TextStyle {
                    line_height: 16.0,
                    ..theme::LABEL
                })
                .color(theme::muted())
                .w_full()
                .wrap_anywhere()
                .align(Align::Center),
            ),
    )
}

pub fn view(s: &State, place: &str, channel: &Id, message: &Message) -> El {
    let me = s.store().me.clone();
    let extras = s.plugins.draws(Hook::ReactionExtra);
    let mut bar = row()
        .w_full()
        .flex_wrap()
        .gap(4.0)
        .mt(4.0)
        .mb(4.0)
        .selection_enabled(false);
    for reaction in &message.reactions {
        bar = bar.child(one(s, place, channel, message, reaction, &me, extras));
    }
    let target = taut_plugins::Target::Message(channel, message);
    let added = s.plugins.entries(Place::ReactionButton, target);
    let added = added.into_iter().map(|entry| {
        let key = format!("{place}{}-{}-{}", entry.plugin, entry.label, message.ts);
        let icon = entry.icon.as_deref().and_then(Icon::named);
        let (channel, message) = (channel.clone(), message.clone());
        pill(key.clone())
            .label(entry.label.clone())
            .help(entry.label.clone())
            .hover_group()
            .child(glowing(icon.unwrap_or(Icon::Puzzle)))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let target = taut_plugins::Target::Message(&channel, &message);
                plugin_ui::press(s, &key, &entry, target, tx);
            })
    });
    let anchor = format!("{place}add-{}", message.ts);
    let (key, channel, ts) = (anchor.clone(), channel.clone(), message.ts);
    bar.child(
        pill(anchor)
            .label("Add reaction…")
            .help("Add reaction…")
            .hover_group()
            .child(glowing(Icon::AddReaction))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let target = emoji_picker::Target::Reaction {
                    channel: channel.clone(),
                    ts,
                };
                emoji_picker::open(s, target, key.clone(), tx);
            }),
    )
    .children(added)
}

/// An icon that is quiet until the pointer is over its button.
fn glowing(icon: Icon) -> El {
    let part = |ink, idle, hovered| icon.el(18.0, ink).group_opacity(idle, hovered);
    el().size(18.0, 18.0)
        .child(part(theme::muted(), 1.0, 0.0))
        .child(part(theme::text(), 0.0, 1.0).pin(Some(0.0), None, None, Some(0.0)))
}

fn pill(key: String) -> El {
    row()
        .key(key)
        .role("button")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(24.0)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(12.0)
        .fill(theme::surface())
        .hover_border(theme::input_edge())
        .border(1.0, theme::white(0.0))
}

fn one(
    s: &State,
    place: &str,
    channel: &Id,
    message: &Message,
    reaction: &Reaction,
    me: &Id,
    extras: bool,
) -> El {
    let mine = reaction.users.contains(me);
    let (channel, ts, name) = (channel.clone(), message.ts, reaction.name.clone());
    let label = format!("{} reacted with :{name}:", who(s, reaction, me));
    let anchor = format!("{place}reaction-{ts}-{name}");
    let over = (anchor.clone(), channel.clone(), name.clone());
    let count = text(reaction.count.to_string())
        .font(if mine {
            theme::SMALL_BOLD
        } else {
            theme::SMALL
        })
        .color(theme::text());
    let mut out = pill(anchor)
        .label(label)
        .on_hover_change(move |s: &mut State, on, tx: &mut Tx| {
            let (anchor, channel, name) = over.clone();
            let known = s.messages.hint.as_ref();
            if on {
                let since = tx.clock();
                s.messages.hint = Some(Hint {
                    anchor,
                    channel,
                    ts,
                    name,
                    since,
                    shown: false,
                });
                tx.wake_at(since + DELAY);
            } else if known.is_some_and(|hint| hint.anchor == anchor) {
                s.messages.hint = None;
            }
        })
        .child(if s.store().prefs.plain_emoji {
            let name = format!(":{}:", reaction.name);
            text(name).font(theme::SMALL).color(theme::muted())
        } else {
            body::emoji(s, &reaction.name, 16.0)
        })
        .child(count);
    if mine {
        out = out.fill(theme::accent());
    }
    if extras {
        let extras = s.plugins.reaction_extra::<State>(reaction);
        if !extras.is_empty() {
            out = out.child(el().child(row().gap(2.0).children(extras)));
        }
    }
    out.on_press(move |s: &mut State| s.react(&channel, ts, &name))
}

/// `You, Ada and Leo`.
fn who(s: &State, reaction: &Reaction, me: &Id) -> String {
    let mut names: Vec<String> = Vec::new();
    if reaction.users.contains(me) {
        names.push(if reaction.users.len() == 1 && reaction.count == 1 {
            "You (click to remove)".to_owned()
        } else {
            "You".to_owned()
        });
    }
    let others = reaction.users.iter().filter(|user| *user != me);
    names.extend(
        others
            .take(MAX_NAMES)
            .map(|user| s.user_name(user).to_string()),
    );
    let more = (reaction.count as usize).saturating_sub(names.len());
    if more > 0 {
        names.push(format!("{more} other{}", if more == 1 { "" } else { "s" }));
    }
    join(&names)
}

/// `a, b and c`.
pub fn join(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_read_as_a_sentence() {
        let names = ["a", "b", "c"].map(str::to_owned);
        assert_eq!(join(&names), "a, b and c");
        assert_eq!(join(&names[..2]), "a and b");
        assert_eq!(join(&names[..1]), "a");
    }
}

//! The reactions under a message.

use rune::{Cursor, El, Tx, el, row, text};
use taut_plugins::Hook;
use taut_slack::Id;
use taut_slack::model::{Message, Reaction};

use super::body;
use crate::icons::Icon;
use crate::state::State;
use crate::{emoji_picker, theme};

/// Names that a tooltip lists before it counts the rest.
const MAX_NAMES: usize = 40;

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
        bar = bar.child(one(s, channel, message, reaction, &me, extras));
    }
    let anchor = format!("{place}add-{}", message.ts);
    let (key, channel, ts) = (anchor.clone(), channel.clone(), message.ts);
    bar.child(
        pill(anchor)
            .label("Add reaction…")
            .help("Add reaction…")
            .child(Icon::AddReaction.el(18.0, theme::muted()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let target = emoji_picker::Target::Reaction {
                    channel: channel.clone(),
                    ts,
                };
                emoji_picker::open(s, target, key.clone(), tx);
            }),
    )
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
    channel: &Id,
    message: &Message,
    reaction: &Reaction,
    me: &Id,
    extras: bool,
) -> El {
    let mine = reaction.users.contains(me);
    let (channel, ts, name) = (channel.clone(), message.ts, reaction.name.clone());
    let help = who(s, reaction, me);
    let count = text(reaction.count.to_string())
        .font(if mine {
            theme::SMALL_BOLD
        } else {
            theme::SMALL
        })
        .color(theme::text());
    let mut out = pill(format!("reaction-{name}"))
        .label(help.clone())
        .help(help)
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

/// `You, Ada and Leo reacted with :tada:`.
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
    let names = join(&names);
    format!("{names} reacted with :{}:", reaction.name)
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

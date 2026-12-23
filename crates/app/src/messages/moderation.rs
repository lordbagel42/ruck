//! What moderators do with a thread: they stop its replies, or hide it from everyone. Slack
//! offers this only for people that an admin gave these rights to.

use std::rc::Rc;

use rune::{Align, El, Side, Tx};
use taut_slack::store::Moderates;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::ui;

const BUTTON: &str = "thread-moderation";

/// Asks once per workspace what the user may do.
pub fn ask(s: &mut State) {
    if s.store().moderates.is_some() {
        return;
    }
    let me = s.store().me.to_string();
    s.store_mut().moderates = Some(Moderates::default());
    let params = vec![
        (
            "permissions",
            r#"["REVIEW_FLAGGED_CONTENT","LOCK_THREADS"]"#.to_owned(),
        ),
        ("user_id", me),
        ("as_admin", "true".to_owned()),
    ];
    s.ask("permissions/info", params, |s, answer, _| {
        let Ok(answer) = answer else { return };
        let allowed = answer["allowed"].as_array().into_iter().flatten();
        let allowed: Vec<_> = allowed.filter_map(|name| name.as_str()).collect();
        let hide = allowed.contains(&"REVIEW_FLAGGED_CONTENT");
        s.store_mut().moderates = Some(Moderates {
            lock: hide || allowed.contains(&"LOCK_THREADS"),
            hide,
        });
    });
}

/// The button in the header of a thread. Slack leaves it out where a bot started the thread and
/// did not say its workspace. Here it is there too.
pub fn button(s: &State, channel: &Id, root: Ts) -> Option<El> {
    let store = s.store();
    let first = store.message(channel, root)?;
    let may = store.moderates.is_some_and(|may| may.lock || may.hide);
    if !may || (first.reply_count == 0 && !first.locked) {
        return None;
    }
    let channel = channel.clone();
    let button = ui::icon_button(BUTTON, "Thread moderation", Icon::Gear);
    Some(button.on_press(move |s: &mut State, tx: &mut Tx| open(s, &channel, root, tx)))
}

pub fn open(s: &mut State, channel: &Id, root: Ts, tx: &mut Tx) {
    let may = s.store().moderates.unwrap_or_default();
    let locked = s.store().message(channel, root).is_some_and(|it| it.locked);
    let mut rows = vec![Row::Heading("Thread moderation".into())];
    if may.lock {
        let (label, detail) = if locked {
            (
                "Reactivate thread",
                "Members will be able to reply and react",
            )
        } else {
            (
                "Pause replies and reactions",
                "The thread will still be visible",
            )
        };
        let channel = channel.clone();
        let run = move |s: &mut State, _: &mut Tx| lock(s, &channel, root, !locked);
        rows.push(Item::plain(label, run).detail(detail).into());
    }
    if may.lock && may.hide {
        rows.push(Row::Line);
    }
    if may.hide {
        let channel = channel.clone();
        let run = move |s: &mut State, _: &mut Tx| hide(s, &channel, root);
        let detail = "Messages, replies, and reactions will be removed";
        rows.push(
            Item::plain("Hide thread", run)
                .detail(detail)
                .danger()
                .into(),
        );
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, BUTTON, Side::Bottom, Align::End);
}

/// Asks the user first, then Slack.
fn ask_first(s: &mut State, words: [&str; 3], method: &'static str, channel: &Id, root: Ts) {
    let channel = channel.clone();
    let run = move |s: &mut State, _: &mut Tx| {
        let params = vec![
            ("channel_id", channel.to_string()),
            ("thread_ts", root.to_string()),
        ];
        s.ask(method, params, |s, answer, tx| {
            if let Err(error) = answer {
                s.toast(format!("Slack did not change the thread: {error}"), tx);
            }
        });
    };
    let [title, text, ok] = words.map(str::to_owned);
    let danger = method != "moderation.locks.remove";
    let run = Rc::new(run);
    overlay::confirm(
        s,
        Confirm {
            title,
            text,
            ok,
            danger,
            run,
        },
    );
}

fn lock(s: &mut State, channel: &Id, root: Ts, on: bool) {
    let (method, words) = if on {
        let text = "Pause the thread to lock it and prevent additional replies and reactions. Members can still view the thread, and you can unlock it later if you want.";
        (
            "moderation.locks.create",
            ["Pause replies and reactions?", text, "Pause"],
        )
    } else {
        let text = "Unlock the thread so members can reply and react.";
        (
            "moderation.locks.remove",
            ["Reactivate thread", text, "Reactivate"],
        )
    };
    ask_first(s, words, method, channel, root);
}

fn hide(s: &mut State, channel: &Id, root: Ts) {
    let text = "The entire thread, including all replies and reactions, will not be visible to anyone in your organization. Proceed with caution, as this cannot be undone.";
    let words = ["Hide thread?", text, "Hide"];
    ask_first(s, words, "moderation.thread.hide", channel, root);
}

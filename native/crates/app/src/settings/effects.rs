//! What the preferences do where no view owns the effect.

use std::rc::Rc;

use rune::{LiveRegion, Tx};
use taut_slack::engine::{Cmd, Event};

use super::set;
use crate::overlay::{self, Confirm, Never, Overlay};
use crate::state::{Page, State};
use crate::{messages::body, ui};

/// Uses what changes the whole window, at the start and after each change.
pub fn sync(s: &mut State, tx: &mut Tx) {
    super::appearance::sync_font(s, tx);
    let locale = s.store().pref_text("locale").to_owned();
    crate::lang::set(&locale);
    let still = !s.store().pref_on("a11y_animations", true);
    if s.settings.still != still {
        s.settings.still = still;
        tx.set_animated_images_paused(still);
    }
}

/// The workspace is there.
pub fn booted(s: &mut State) {
    follow_zone(s);
    if s.store().pref_on("confirm_user_marked_away", false) {
        let params = vec![("user", s.store().me.to_string())];
        s.ask("users.getPresence", params, |s, answer, tx| {
            if answer.is_ok_and(|answer| answer["manual_away"] == true) {
                ask_active(s, tx);
            }
        });
    }
}

/// Tells Slack where this computer is, unless the user picked a time zone.
fn follow_zone(s: &State) {
    if !s.store().pref_on("set_tz_automatically", true) || rune::is_headless() {
        return;
    }
    let Ok(here) = iana_time_zone::get_timezone() else {
        return;
    };
    // An empty one means that Slack did not say, which is no reason to change it.
    let known = s.store().pref_text("tz").to_owned();
    if !known.is_empty() && known != here && here.contains('/') {
        set(s, "tz", &here);
    }
}

fn ask_active(s: &mut State, tx: &mut Tx) {
    let ask = Confirm {
        title: "Set yourself to active?".into(),
        text: "You’re currently set to away, but it looks like you’re back. Want to update your availability?".into(),
        ok: "Set to Active".into(),
        danger: false,
        run: Rc::new(|s, _| s.send(Cmd::SetAway(false))),
    };
    let never = Never {
        label: "Don’t ask again",
        cancel: "No Thanks",
        pref: "confirm_user_marked_away",
        value: "false",
    };
    tx.instant();
    overlay::push(s, Overlay::Prompt(ask, never));
}

/// Gives a new message in the open conversation to the screen reader.
pub fn read_out(s: &State, event: &Event, tx: &mut Tx) {
    let Event::Message { channel, message } = event else {
        return;
    };
    let here = s.page == Page::Channel(channel.clone()) && s.window_focused;
    let mine = message.user.as_ref() == Some(&s.store().me);
    if here
        && !mine
        && !message.is_reply()
        && !message.is_system()
        && s.store().pref_on("a11y_dm_read_out", true)
    {
        let words = body::plain(s, &message.body);
        tx.announce(
            format!("{}: {words}", ui::author(s, message)),
            LiveRegion::Polite,
        );
    }
}

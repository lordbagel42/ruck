//! States of a huddle for snapshots. All but `huddle` and `huddle-invite` show its own window.
//! Take them with `--size 1100x760`, or `565x356` for the small one.

use rune::Tx;
use taut_huddle::Voice;
use taut_slack::Id;

use super::{Link, Panel, RAISED_HAND, panels, react, set_sticker};
use crate::overlay;
use crate::state::State;

/// Goes into the huddle of #general, then does more once two others are there.
fn then(s: &mut State, tx: &mut Tx, run: fn(&mut State, &mut Tx)) {
    let channel = general(s);
    s.huddle.stages = true;
    super::enter(s, &channel, tx);
    wait(s, run);
}

/// The same in the huddle's own window.
fn pose(s: &mut State, tx: &mut Tx, run: fn(&mut State, &mut Tx)) {
    s.huddle.poses = true;
    then(s, tx, run);
    overlay::moved(s, true);
}

fn general(s: &State) -> Id {
    let store = s.store();
    let mut channels = store.channels();
    let found = channels.find(|channel| channel.name == "general");
    found.map(|channel| channel.id.clone()).unwrap_or_default()
}

fn wait(s: &mut State, run: fn(&mut State, &mut Tx)) {
    s.ask("api.test", Vec::new(), move |s, _, tx| {
        let live = s.huddle.live.as_ref();
        let live = live.filter(|live| live.link == Link::Good);
        let count = live.map_or(0, |live| live.people.len());
        if count == 1
            && !s.huddle.met
            && let Some(mock) = &s.mock
        {
            let channel = general(s);
            mock.come("UADA", &channel, Voice::Tone(300.0), false);
            mock.come("UWREN", &channel, Voice::Silence, true);
            s.huddle.met = true;
        }
        if count >= 3 {
            run(s, tx);
            s.huddle.stages = false;
        } else {
            std::thread::sleep(std::time::Duration::from_millis(10));
            wait(s, run);
        }
    });
}

pub fn plain(s: &mut State, tx: &mut Tx) {
    then(s, tx, |_, _| {});
}

pub fn window(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |_, _| {});
}

pub fn marks(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        set_sticker(s, RAISED_HAND, tx);
        react(s, "tada", tx);
    });
}

/// What happened in the huddle, in the tab of a plugin.
pub fn activity(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        react(s, "tada", tx);
        if let Some(live) = &mut s.huddle.live {
            live.tab = Some("HuddleActivity".into());
        }
    });
}

pub fn stickers(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| panels::open(s, Panel::Stickers, tx));
}

pub fn people(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| panels::open(s, Panel::People, tx));
}

pub fn health(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| panels::open(s, Panel::Health, tx));
}

pub fn more(s: &mut State, tx: &mut Tx) {
    pose(s, tx, panels::open_more);
}

pub fn audio(s: &mut State, tx: &mut Tx) {
    pose(s, tx, panels::open_audio);
}

/// Ada is in a huddle and asks the user to come.
pub fn invite(s: &mut State, _: &mut Tx) {
    let channel = general(s);
    if let Some(mock) = &s.mock {
        mock.come("UADA", &channel, Voice::Silence, false);
        mock.call("UADA", &channel);
    }
}

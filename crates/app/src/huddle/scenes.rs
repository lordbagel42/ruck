//! States of a huddle for snapshots. All but `huddle` and `huddle-invite` show its own window.
//! Take them with `--size 1100x760`, or `565x356` for the small one.

use rune::Tx;
use taut_huddle::Voice;
use taut_slack::Id;
use taut_slack::huddles::{Draw, DrawKind, MOMENTS, Peer};

use super::health::{self, Section};
use super::{Link, Panel, RAISED_HAND, moods, panels, react, set_sticker, video};
use crate::state::State;
use crate::{emoji_picker, feedback, overlay};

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

/// The window before the user goes into a huddle where others are.
pub fn lobby(s: &mut State, tx: &mut Tx) {
    s.huddle.poses = true;
    s.huddle.stages = true;
    drop(s.store_mut().set_pref(super::lobby::PREF, true));
    let channel = general(s);
    super::enter(s, &channel, tx);
    overlay::moved(s, true);
    if let Some(mock) = &s.mock {
        mock.come("UADA", &channel, Voice::Silence, false);
        mock.come("UWREN", &channel, Voice::Silence, true);
        mock.come("USAM", &channel, Voice::Silence, true);
    }
    wait_for_people(s, channel);
}

fn wait_for_people(s: &mut State, channel: Id) {
    s.ask("api.test", Vec::new(), |s, _, _| {
        let count = s.store().huddle(&channel).map_or(0, |it| it.people.len());
        if count < 3 {
            std::thread::sleep(std::time::Duration::from_millis(10));
            wait_for_people(s, channel);
        } else {
            s.huddle.stages = false;
        }
    });
}

pub fn lobby_camera(s: &mut State, tx: &mut Tx) {
    lobby(s, tx);
    super::video::look_at(s, None);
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
            films(s);
        } else {
            std::thread::sleep(std::time::Duration::from_millis(10));
            wait(s, run);
        }
    });
}

/// A huddle about a thread, in the main window. The user is not in it.
pub fn thread(s: &mut State, tx: &mut Tx) {
    let channel = general(s);
    let root = {
        let store = s.store();
        let messages = store.timeline(&channel).map(|timeline| &timeline.messages);
        let found = messages.and_then(|all| all.iter().rev().find(|one| one.reply_count > 0));
        found.map(|message| message.ts)
    };
    let Some(root) = root else { return };
    s.huddle.stages = true;
    super::enter_from(s, &channel, Some(root), tx);
    s.open_thread(&channel, root, tx);
    wait(s, |s, tx| {
        super::leave(s, tx);
        s.huddle.stages = false;
    });
}

/// Waits until each video that a scene turned on has a picture.
fn films(s: &mut State) {
    s.ask("api.test", Vec::new(), |s, _, _| {
        let live = s.huddle.live.as_ref();
        let preview = s.huddle.preview.as_ref();
        let preview = usize::from(preview.is_some_and(|preview| preview.place.size().is_some()));
        if live.is_some_and(|live| live.videos.count_shown() + preview < s.huddle.films) {
            std::thread::sleep(std::time::Duration::from_millis(10));
            films(s);
        } else {
            s.huddle.stages = false;
        }
    });
}

/// Turns videos of the others on.
fn film(s: &mut State, videos: &[(&str, bool)]) {
    s.huddle.films = videos.len();
    if let Some(mock) = &s.mock {
        for (user, screen) in videos {
            mock.film(user, *screen, true);
        }
    }
}

fn go_away(s: &mut State, tx: &mut Tx) {
    if let Some(place) = s.places().into_iter().find(|place| !place.open) {
        s.open_workspace(&place.id, tx);
    }
}

/// The huddle goes on while another workspace is open.
pub fn away(s: &mut State, tx: &mut Tx) {
    pose(s, tx, go_away);
}

/// The same in the main window.
pub fn away_bar(s: &mut State, tx: &mut Tx) {
    then(s, tx, go_away);
}

/// The user and Ada have their cameras on.
pub fn cameras(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        film(s, &[("UADA", false)]);
        s.huddle.films += 1;
        video::toggle_camera(s, tx);
    });
}

/// Ada shares her screen, and two others have their cameras on.
pub fn share(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, _| {
        film(s, &[("UADA", true), ("UADA", false), ("UWREN", false)]);
    });
}

/// Ada shares her screen, and Wren draws on it. The user can draw too.
pub fn draw(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, _| {
        film(s, &[("UADA", true)]);
        let live = s.huddle.live.as_ref();
        let person = live.and_then(|live| live.people.iter().find(|one| &*one.user == "UADA"));
        let on = person.map_or_else(String::new, |person| person.attendees[0].clone());
        let Some(mock) = &s.mock else { return };
        let hue = Draw {
            hue: 200,
            ..Draw::of(DrawKind::Hue)
        };
        let waves = (0..6).map(|n| {
            let (from, up) = (0.3 + 0.05 * f64::from(n), f64::from(n % 2) * 0.2);
            let (top, low) = (0.4 + up, 0.6 - up);
            Draw::curve([
                [from, low],
                [from, top],
                [from + 0.05, low],
                [from + 0.05, top],
            ])
        });
        for draw in std::iter::once(hue).chain(waves) {
            let draw = Draw {
                on: on.clone(),
                ..draw
            };
            mock.tell("UWREN", MOMENTS, &Peer::draws("", draw).write());
        }
        if let Some(live) = &mut s.huddle.live {
            live.drawing.on = true;
        }
    });
}

/// The user shares their own screen.
pub fn sharing(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        s.huddle.films = 1;
        video::toggle_screen(s, tx);
    });
}

pub fn camera(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        s.huddle.films = 1;
        panels::open_video(s, tx);
    });
}

/// The camera that the user looks at does not start.
pub fn camera_missing(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        panels::open_video(s, tx);
        if let Some(preview) = &mut s.huddle.preview {
            preview.problem = Some(video::NO_CAMERA.to_owned());
        }
    });
}

/// The user reports a bug in the huddle's window.
pub fn report(s: &mut State, tx: &mut Tx) {
    pose(s, tx, feedback::scene_whole);
}

/// The same, while they choose what is wrong.
pub fn report_pick(s: &mut State, tx: &mut Tx) {
    pose(s, tx, feedback::open);
}

/// The computer has no camera.
pub fn no_camera(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        video::filmed(s, taut_huddle::Filming::Missing, tx)
    });
}

/// macOS does not let Ruck use the camera.
pub fn forbidden_camera(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        video::filmed(s, taut_huddle::Filming::Forbidden, tx)
    });
}

/// The preferences over the huddle.
pub fn preferences(s: &mut State, tx: &mut Tx) {
    pose(s, tx, super::open_preferences);
}

pub fn plain(s: &mut State, tx: &mut Tx) {
    then(s, tx, |_, _| {});
}

pub fn window(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |_, _| {});
}

pub fn marks(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, _| {
        set_sticker(s, RAISED_HAND);
        react(s, "tada");
        if let Some(live) = &mut s.huddle.live {
            live.pins.push("UWREN".into());
        }
    });
}

/// What happened in the huddle, in the tab of a plugin.
pub fn activity(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, _| {
        react(s, "tada");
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

/// One part of the connection panel is open.
fn section(s: &mut State, section: Section, tx: &mut Tx) {
    panels::open(s, Panel::Health, tx);
    s.huddle.checkup.section = Some(section);
}

/// The picker behind the smiley shows the GIFs, and Ada sent one.
pub fn gifs(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        let url = s.store().team.icon.clone().unwrap_or_default();
        let base = url.split("/public/").next().unwrap_or_default().to_owned();
        let now = super::clock(s);
        if let Some(live) = &mut s.huddle.live {
            let url = format!("{base}/public/gif/ada-440x320.gif");
            super::show_gif(live, &"UADA".into(), &url, now);
        }
        s.huddle.mood = moods::Mood::Gifs;
        let target = emoji_picker::Target::Huddle;
        emoji_picker::open(s, target, "huddle-emoji", tx);
    });
}

/// The picker behind the smiley shows the effects.
pub fn effects(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        s.huddle.mood = moods::Mood::Effects;
        let target = emoji_picker::Target::Huddle;
        emoji_picker::open(s, target, "huddle-emoji", tx);
    });
}

pub fn themes(s: &mut State, tx: &mut Tx) {
    pose(s, tx, super::themes::open);
}

pub fn scenery(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        s.prefs.scenery = "TOKYO_SIGHT".to_owned();
        s.huddle.films = 1;
        super::scenery::open(s, tx);
    });
}

/// Confetti for everyone.
pub fn confetti(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, _| moods::show(s, "tada"));
}

pub fn network(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| section(s, Section::Network, tx));
}

pub fn system(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| section(s, Section::System, tx));
}

pub fn devices(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| section(s, Section::Devices, tx));
}

/// The videos are off, although two people have their cameras on.
pub fn audio_only(s: &mut State, tx: &mut Tx) {
    pose(s, tx, |s, tx| {
        film(s, &[("UADA", false)]);
        s.huddle.films = 0;
        health::set_audio_only(s, true, tx);
        panels::open(s, Panel::Health, tx);
    });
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

/// Goes into a huddle with somebody who has no account, which waits in a place of its own.
fn meet_outsider(s: &mut State, run: fn(&mut State, &mut Tx)) {
    let place = s.mock.as_ref().map(|mock| mock.open_outside());
    let Some(place) = place.map(Id::new) else {
        return;
    };
    s.huddle.poses = true;
    s.huddle.stages = true;
    s.huddle.met = true;
    fn join(s: &mut State, place: Id, run: fn(&mut State, &mut Tx)) {
        s.ask("api.test", Vec::new(), move |s, _, tx| {
            let ready = {
                let store = s.store();
                let count = store.huddle(&place).map(|huddle| huddle.people.len());
                count == Some(2) && store.user("U0900PIPER").is_some()
            };
            if ready {
                super::enter(s, &place, tx);
                wait(s, run);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                join(s, place, run);
            }
        });
    }
    join(s, place, run);
    overlay::moved(s, true);
}

pub fn outside(s: &mut State, _: &mut Tx) {
    meet_outsider(s, |_, _| {});
}

pub fn outside_end(s: &mut State, _: &mut Tx) {
    meet_outsider(s, |s, tx| super::window::open_end(s, "huddle-end", tx));
}

pub fn outside_remove(s: &mut State, _: &mut Tx) {
    meet_outsider(s, |s, _| {
        super::window::ask_to_remove(s, &Id::new("U0900PIPER"))
    });
}

//! What opens over the buttons of the huddle's window.

use rune::{Align, Cx, El, Side, SurfaceFit, TextEdit, Tx, col, el, row, spacer, text};
use taut_slack::Id;

use super::window::{TITLE, TOOLBAR};
use super::{health, scenery, themes, video};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{invite, theme};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Panel {
    Stickers,
    People,
    Themes,
    /// The connection and the devices.
    Health,
    Topic,
    /// The user's camera before the others see it.
    Camera,
    /// What shows behind the user in their video.
    Scenery,
}

/// Slack's stickers, with its words for them.
pub const STICKERS: [(&str, &str); 5] = [
    ("raised_hand", "Raise hand"),
    ("coffee", "Be right back"),
    ("+1", "Yes"),
    ("-1", "No"),
    ("white_check_mark", "Done"),
];

pub fn open(s: &mut State, panel: Panel, tx: &mut Tx) {
    tx.instant();
    overlay::moved(s, true);
    overlay::push(s, Overlay::Huddle(panel));
}

pub fn view(s: &State, panel: Panel, cx: &mut Cx<State>) -> El {
    match panel {
        Panel::Stickers => stickers(s),
        Panel::People => people(s),
        Panel::Health => health::view(s, cx),
        Panel::Topic => topic(s),
        Panel::Themes => themes::view(s),
        Panel::Camera => camera(s, cx),
        Panel::Scenery => scenery::view(s, cx),
    }
}

pub fn panel(key: &'static str, label: &str, anchor: &str, align: Align) -> El {
    ui::surface(col())
        .key(key)
        .role("dialog")
        .label(label)
        .anchored_fit(anchor, Side::Top, align, 8.0)
        .modal_tx(true, overlay::close)
        .radius(8.0)
}

fn stickers(s: &State) -> El {
    let own = s.huddle.live.as_ref().and_then(|live| live.sticker.clone());
    let button = |(emoji, word): (&'static str, &'static str)| {
        let on = own.as_deref() == Some(emoji);
        let button = ui::plain_button(format!("sticker-{emoji}"), word)
            .checked(on)
            .w(146.0)
            .h(48.0)
            .radius(8.0)
            .fill(theme::raised())
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                super::set_sticker(s, emoji);
                overlay::close(s, tx);
            })
            .child(
                row()
                    .w_full()
                    .px(14.0)
                    .gap(8.0)
                    .center_y()
                    .child(body::emoji(s, emoji, 22.0))
                    .child(text(word).font(theme::LABEL_BOLD).color(theme::text())),
            );
        if on {
            button.border(2.0, theme::link())
        } else {
            button
        }
    };
    let lines = STICKERS.chunks(2).map(|line| {
        row()
            .gap(14.0)
            .children(line.iter().map(|one| button(*one)))
    });
    panel(
        "huddle-sticker-panel",
        "Stickers",
        "huddle-stickers",
        Align::End,
    )
    .w(322.0)
    .fill(theme::bg())
    .px(8.0)
    .pb(12.0)
    .gap(14.0)
    .child(
        row()
            .w_full()
            .h(36.0)
            .pl(6.0)
            .center_y()
            .child(
                text("Stickers stay on until you remove them.")
                    .font(theme::SMALL)
                    .color(theme::muted()),
            )
            .child(spacer())
            .child(
                ui::icon_button("stickers-close", "Close", Icon::Close).on_press(overlay::close),
            ),
    )
    .children(lines)
}

fn people(s: &State) -> El {
    let users: Vec<(Id, bool)> = s.huddle.live.as_ref().map_or_else(Vec::new, |live| {
        let people = live.people.iter();
        people.map(|one| (one.user.clone(), one.muted)).collect()
    });
    let line = |key: String, face: El, name: String, detail: String| {
        row()
            .key(key)
            .role("listitem")
            .label(format!("{name}, {detail}"))
            .w_full()
            .h(52.0)
            .px(20.0)
            .gap(12.0)
            .center_y()
            .child(face)
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(
                        text(name)
                            .font(theme::BODY_BOLD)
                            .color(theme::text())
                            .truncate(),
                    )
                    .child(
                        text(detail)
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .truncate(),
                    ),
            )
    };
    let plate = el()
        .size(36.0, 36.0)
        .center()
        .radius(6.0)
        .fill(theme::hex(0xe8_f5_fa))
        .child(Icon::AddPerson.el(18.0, theme::hex(0x12_64_a3)));
    let invite = line(
        "huddle-invite".into(),
        plate,
        "Invite people".into(),
        "They’ll receive a notification to join.".into(),
    )
    .role("button")
    .focusable(true)
    .press_on_return()
    .cursor(rune::Cursor::Pointer)
    .hover_fill(theme::hover())
    .on_press(open_invite);
    let store = s.store();
    let rows = users.into_iter().map(|(user, muted)| {
        let known = store.user(&user);
        let title = known.map(|user| user.title.clone()).unwrap_or_default();
        let mut name = s.user_name(&user).to_string();
        if user == store.me {
            name.push_str(" (you)");
        }
        let face = ui::avatar(&s.pictures, known.map(|user| &**user), 36.0);
        line(format!("huddle-person-{user}"), face, name, title)
            .children(muted.then(|| Icon::MicOff.el(16.0, theme::muted())))
    });
    panel(
        "huddle-people-panel",
        "People in the huddle",
        "huddle-members",
        Align::Start,
    )
    .w(328.0)
    .py(10.0)
    .child(
        ui::scroller("huddle-people-list")
            .child(invite)
            .children(rows),
    )
}

fn open_invite(s: &mut State, tx: &mut Tx) {
    // The window looks for people in the open workspace.
    super::go_home(s, tx);
    let Some(live) = &s.huddle.live else { return };
    let channel = live.channel.clone();
    if matches!(s.overlay, Some(Overlay::Huddle(_))) {
        overlay::close(s, tx);
    }
    invite::open_huddle(s, &channel, tx);
}

// ---- menus ----

pub fn device_rows(s: &State, input: bool) -> Vec<Row> {
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    let (title, devices, used) = if input {
        ("Microphone", &known.inputs, &s.prefs.microphone)
    } else {
        ("Speaker", &known.outputs, &s.prefs.speaker)
    };
    let mut rows = vec![
        Row::Heading(title.into()),
        Item::plain("System default", move |s, _| {
            super::use_device(s, input, None)
        })
        .checked(used.is_none())
        .into(),
    ];
    rows.extend(devices.iter().map(|device| {
        let id = device.id.clone();
        Item::plain(device.name.clone(), move |s, _| {
            super::use_device(s, input, Some(id.clone()));
        })
        .checked(Some(&device.id) == used.as_ref())
        .into()
    }));
    rows
}

pub fn open_audio(s: &mut State, tx: &mut Tx) {
    super::look_for_devices(s);
    overlay::moved(s, true);
    let mut rows = device_rows(s, true);
    rows.push(Row::Line);
    rows.extend(device_rows(s, false));
    rows.push(Row::Line);
    rows.push(Item::plain("Audio & video preferences", super::open_preferences).into());
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "huddle-audio", Side::Top, Align::Center);
}

pub fn open_video(s: &mut State, tx: &mut Tx) {
    super::look_for_devices(s);
    let camera = s.prefs.camera.clone();
    video::look_at(s, camera);
    open(s, Panel::Camera, tx);
}

fn camera(s: &State, cx: &Cx<State>) -> El {
    let Some(preview) = &s.huddle.preview else {
        return el();
    };
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    let name = known
        .cameras
        .iter()
        .find(|camera| Some(&camera.id) == preview.camera.as_ref())
        .or(known.cameras.first())
        .map_or("No cameras found", |camera| camera.name.as_str());
    let (width, height) = cx.window_size();
    // The small window has no room for all of it below each other.
    let low = height < 480.0;
    let side = if low {
        // The buttons beside it are up to 222 wide.
        let room = (width - 274.0).min(height - TITLE - TOOLBAR - 40.0);
        room.min(216.0)
    } else {
        216.0
    };
    let film = preview
        .place
        .el(side, side, cx.env().scale, SurfaceFit::Fill)
        .radius(4.0)
        .clip_rounded(4.0);
    let state = match &preview.problem {
        Some(why) => Some(why.as_str()),
        None if preview.place.is_live() => None,
        None => Some("Starting the camera…"),
    };
    let on = s
        .huddle
        .live
        .as_ref()
        .is_some_and(|live| live.videos.camera.is_some());
    let picture = el()
        .size(side, side)
        .radius(4.0)
        .fill(theme::surface())
        .children(state.map(|state| {
            el().px(12.0)
                .py(12.0)
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .child(
                    text(state)
                        .role("status")
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                )
        }))
        .children(preview.problem.is_none().then_some(film));
    let title = text("Camera source")
        .font(theme::BODY_BOLD)
        .color(theme::text());
    let source = ui::select("huddle-camera-source", name).on_press(choose_previewed);
    let scenery =
        row().child(ui::link("huddle-camera-scenery", "Video background").on_press(scenery::open));
    let buttons = row()
        .w_full()
        .pt(4.0)
        .gap(8.0)
        .justify_end()
        .child(ui::button("huddle-camera-dismiss", "Dismiss", Look::Plain).on_press(overlay::close))
        .child(
            ui::button(
                "huddle-camera-use",
                if on { "Switch Camera" } else { "Turn On" },
                Look::Primary,
            )
            .default_button()
            .on_press(|s: &mut State, tx: &mut Tx| {
                let preview = s.huddle.preview.take();
                overlay::close(s, tx);
                video::use_camera(s, preview.and_then(|preview| preview.camera), tx);
            }),
        );
    let panel = panel(
        "huddle-camera-panel",
        "Video settings",
        "huddle-video",
        Align::Center,
    )
    .padding(12.0);
    if low {
        let rest = col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .min_h(side)
            .gap(8.0)
            .child(title)
            .child(source)
            .child(scenery)
            .child(spacer())
            .child(buttons);
        let beside = row().w_full().gap(12.0).child(picture).child(rest);
        return panel.w((width - 16.0).min(480.0)).child(beside);
    }
    panel
        .w(240.0)
        .gap(8.0)
        .child(picture)
        .child(title)
        .child(source)
        .child(scenery)
        .child(buttons)
}

/// The name of the microphone or speaker in use.
pub fn device_name(s: &State, input: bool) -> String {
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    let (devices, used) = if input {
        (&known.inputs, &s.prefs.microphone)
    } else {
        (&known.outputs, &s.prefs.speaker)
    };
    let mut devices = devices.iter();
    let found = devices.find(|device| Some(&device.id) == used.as_ref());
    found
        .map_or("System default", |device| device.name.as_str())
        .to_owned()
}

/// Opens the list of microphones or speakers under the button with this key.
pub fn choose_device(s: &mut State, input: bool, anchor: &'static str, tx: &mut Tx) {
    let rows = device_rows(s, input);
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
}

/// Chooses the camera for the next video, or switches the running one.
pub fn choose_camera(s: &mut State, anchor: &'static str, tx: &mut Tx) {
    let used = s.prefs.camera.clone();
    let rows = camera_rows(s, used.as_ref(), |s, id, tx| {
        let live = s.huddle.live.as_ref();
        if live.is_some_and(|live| live.videos.camera.is_some()) {
            video::use_camera(s, Some(id), tx);
        } else {
            s.prefs.camera = Some(id);
        }
    });
    if rows.is_empty() {
        return;
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
}

pub fn camera_rows(
    s: &State,
    used: Option<&String>,
    run: fn(&mut State, String, &mut Tx),
) -> Vec<Row> {
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    let rows = known.cameras.iter().enumerate().map(|(at, camera)| {
        let id = camera.id.clone();
        let on = Some(&id) == used || used.is_none() && at == 0;
        Item::plain(camera.name.clone(), move |s, tx| run(s, id.clone(), tx))
            .checked(on)
            .into()
    });
    rows.collect()
}

fn choose_previewed(s: &mut State, tx: &mut Tx) {
    let used = s
        .huddle
        .preview
        .as_ref()
        .map(|preview| preview.camera.clone());
    let used = used.flatten();
    let rows = camera_rows(s, used.as_ref(), |s, id, _| video::look_at(s, Some(id)));
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "huddle-camera-source", Side::Bottom, Align::Start);
}

pub fn toggle_self(s: &mut State) {
    if let Some(live) = &mut s.huddle.live {
        live.hides_self = !live.hides_self;
    }
}

pub fn open_more(s: &mut State, tx: &mut Tx) {
    let Some(live) = &s.huddle.live else { return };
    let (channel, to, hidden) = (live.channel.clone(), live.channel.clone(), live.hides_self);
    let facts = super::at_home(s, |s| {
        let topic = s.store().huddle(&channel).map(|huddle| huddle.name.clone());
        (ui::place_name(s, &channel), super::link(s, &channel), topic)
    });
    let Some((place, link, topic)) = facts else {
        return;
    };
    let topic = if topic.is_some_and(|topic| !topic.is_empty()) {
        "Edit topic"
    } else {
        "Add topic"
    };
    overlay::moved(s, true);
    let rows = vec![
        Item::plain("Invite people", open_invite).into(),
        Item::plain("Copy huddle link", move |s, tx| {
            menus::copy(s, link.clone(), "the link", tx);
        })
        .into(),
        Item::plain(format!("Go to {place}"), move |s, tx| {
            overlay::moved(s, false);
            tx.focus_window("main");
            super::go_home(s, tx);
            s.open_channel(&to, tx);
        })
        .into(),
        Row::Line,
        Item::plain(topic, open_topic).into(),
        Item::plain("Choose a huddle theme", themes::open).into(),
        Item::plain("Video background", scenery::open).into(),
        Item::plain("Connection and devices", |s, tx| open(s, Panel::Health, tx)).into(),
        Item::plain(
            if hidden {
                "Show self-view"
            } else {
                "Hide self-view"
            },
            |s, _| {
                toggle_self(s);
            },
        )
        .into(),
        Row::Line,
        Item::plain("Small window", |s, tx| super::resize(s, false, tx)).into(),
        Item::plain("Large window", |s, tx| super::resize(s, true, tx)).into(),
        Row::Line,
        Item::plain("Huddle preferences", super::open_preferences).into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "huddle-more", Side::Top, Align::Center);
}

// ---- the topic ----

fn open_topic(s: &mut State, tx: &mut Tx) {
    let Some(live) = &s.huddle.live else { return };
    let topic = s.draw_at(&live.team, |s| {
        let store = s.store();
        store
            .huddle(&live.channel)
            .map(|huddle| huddle.name.clone())
    });
    s.huddle.topic = TextEdit::new(topic.flatten().unwrap_or_default());
    overlay::push(s, Overlay::Huddle(Panel::Topic));
    tx.focus_when_shown("huddle-topic", true);
}

fn save_topic(s: &mut State, tx: &mut Tx) {
    let Some(live) = &s.huddle.live else { return };
    let params = vec![
        ("room", live.room.clone()),
        ("room_name", s.huddle.topic.text.trim().to_owned()),
    ];
    overlay::close(s, tx);
    super::at_home(s, |s| {
        s.ask("screenhero.rooms.rename", params, |s, result, tx| {
            if let Err(error) = result {
                s.toast(format!("Could not change the topic. {error}"), tx);
            }
        });
    });
}

fn topic(s: &State) -> El {
    let field = ui::labeled_field(
        "huddle-topic",
        "Topic",
        "What is this huddle about?",
        &s.huddle.topic,
        |s| Some(&mut s.huddle.topic),
    );
    ui::modal(
        "huddle-topic-window",
        "Huddle topic",
        420.0,
        vec![field],
        vec![
            ui::button("topic-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("topic-save", "Save", Look::Primary)
                .default_button()
                .on_press(save_topic),
        ],
        overlay::close,
    )
}

//! The huddle's own window: small with a row of faces, or large with a grid and the thread.

use std::rc::Rc;

use rune::{
    Align, Cx, El, ScrollSpec, Side, Span, SpanBox, SurfaceFit, Tx, col, el, row, spacer, text,
};
use taut_slack::Id;

use super::{
    Link, Live, Panel, RAISED_HAND, Reaction, health, moods, scenery, stage, themes, video,
};
use crate::icons::Icon;
use crate::keys::MAC;
use crate::menus::{self, Item, Row};
use crate::messages::{body, list, row::Spot};
use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;
use crate::{composer, emoji_picker, feedback, settings, theme, ui};

pub const TITLE: f32 = 31.0;
pub const TOOLBAR: f32 = 56.0;
const PANE: f32 = 360.0;
/// Slack keeps this much free under the grid, where reactions rise.
const CLEAR: f32 = 61.0;
const GAP: f32 = 16.0;
const SMALL_GAP: f32 = 8.0;
const SMALL_TILE: f32 = 150.0;
const LEAST_TILE: f32 = 106.0;

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    if let Some(lobby) = &s.huddle.lobby {
        let view = s.draw_at(lobby.place().0, |s| super::lobby::view(s, cx));
        return view.unwrap_or_else(el);
    }
    super::draw_at_home(s, |s| window(s, cx))
}

fn window(s: &State, cx: &mut Cx<State>) -> El {
    crate::view::set_mode(s, cx);
    let size = cx.window_size();
    let scale = cx.env().scale;
    let root = el()
        .key("huddle-root")
        .w_full()
        .h_full()
        .child(settings::backdrop(s, size));
    let Some(live) = &s.huddle.live else {
        return root;
    };
    live.videos.scale.set(scale);
    let large = size.0 >= 700.0 && size.1 >= 480.0;
    s.huddle.small.set(!large);
    let shared = stage::active(live, &s.store().me);
    if let Some(share) = shared.as_ref().filter(|_| live.look.full) {
        let tools = el()
            .hover_group()
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .h(TOOLBAR + 24.0)
            .justify_end()
            .child(
                toolbar(s, live, true, size.0)
                    .fill(s.prefs.chrome().window)
                    .group_opacity(0.0, 1.0),
            );
        let root = root
            .child(stage::view(s, live, share, size.0, size.1))
            .child(bubbles(s, live).pin(None, None, Some(10.0), Some(TOOLBAR + 10.0)))
            .child(tools)
            .child(moods::flying(s, live, size))
            .children(overlay::view(s, cx))
            .children(feedback::view(s, cx));
        live.videos.sweep();
        return root;
    }
    let content = if large {
        let pane = live.shows_thread && size.0 >= 860.0;
        let height = size.1 - TITLE - TOOLBAR;
        let beside = match (pane, &shared) {
            (true, _) => PANE,
            (false, Some(_)) => stage::STRIP,
            (false, None) => 0.0,
        };
        let room = size.0 - 8.0 - beside;
        let main = match &shared {
            Some(share) => stage::view(s, live, share, room, height),
            None => tiles(s, live, true, room, height),
        };
        let strip = shared.as_ref().filter(|_| !pane);
        row()
            .key("huddle-content")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(3.0)
            .child(
                row()
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .radius(6.0)
                    .clip_rounded(6.0)
                    .border(1.0, s.prefs.chrome().edge())
                    .child(main.grow(1.0).h_full())
                    .child(bubbles(s, live).pin(None, None, Some(beside + 10.0), Some(10.0)))
                    .children(strip.map(|share| stage::column(s, live, share, height)))
                    .children(pane.then(|| {
                        let line = shared.as_ref().map(|share| stage::line(s, live, share));
                        col()
                            .w(PANE)
                            .h_full()
                            .min_h(0.0)
                            .children(line)
                            .child(thread(s, live, cx).grow(1.0))
                    })),
            )
    } else {
        let height = size.1 - TITLE - TOOLBAR;
        let main = match &shared {
            Some(share) => stage::small(s, live, share, size.0, height),
            None => tiles(s, live, false, size.0, height),
        };
        el().w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(main)
            .child(bubbles(s, live).pin(None, None, Some(10.0), Some(10.0)))
    };
    let root = root
        .child(
            col()
                .w_full()
                .h_full()
                .min_h(0.0)
                .child(title(s, live, large))
                .child(content)
                .child(toolbar(s, live, large, size.0)),
        )
        .child(moods::flying(s, live, size))
        .children(overlay::view(s, cx))
        .children(feedback::view(s, cx));
    live.videos.sweep();
    root
}

/// `Huddle in general`, or the topic that somebody gave it.
pub fn name(s: &State, channel: &Id) -> String {
    let topic = s.store().huddle(channel).map(|huddle| huddle.name.clone());
    let (direct, outside) = {
        let store = s.store();
        let known = store.channel(channel);
        known.map_or((false, false), |known| (known.is_dm(), known.is_huddle))
    };
    let place = s.channel_name(channel);
    if outside {
        return place.to_string();
    }
    match topic.filter(|topic| !topic.is_empty()) {
        Some(topic) => format!("{topic} in {place}"),
        None if direct => format!("Huddle with {place}"),
        None => format!("Huddle in {place}"),
    }
}

fn title(s: &State, live: &Live, large: bool) -> El {
    let chrome = s.prefs.chrome();
    let detail = match live.link {
        Link::Connecting => "Connecting…".to_owned(),
        Link::Broken => "Reconnecting…".to_owned(),
        Link::Good if !live.microphone && !live.muted => "Can’t access microphone".to_owned(),
        Link::Good if large => super::people_count(live.people.len()),
        Link::Good => String::new(),
    };
    let size = ui::plain_button(
        "huddle-size",
        if large { "Make small" } else { "Make large" },
    )
    .size(26.0, 24.0)
    .hover_fill(chrome.plate(0.1))
    .child(if large { Icon::Shrink } else { Icon::Grow }.el(19.0, chrome.plate(0.75)))
    .on_press(move |s: &mut State, tx: &mut Tx| super::resize(s, !large, tx));
    let tools = row().center_y().child(feedback::button(s)).child(size);
    // The system draws its three buttons over the left side on macOS. Slack keeps both sides free
    // there, with the title in the middle.
    row()
        .key("huddle-title")
        .w_full()
        .h(TITLE)
        .pl(if MAC { 86.0 } else { 27.0 })
        .pr(if MAC { 86.0 } else { 20.0 })
        .center_y()
        .window_drag()
        .children(MAC.then(spacer))
        .child(Icon::Headphones.el(14.0, chrome.on_window).mr(3.0))
        .child(
            text(name(s, &live.channel))
                .role("heading")
                .font(theme::LABEL_BOLD)
                .color(chrome.on_window)
                .shrink()
                .truncate(),
        )
        .children((!detail.is_empty()).then(|| {
            text(detail)
                .key("huddle-link")
                .role("status")
                .font(theme::LABEL)
                .color(chrome.plate(0.7))
                .ml(8.0)
        }))
        .child(spacer())
        .child(if MAC {
            tools.pin(None, Some((TITLE - 28.0) / 2.0), Some(20.0), None)
        } else {
            tools
        })
}

// ---- the people ----

/// How many columns fill the place best, and how large the tiles are then.
pub fn grid(count: usize, width: f32, height: f32, gap: f32, most: f32) -> (usize, f32) {
    let mut best = (1, 0.0);
    for columns in 1..=count.max(1) {
        let rows = count.max(1).div_ceil(columns);
        let wide = (width - gap * (columns - 1) as f32) / columns as f32;
        let high = (height - gap * (rows - 1) as f32) / rows as f32;
        let size = wide.min(high).min(most).floor();
        if size > best.1 {
            best = (columns, size);
        }
    }
    best
}

/// Someone or something that has a tile.
pub enum Face {
    Person {
        user: Id,
        muted: bool,
        /// The word on a person who is not here yet.
        waits: Option<&'static str>,
    },
    /// A shared screen by its stream. None is the user's own.
    Screen(Option<u32>),
}

/// The place among the tiles, as in Slack's client. Equal people keep the order in which they came.
fn rank(live: &Live, user: &Id) -> u8 {
    if *user == live.me {
        0
    } else if live.pins.contains(user) {
        1
    } else if live.sticker_of(user) == Some(super::RAISED_HAND) {
        2
    } else if live.videos.camera_of(user, &live.me).is_some() {
        3
    } else {
        4
    }
}

/// Everyone and everything in the huddle, but not the screen that shows large.
pub fn faces(s: &State, live: &Live, large: Option<Option<u32>>) -> Vec<Face> {
    let store = s.store();
    let mut out = stage::others(live, &store.me, large);
    let alone = live.people.len() == 1;
    let mut people: Vec<_> = live.people.iter().collect();
    people.sort_by_key(|person| rank(live, &person.user));
    for person in people {
        if live.hides_self && person.user == store.me && !alone {
            continue;
        }
        out.push(Face::Person {
            user: person.user.clone(),
            muted: person.muted,
            waits: None,
        });
    }
    let huddle = store.huddle(&live.channel);
    for (user, answer) in huddle.into_iter().flat_map(|huddle| &huddle.invited) {
        let here = huddle.is_some_and(|huddle| huddle.people.contains(user));
        let word = match answer.as_str() {
            "pending" => "Invited",
            "joining_soon" => "Joining soon",
            "declined" => "Declined",
            _ => continue,
        };
        if !here && !live.people.iter().any(|person| person.user == *user) {
            out.push(Face::Person {
                user: user.clone(),
                muted: false,
                waits: Some(word),
            });
        }
    }
    out
}

/// The part of the tiles that shows, when there are too many for the place.
pub struct Page {
    size: usize,
    count: usize,
    at: usize,
}

impl Page {
    pub fn new(count: usize, size: usize, at: usize) -> Self {
        let last = count.div_ceil(size).max(1) - 1;
        Self {
            size,
            count,
            at: at.min(last),
        }
    }

    pub fn range(&self) -> std::ops::Range<usize> {
        let from = self.at * self.size;
        from..self.count.min(from + self.size)
    }

    /// The button to the next or the last page, if there is one.
    pub fn arrow(&self, next: bool, upright: bool) -> Option<El> {
        let to = if next {
            Some(self.at + 1).filter(|to| to * self.size < self.count)?
        } else {
            self.at.checked_sub(1)?
        };
        let (key, label) = if next {
            ("huddle-after", "Next page")
        } else {
            ("huddle-before", "Previous page")
        };
        let icon = match (upright, next) {
            (true, true) => Icon::Down,
            (true, false) => Icon::Up,
            (false, true) => Icon::Right,
            (false, false) => Icon::Left,
        };
        let button = ui::plain_button(key, label)
            .size(28.0, 28.0)
            .radius(8.0)
            .fill(theme::raised())
            .hover_brightness(1.2)
            .child(icon.el(18.0, theme::text()))
            .on_press(move |s: &mut State, _: &mut Tx| {
                if let Some(live) = &mut s.huddle.live {
                    live.page = to;
                }
            });
        Some(button)
    }
}

fn tiles(s: &State, live: &Live, large: bool, width: f32, height: f32) -> El {
    let faces = faces(s, live, None);
    let (gap, most, low) = if large {
        (GAP, f32::INFINITY, CLEAR)
    } else {
        (SMALL_GAP, SMALL_TILE, 4.0)
    };
    let (w, h) = if large {
        (width - 2.0 * GAP, height - 8.0 - CLEAR)
    } else {
        (width - 32.0, height - 36.0)
    };
    // As many as fit without too small tiles. The rest is on other pages.
    let least = if large { LEAST_TILE } else { 72.0 };
    let fits = |space: f32| ((space + gap) / (least + gap)).floor().max(1.0) as usize;
    let page = Page::new(faces.len(), (fits(w) * fits(h)).max(1), live.page);
    let shown = &faces[page.range()];
    let (columns, size) = grid(shown.len(), w, h, gap, most);
    let radius = if large { 12.0 } else { 4.0 };
    let rows = shown.chunks(columns).enumerate().map(|(at, line)| {
        row()
            .key(format!("huddle-line-{at}"))
            .gap(gap)
            .center()
            .children(line.iter().map(|face| tile(s, live, face, size, radius)))
    });
    let middle = Some(height / 2.0 - 14.0);
    el().key("huddle-people")
        .role("list")
        .label("People in the huddle")
        .w_full()
        .min_h(0.0)
        .children(themes::backdrop(s, live))
        .child(
            col()
                .w_full()
                .h_full()
                .gap(gap)
                .center()
                .pt(if large { 8.0 } else { 45.0 })
                .pb(low)
                .children(rows),
        )
        .children(
            page.arrow(false, false)
                .map(|arrow| arrow.pin(Some(4.0), middle, None, None)),
        )
        .children(
            page.arrow(true, false)
                .map(|arrow| arrow.pin(None, middle, Some(4.0), None)),
        )
        .children((!large).then(|| signal(live)))
        .children(outside_marks(s, live, large))
}

/// Tells that people without an account are here. A huddle for them also shows its members there.
fn outside_marks(s: &State, live: &Live, large: bool) -> Option<El> {
    let place = is_for_outsiders(s, live);
    let warned = has_outsiders(s, live);
    if !place && !warned {
        return None;
    }
    let words = "External people joined";
    let warning = warned.then(|| {
        let mark = row()
            .key("huddle-outsiders")
            .role("status")
            .label(words)
            .h(if large { 40.0 } else { 36.0 })
            .px(8.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(theme::yellow_wash())
            .border(1.0, theme::warning_edge())
            .child(Icon::Outsider.el(18.0, theme::orange()));
        if large {
            mark.child(text(words).font(theme::BODY_BOLD).color(theme::orange()))
        } else {
            mark.help(words)
        }
    });
    let members = (large && place).then(|| {
        ui::plain_button("huddle-members", "View members")
            .h(40.0)
            .px(8.0)
            .gap(4.0)
            .center_y()
            .radius(12.0)
            .fill(theme::bg())
            .outline(1.0, 0.0, theme::border())
            .hover_brightness(1.2)
            .child(Icon::Person.el(18.0, theme::text()))
            .child(
                text(live.people.len().to_string())
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .on_press(|s: &mut State, tx: &mut Tx| super::panels::open(s, Panel::People, tx))
    });
    let marks = row().gap(8.0).children(warning).children(members);
    Some(if large {
        marks.pin(None, Some(16.0), Some(15.0), None)
    } else {
        marks.pin(Some(24.0), Some(13.0), None, None)
    })
}

/// Whether the place exists only for a huddle with people without an account.
fn is_for_outsiders(s: &State, live: &Live) -> bool {
    let store = s.store();
    let place = store.channel(&live.channel);
    place.is_some_and(|place| place.is_huddle)
}

/// The person's camera, or else their picture.
pub fn face(s: &State, live: &Live, user: &Id, size: f32, radius: f32) -> El {
    let camera = live.videos.camera_of(user, &live.me);
    let camera = camera.filter(|_| !live.audio_only);
    // The call sends the video once a view shows its place, so the place is there from the start.
    let film = camera.map(|place| {
        let scale = live.videos.scale.get();
        let film = place.el(size, size, scale, SurfaceFit::Fill);
        film.radius(radius).clip_rounded(radius)
    });
    let avatar = {
        let store = s.store();
        let user = store.user(user).map(|user| &**user);
        ui::avatar(&s.pictures, user, size).radius(radius)
    };
    let whole = |el: El| el.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let starts = *user == live.me && camera.is_some_and(|place| !place.is_live());
    let spinner = starts.then(|| {
        let spinner = ui::spinner(if size < 80.0 { 24.0 } else { 56.0 }, theme::WHITE);
        whole(el().center().child(spinner.label("Starting the camera")))
    });
    // The avatar stays below, because the window can need a moment to draw its first video.
    el().size(size, size)
        .child(avatar)
        .children(spinner.map(|spinner| spinner.key("huddle-starts")))
        .children(film.map(|film| whole(film).key("huddle-film").a11y_hidden()))
}

pub fn tile(s: &State, live: &Live, face: &Face, size: f32, radius: f32) -> El {
    match face {
        Face::Person { user, muted, waits } => {
            person(s, live, (user, *muted, *waits), size, radius)
        }
        Face::Screen(stream) => {
            let shares = live.videos.shares(&s.store().me);
            let share = shares.iter().find(|share| share.stream == *stream);
            share.map_or_else(el, |share| stage::tile(s, live, share, size, radius))
        }
    }
}

fn person(
    s: &State,
    live: &Live,
    (user, muted, waits): (&Id, bool, Option<&'static str>),
    size: f32,
    radius: f32,
) -> El {
    let speaks = live.is_speaking(user) && !muted;
    // The small window has corners of its own and no names.
    let large = radius > 4.0;
    let (name, more, outside) = {
        let store = s.store();
        let known = store.user(user);
        let name = known.map(|user| user.full_name().to_owned());
        let outside = known.is_some_and(|user| user.is_outsider);
        let more = if outside {
            "Unverified".to_owned()
        } else {
            known.map(|user| user.pronouns.clone()).unwrap_or_default()
        };
        (name.unwrap_or_default(), more, outside)
    };
    let picture = self::face(s, live, user, size, radius);
    let picture = if waits.is_some() {
        picture.opacity(0.35)
    } else {
        picture
    };
    let mark = (muted || speaks).then(|| {
        let (fill, icon, ink) = if speaks {
            (theme::WHITE, Icon::Audio, theme::SEND)
        } else {
            (theme::OVERLAY, Icon::MicOff, theme::WHITE)
        };
        let mark = el().center().fill(fill).child(icon.el(16.0, ink));
        if large {
            mark.size(36.0, 28.0)
                .radius(14.0)
                .pin(Some(8.0), None, None, Some(8.0))
        } else {
            mark.size(24.0, 24.0)
                .radius(6.0)
                .pin(Some(5.0), None, None, Some(5.0))
        }
    });
    let label = (large && waits.is_none()).then(|| {
        row()
            .h(28.0)
            .px(8.0)
            .gap(4.0)
            .center_y()
            .radius(14.0)
            .fill(theme::raised())
            .border(1.0, theme::border())
            .max_w(size - 16.0)
            .children(muted.then(|| Icon::MicOff.el(16.0, theme::text())))
            .child(
                text(name.clone())
                    .font(theme::LABEL_BOLD)
                    .color(theme::text())
                    .shrink()
                    .truncate(),
            )
            .children((!more.is_empty()).then(|| {
                text(format!("({more})"))
                    .font(theme::LABEL)
                    .color(theme::text())
            }))
            .group_opacity(0.0, 1.0)
            .pin(Some(8.0), None, None, Some(8.0))
    });
    let outside = (large && outside).then(|| {
        el().key(format!("huddle-outsider-{user}"))
            .role("img")
            .label("External huddle guest")
            .size(36.0, 28.0)
            .center()
            .radius(14.0)
            .fill(theme::OVERLAY)
            .child(Icon::Outsider.el(20.0, theme::WHITE))
            .pin(None, None, Some(8.0), Some(8.0))
    });
    let word = waits.map(|word| {
        el().pin(Some(0.0), None, Some(0.0), Some(8.0))
            .items_center()
            .child(
                el().h(24.0)
                    .px(8.0)
                    .center()
                    .radius(12.0)
                    .fill(theme::OVERLAY)
                    .child(text(word).font(theme::SMALL_BOLD).color(theme::WHITE)),
            )
    });
    // The newest GIF of the person covers the tile once it is there.
    let gif = live.reactions.iter().rev();
    let gif = gif.filter(|reaction| reaction.gif && reaction.user == *user);
    let gif = gif.map(|reaction| reaction.emoji.as_str()).find(|url| {
        let picture = s.pictures.get(url);
        picture.is_some_and(|picture| picture.size().is_some())
    });
    let gif = gif.map(|url| {
        let label = el()
            .px(8.0)
            .py(4.0)
            .radius(8.0)
            .fill(theme::BLACK)
            .child(text("GIF").font(theme::BODY_BOLD).color(theme::WHITE));
        el().child(film(s, url, SurfaceFit::Fit).size(size, size))
            .key(format!("huddle-gif-{user}"))
            .role("img")
            .label(format!("A GIF from {name}"))
            .radius(radius)
            .clip_rounded(radius)
            .fill(theme::BLACK)
            .child(label.pin(Some(8.0), Some(8.0), None, None))
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
    });
    let sticker = live
        .sticker_of(user)
        .filter(|_| gif.is_none())
        .map(|emoji| {
            let word = super::panels::STICKERS
                .iter()
                .find(|(known, _)| *known == taut_slack::emoji::split_tone(emoji).0)
                .map(|(_, word)| *word);
            let pill = row()
                .key(format!("huddle-sticker-{user}"))
                .role("img")
                .label(word.unwrap_or(emoji))
                .center()
                .fill(theme::bg())
                .border(1.0, theme::border())
                .child(body::emoji(s, emoji, if large { 20.0 } else { 18.0 }));
            if large {
                pill.h(32.0)
                    .px(10.0)
                    .gap(4.0)
                    .radius(16.0)
                    .children(
                        word.map(|word| text(word).font(theme::LABEL_BOLD).color(theme::text())),
                    )
                    .pin(Some(8.0), Some(8.0), None, None)
            } else {
                pill.size(32.0, 28.0)
                    .radius(14.0)
                    .pin(Some(4.0), Some(4.0), None, None)
            }
        });
    let pin = live.pins.contains(user).then(|| {
        let (high, wide, edge) = if large {
            (28.0, 40.0, 8.0)
        } else {
            (24.0, 32.0, 4.0)
        };
        let to = user.clone();
        let icon = || {
            el().w(wide)
                .center()
                .child(Icon::Pin.el(16.0, theme::BLACK))
        };
        let word = text("Pinned").font(theme::LABEL_BOLD).color(theme::BLACK);
        let long = row()
            .h(high)
            .pr(12.0)
            .center_y()
            .radius(high / 2.0)
            .fill(theme::WHITE)
            .child(icon())
            .child(word)
            .group_opacity(0.0, 1.0)
            .pin(None, Some(0.0), Some(0.0), None);
        ui::plain_button(format!("huddle-pin-{user}"), "Unpin")
            .size(wide, high)
            .radius(high / 2.0)
            .fill(theme::WHITE)
            .child(icon())
            .child(long)
            .on_press(move |s: &mut State, _: &mut Tx| toggle_pin(s, &to))
            .pin(None, None, Some(edge), Some(edge))
    });
    let key = format!("huddle-tile-{user}");
    let (one, two, spot) = (
        user.clone(),
        user.clone(),
        format!("huddle-tile-menu-{user}"),
    );
    let anchor = spot.clone();
    let more = (large && waits.is_none()).then(|| {
        ui::plain_button(spot, &format!("Actions for {name}"))
            .size(32.0, 32.0)
            .radius(8.0)
            .fill(theme::WHITE)
            .child(Icon::More.el(18.0, theme::BLACK))
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let rows = tile_rows(s, &one);
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
            })
            .pin(None, Some(8.0), Some(8.0), None)
    });
    let state = match (waits, muted, speaks) {
        (Some(word), ..) => word,
        (_, true, _) => "muted",
        (_, _, true) => "speaking",
        _ => "listening",
    };
    let tile = el()
        .key(key)
        .role("listitem")
        .label(format!("{name}, {state}"))
        .hover_group()
        .size(size, size)
        .radius(radius)
        .child(picture)
        .children(gif)
        .children(mark)
        .children(label)
        .children(outside)
        .children(word)
        .children(sticker)
        .children(pin)
        .children(more)
        .on_secondary_press(move |s: &mut State, at, tx| {
            let rows = tile_rows(s, &two);
            menus::show(s, rows, [at.x, at.y], tx);
        });
    let tile = if large { tile } else { tile.help(name) };
    if speaks {
        tile.outline(2.0, 0.0, theme::WHITE)
            .shadow(0.0, 14.0, theme::alpha(theme::WHITE, 0.8))
    } else {
        tile.outline(1.0, 0.0, s.prefs.chrome().edge())
    }
}

/// What the user can do with a person in the huddle.
pub fn tile_rows(s: &State, user: &Id) -> Vec<Row> {
    let (me, muted, hidden) = s
        .huddle
        .live
        .as_ref()
        .map_or((false, false, false), |live| {
            let person = live.people.iter().find(|person| person.user == *user);
            let muted = person.is_some_and(|person| person.muted);
            (*user == live.me, muted, live.hides_self)
        });
    let to = user.clone();
    let mut rows = vec![
        Item::plain("View profile", move |s, tx| {
            overlay::moved(s, false);
            tx.focus_window("main");
            super::go_home(s, tx);
            s.open_profile(&to, tx);
        })
        .into(),
    ];
    if me {
        let label = if muted { "Unmute" } else { "Mute" };
        rows.push(Item::plain(label, |s, _| super::toggle_mute(s)).into());
        let label = if hidden {
            "Show self-view"
        } else {
            "Hide self-view"
        };
        rows.push(Item::plain(label, |s, _| super::panels::toggle_self(s)).into());
        let blur = Item::plain("Blur video background", |s, _| scenery::toggle_blur(s));
        rows.push(blur.checked(scenery::is_blur(s)).into());
        rows.push(Item::plain("Camera background", scenery::open).into());
        return rows;
    }
    let to = user.clone();
    rows.push(
        Item::plain("Send a message", move |s, tx| {
            overlay::moved(s, false);
            tx.focus_window("main");
            super::go_home(s, tx);
            s.message_people(std::slice::from_ref(&to), tx);
        })
        .into(),
    );
    if !muted {
        let to = user.clone();
        rows.push(
            Item::plain("Mute microphone", move |s, tx| {
                super::ask_to_mute(s, &to);
                let name = super::at_home(s, |s| s.user_name(&to)).unwrap_or_default();
                s.toast(format!("{name} was asked to mute"), tx);
            })
            .into(),
        );
    }
    let pinned = s.huddle.live.as_ref();
    let pinned = pinned.is_some_and(|live| live.pins.contains(user));
    let label = if pinned {
        "Unpin participant"
    } else {
        "Pin participant"
    };
    let to = user.clone();
    rows.push(Item::plain(label, move |s, _| toggle_pin(s, &to)).into());
    if is_outsider(s, user) && !is_guest(s) {
        let to = user.clone();
        let remove = Item::plain("Remove from huddle", move |s, _| ask_to_remove(s, &to));
        rows.push(remove.danger().into());
    }
    rows
}

fn is_outsider(s: &State, user: &Id) -> bool {
    s.store().user(user).is_some_and(|user| user.is_outsider)
}

fn is_guest(s: &State) -> bool {
    let store = s.store();
    store.user(&store.me).is_some_and(|user| user.is_guest)
}

/// Whether somebody without an account is in the huddle.
fn has_outsiders(s: &State, live: &Live) -> bool {
    live.people.iter().any(|one| is_outsider(s, &one.user))
}

/// Slack lets only the person who opened a huddle with outsiders end it for everyone.
fn can_end(s: &State, live: &Live) -> bool {
    let store = s.store();
    let huddle = store.huddle(&live.channel);
    let mine = huddle.is_some_and(|huddle| huddle.started_by == store.me);
    mine && has_outsiders(s, live) && !is_guest(s)
}

pub fn open_end(s: &mut State, key: &str, tx: &mut Tx) {
    let end = Item::plain("End huddle for all", end_for_all).danger();
    menus::show(s, vec![end.into()], [0.0; 2], tx);
    menus::beside(s, key, Side::Top, Align::End);
}

fn end_for_all(s: &mut State, _: &mut Tx) {
    let Some(live) = &s.huddle.live else { return };
    let (team, params) = (
        live.team.clone(),
        vec![("channel_id", live.channel.to_string())],
    );
    s.at(&team, |s| {
        s.ask("huddles.external.end", params, |s, answer, tx| {
            if answer.is_err() {
                s.toast("Can’t end the huddle for everyone. Try again.".into(), tx);
            }
        });
    });
}

pub fn ask_to_remove(s: &mut State, user: &Id) {
    let (name, user) = (s.user_name(user), user.clone());
    let confirm = Confirm {
        title: format!("Remove {name} from the huddle?"),
        text: "They will be disconnected right away and won’t be able to rejoin this huddle."
            .into(),
        ok: "Remove".into(),
        danger: true,
        run: Rc::new(move |s, _| {
            let Some(live) = &s.huddle.live else { return };
            let params = vec![
                ("channel_id", live.channel.to_string()),
                ("user_id", user.to_string()),
            ];
            let (team, name) = (live.team.clone(), name.clone());
            s.at(&team, |s| {
                s.ask("huddles.external.kick", params, move |s, answer, tx| {
                    if answer.is_err() {
                        let words = format!("Couldn’t remove {name} from the huddle. Try again.");
                        s.toast(words, tx);
                    }
                });
            });
        }),
    };
    overlay::confirm(s, confirm);
}

/// Keeps a person among the first tiles, or no longer. Only this window knows.
fn toggle_pin(s: &mut State, user: &Id) {
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    match live.pins.iter().position(|pin| pin == user) {
        Some(at) => drop(live.pins.remove(at)),
        None => live.pins.push(user.clone()),
    }
}

fn film(s: &State, url: &str, fit: SurfaceFit) -> El {
    match s.pictures.get(url) {
        Some(picture) => el().pixels_fit(picture.pixels(), fit),
        None => el(),
    }
}

/// The reactions of the last seconds, the newest at the bottom.
fn bubbles(s: &State, live: &Live) -> El {
    let me = s.store().me.clone();
    let bubble = |reaction: &Reaction| {
        let own = reaction.user == me;
        let (fill, ink) = if own {
            (theme::hex(0xe8_f5_fa), theme::hex(0x12_64_a3))
        } else {
            (theme::WHITE, theme::BLACK)
        };
        let name = if own {
            "You".into()
        } else {
            s.user_name(&reaction.user)
        };
        row()
            .key(format!("huddle-reaction-{}", reaction.id))
            .role("status")
            .label(if reaction.gif {
                format!("{name} reacted with a GIF")
            } else {
                format!("{name} reacted with {}", reaction.emoji)
            })
            .h(30.0)
            .px(9.0)
            .gap(5.0)
            .center_y()
            .radius(15.0)
            .fill(fill)
            .shadow(1.0, 3.0, theme::shadow())
            .child(text(name.to_string()).font(theme::LABEL_BOLD).color(ink))
            .child(match reaction.gif {
                true => film(s, &reaction.emoji, SurfaceFit::Fill).size(22.0, 22.0),
                false => body::emoji(s, &reaction.emoji, 21.0),
            })
    };
    col()
        .key("huddle-reactions")
        .items_end()
        .gap(6.0)
        .children(live.reactions.iter().map(bubble))
}

// ---- the thread ----

fn thread(s: &State, live: &Live, cx: &mut Cx<State>) -> El {
    let tabs = s.plugins.huddle_tabs();
    let open = live.tab.as_ref();
    let open = open.and_then(|tab| tabs.iter().find(|(plugin, _)| plugin == tab));
    let title = if tabs.is_empty() {
        text("Thread")
            .role("heading")
            .font(theme::TITLE)
            .color(theme::text())
            .grow(1.0)
    } else {
        let tab = |plugin: Option<Rc<str>>, label: &str| {
            let here = plugin.as_ref() == open.map(|(plugin, _)| plugin);
            let key = format!("huddle-tab-{}", plugin.as_deref().unwrap_or("thread"));
            ui::tab(key, label, here).on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(live) = &mut s.huddle.live {
                    live.tab.clone_from(&plugin);
                }
                tx.instant();
            })
        };
        let others = tabs
            .iter()
            .map(|(plugin, label)| tab(Some(plugin.clone()), label));
        row()
            .role("tablist")
            .focus_group()
            .grow(1.0)
            .h_full()
            .items_end()
            .gap(4.0)
            .child(tab(None, "Thread"))
            .children(others.collect::<Vec<_>>())
    };
    let head = row()
        .w_full()
        .h(52.0)
        .pl(if tabs.is_empty() { 20.0 } else { 12.0 })
        .pr(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(title)
        .child(
            ui::icon_button("huddle-close-thread", "Close", Icon::Close).on_press(toggle_thread),
        );
    let pane = col()
        .key("huddle-thread")
        .role("complementary")
        .label("Thread")
        .w(PANE)
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
        .child(head);
    if let Some((plugin, _)) = open {
        return pane.child(
            col()
                .key(format!("huddle-pane-{plugin}"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec { stick_bottom: true })
                .children(s.plugins.huddle_tab::<State>(plugin)),
        );
    }
    if live.away {
        return pane.child(elsewhere(s));
    }
    let Some(root) = live.thread else {
        return pane.child(about(s, live));
    };
    let spot = Spot::new(s, &live.channel, Some(root));
    let replies = {
        let store = s.store();
        let known = store.thread(&live.channel, root);
        // The first message is the huddle's own card.
        known.map_or(0, |thread| thread.messages.len().saturating_sub(1))
    };
    let pane = if replies == 0 {
        pane.child(about(s, live))
    } else {
        pane.child(
            el().w_full()
                .shrink()
                .min_h(0.0)
                .items_stretch()
                .child(list::scroller(s, &spot)),
        )
    };
    pane.child(composer::view(s, &live.channel, Some(root), cx))
}

/// In place of the thread while another workspace is open, because messages go to that one.
fn elsewhere(s: &State) -> El {
    let team = s.store().team.name.clone();
    col()
        .w_full()
        .px(16.0)
        .pt(18.0)
        .gap(12.0)
        .items_start()
        .child(
            text(format!("The thread of this huddle is in {team}."))
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
        .child(
            ui::small_button("huddle-home", &format!("Open {team}"), ui::Look::Plain)
                .on_press(super::go_home),
        )
}

fn about(s: &State, live: &Live) -> El {
    let place = ui::place_name(s, &live.channel);
    let start =
        "Send messages, files, and links to everyone in the huddle. They’re saved as a thread in ";
    let words = format!("{start}{place}, so you can access it even after the huddle is done.");
    let (from, to) = (start.len(), start.len() + place.len());
    col()
        .w_full()
        .px(16.0)
        .pt(18.0)
        .pb(18.0)
        .gap(4.0)
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(Icon::Message.el(16.0, theme::text()))
                .child(
                    text("Every huddle has a thread")
                        .font(theme::BODY_BOLD)
                        .color(theme::text()),
                ),
        )
        .child(
            text(words)
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap()
                .spans([Span::new(from, to).color(theme::link())])
                .span_boxes([(
                    from..to,
                    SpanBox::new()
                        .bg(theme::link_wash())
                        .pad(2.0)
                        .vpad(1.0)
                        .radius(2.0),
                )]),
        )
}

pub fn toggle_thread(s: &mut State, tx: &mut Tx) {
    if let Some(live) = &mut s.huddle.live {
        live.shows_thread = !live.shows_thread;
        tx.instant();
    }
}

// ---- the buttons ----

/// How strong the connection is. It opens the details.
fn signal(live: &Live) -> El {
    ui::plain_button("huddle-signal", "Open troubleshooting panel")
        .size(32.0, 28.0)
        .radius(8.0)
        .fill(theme::WHITE)
        .hover_brightness(0.95)
        .child(Icon::Signal.el(18.0, ink_of(live)))
        .on_press(|s: &mut State, tx: &mut Tx| super::panels::open(s, Panel::Health, tx))
        .pin(None, Some(17.0), Some(24.0), None)
}

fn ink_of(live: &Live) -> rune::Color {
    match live.link {
        Link::Good if health::is_unstable(live) => theme::hex(0xb8_6b_00),
        Link::Good => theme::BLACK,
        Link::Connecting => theme::hex(0x86_86_86),
        Link::Broken => theme::red(),
    }
}

fn plate(s: &State, on: bool) -> (rune::Color, rune::Color) {
    let chrome = s.prefs.chrome();
    if on {
        (chrome.pressed(), chrome.window)
    } else {
        (chrome.plate(0.24), chrome.on_window)
    }
}

fn tool(s: &State, key: &'static str, label: &str, icon: Icon, on: bool) -> El {
    let (fill, ink) = plate(s, on);
    ui::plain_button(key, label)
        .size(40.0, 40.0)
        .radius(8.0)
        .fill(fill)
        .hover_brightness(1.12)
        .checked(on)
        .child(icon.el(20.0, ink))
}

/// A button with an arrow beside it that opens more.
fn split(s: &State, on: bool, open: bool, main: El, arrow: El) -> El {
    let (fill, _) = plate(s, on);
    let (arrow_fill, ink) = plate(s, on || open);
    let icon = if open { Icon::Down } else { Icon::Up };
    row()
        .h(40.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .child(
            main.size(35.0, 40.0)
                .radius(0.0)
                .fill(fill)
                .hover_brightness(1.12),
        )
        .child(
            el().w(1.0)
                .h(40.0)
                .py(10.0)
                .fill(fill)
                .child(el().w(1.0).h(20.0).fill(theme::alpha(ink, 0.35))),
        )
        .child(
            arrow
                .size(28.0, 40.0)
                .radius(0.0)
                .fill(arrow_fill)
                .hover_brightness(1.12)
                .child(icon.el(16.0, ink)),
        )
}

/// The button that leaves. Its arrow ends the huddle for everyone, where the user can do that.
pub fn leave_button(s: &State, live: &Live, place: &'static str, height: f32) -> El {
    let ends = s.draw_at(&live.team, |s| can_end(s, live)) == Some(true);
    let leave = ui::plain_button(format!("{place}-leave"), "Leave huddle")
        .help_keys([crate::keys::name("Shift+H")])
        .size(80.0, height)
        .radius(if ends { 0.0 } else { 8.0 })
        .fill(theme::red())
        .hover_brightness(1.1)
        .child(
            text("Leave")
                .font(theme::BODY_BOLD)
                .color(theme::on_color()),
        )
        .on_press(super::leave);
    let leave = row().radius(8.0).clip_rounded(8.0).child(leave);
    leave.children(ends.then(|| {
        let key = format!("{place}-end");
        let open = menus::is_open(s, &key);
        ui::plain_button(key.clone(), "Leave options")
            .size(28.0, height)
            .radius(0.0)
            .fill(theme::red())
            .hover_brightness(1.1)
            .child(if open { Icon::Down } else { Icon::Up }.el(16.0, theme::on_color()))
            .child(
                el().size(1.0, 20.0)
                    .fill(theme::alpha(theme::WHITE, 0.35))
                    .pin(Some(0.0), Some((height - 20.0) / 2.0), None, None),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| open_end(s, &key, tx))
    }))
}

fn toolbar(s: &State, live: &Live, large: bool, width: f32) -> El {
    let mic = {
        let on = !live.muted;
        let (label, icon) = if on {
            ("Mute microphone", Icon::MicFilled)
        } else {
            ("Unmute microphone", Icon::MicOff)
        };
        let main = ui::plain_button("huddle-mic", label)
            .help_keys([crate::keys::name("Shift+Space")])
            .checked(on)
            .child(icon.el(20.0, plate(s, on).1))
            .on_press(|s: &mut State, _: &mut Tx| super::toggle_mute(s));
        let more =
            ui::plain_button("huddle-audio", "Audio settings").on_press(super::panels::open_audio);
        split(s, on, menus::is_open(s, "huddle-audio"), main, more)
    };
    let camera = {
        let on = live.videos.camera.is_some();
        let (label, icon) = if on {
            ("Turn off video", Icon::VideoFilled)
        } else {
            ("Turn on video", Icon::VideoOff)
        };
        let label = if live.audio_only {
            "Audio only mode will be disabled if you turn on your camera"
        } else {
            label
        };
        let main = ui::plain_button("huddle-camera", label)
            .checked(on)
            .child(icon.el(20.0, plate(s, on).1))
            .on_press(video::toggle_camera);
        let more =
            ui::plain_button("huddle-video", "Video settings").on_press(super::panels::open_video);
        split(s, on, menus::is_open(s, "huddle-video"), main, more)
    };
    let screen = {
        let on = live.videos.screen.is_some();
        let label = if on { "Stop sharing" } else { "Share screen" };
        tool(s, "huddle-share", label, Icon::Screen, on).on_press(video::toggle_screen)
    };
    let hand = {
        let on = live.sticker.is_some();
        let raised = live.sticker.as_deref() == Some(RAISED_HAND);
        let label = if raised { "Lower hand" } else { "Raise hand" };
        let main = ui::plain_button("huddle-hand", label)
            .checked(raised)
            .child(body::emoji(
                s,
                live.sticker.as_deref().unwrap_or(RAISED_HAND),
                21.0,
            ))
            .on_press(|s: &mut State, _: &mut Tx| {
                let on = s.huddle.live.as_ref().and_then(|live| live.sticker.clone());
                super::set_sticker(s, on.as_deref().unwrap_or(RAISED_HAND));
            });
        let more = ui::plain_button("huddle-stickers", "Choose sticker")
            .on_press(|s: &mut State, tx: &mut Tx| super::panels::open(s, Panel::Stickers, tx));
        let open = matches!(s.overlay, Some(Overlay::Huddle(Panel::Stickers)));
        split(s, on, open, main, more)
    };
    let emoji = tool(
        s,
        "huddle-emoji",
        "Add reaction",
        Icon::Smile,
        emoji_picker::is_open(s, "huddle-emoji"),
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        emoji_picker::open(s, emoji_picker::Target::Huddle, "huddle-emoji", tx);
    });
    let talk = tool(
        s,
        "huddle-talk",
        "Show or hide the thread",
        if large && live.shows_thread {
            Icon::MessageFilled
        } else {
            Icon::Message
        },
        large && live.shows_thread,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| {
        if large {
            toggle_thread(s, tx);
        } else {
            if let Some(live) = &mut s.huddle.live {
                live.shows_thread = true;
            }
            super::resize(s, true, tx);
        }
    });
    let more = tool(
        s,
        "huddle-more",
        "More actions",
        Icon::More,
        menus::is_open(s, "huddle-more"),
    )
    .on_press(super::panels::open_more);
    let leave = leave_button(s, live, "huddle", 40.0);
    let middle = row()
        .key("huddle-tools")
        .role("toolbar")
        .label("Huddle actions")
        .gap(8.0)
        .center_y()
        .child(mic)
        .child(camera)
        .child(screen)
        .child(hand)
        .child(emoji)
        .child(talk)
        .child(more);
    if !large {
        let gap = if width < 440.0 { 4.0 } else { 8.0 };
        return row()
            .w_full()
            .h(TOOLBAR)
            .pb(6.0)
            .gap(gap)
            .center()
            .child(middle.gap(gap))
            .child(leave);
    }
    let left = row()
        .gap(8.0)
        .child(
            tool(
                s,
                "huddle-signal",
                "Open troubleshooting panel",
                Icon::Signal,
                matches!(s.overlay, Some(Overlay::Huddle(Panel::Health))),
            )
            .children(
                (live.link == Link::Broken || health::is_unstable(live)).then(|| {
                    let ink = if live.link == Link::Broken {
                        theme::red()
                    } else {
                        theme::yellow()
                    };
                    el().size(8.0, 8.0)
                        .radius(4.0)
                        .fill(ink)
                        .pin(None, Some(4.0), Some(4.0), None)
                }),
            )
            .on_press(|s: &mut State, tx: &mut Tx| super::panels::open(s, Panel::Health, tx)),
        )
        .children((!is_for_outsiders(s, live)).then(|| {
            tool(
                s,
                "huddle-members",
                "View members",
                Icon::AddPerson,
                matches!(s.overlay, Some(Overlay::Huddle(Panel::People))),
            )
            .on_press(|s: &mut State, tx: &mut Tx| super::panels::open(s, Panel::People, tx))
        }));
    row()
        .w_full()
        .h(TOOLBAR)
        .px(6.0)
        .center_y()
        .child(row().w(100.0).grow(1.0).child(left))
        .child(middle)
        .child(row().w(100.0).grow(1.0).justify_end().child(leave))
}

#[cfg(test)]
mod tests {
    use super::grid;

    #[test]
    fn the_grid_is_the_one_that_slack_draws() {
        // Read from Slack's own window of 1100 by 760 points, with the thread open.
        let (w, h) = (735.0 - 32.0, 673.0 - 8.0 - 61.0);
        assert_eq!(grid(3, w, h, 16.0, f32::INFINITY), (2, 294.0));
        assert_eq!(grid(5, w, h, 16.0, f32::INFINITY), (3, 223.0));
        // Its small window has one row.
        assert_eq!(grid(3, 533.0, 233.0, 8.0, 150.0), (3, 150.0));
        assert_eq!(grid(1, 533.0, 233.0, 8.0, 150.0), (1, 150.0));
    }
}

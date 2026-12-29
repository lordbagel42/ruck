//! The "Huddles" page of Home: the huddles that run, where to start one, and those that are over.

use ruck_slack::engine::Cmd;
use ruck_slack::huddles::Huddle;
use ruck_slack::model::ChannelKind;
use ruck_slack::{Id, Ts};
use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::cards::{self, Load};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Overlay};
use crate::picker::{Picker, Spec};
use crate::search::{self, Of};
use crate::state::{Page, State};
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{huddle, theme, times};

/// Slack gives no more than this many at a time.
const MANY: &str = "30";
const DAY: i64 = 86_400;

/// A huddle that is over.
struct Past {
    huddle: Huddle,
    /// Somebody asked the user to come, who did not.
    missed: bool,
    replies: u32,
}

#[derive(Default)]
pub struct Ui {
    list: Vec<Past>,
    load: Load,
    /// Where the next page starts, or nothing where there is none.
    next: String,
    /// The request whose answer the page waits for.
    asked: u32,
    /// Only those that the user missed.
    missed: bool,
    /// The people and places, written as in a search.
    filters: String,
    /// How often the user was in each huddle's place during the last week, the most first.
    often: Vec<(Huddle, usize)>,
    more_live: bool,
    /// The pointer is on the button of the user's own huddle.
    leaving: bool,
    /// When the time on the cards of huddles that run changes next.
    tick_at: f64,
    /// Whom or what the next huddle is with.
    with: Picker,
    topic: TextEdit,
}

/// The windows of the page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Window {
    Start,
    /// Who was in the huddle with this ID.
    People(String),
    Topic(String),
}

impl Ui {
    pub fn filters(&self) -> &str {
        &self.filters
    }

    pub fn people(&self) -> impl Iterator<Item = &Id> {
        self.list.iter().flat_map(|past| &past.huddle.history)
    }

    pub fn places(&self) -> impl Iterator<Item = &Id> {
        self.list.iter().map(|past| &past.huddle.channel)
    }

    fn find(&self, id: &str) -> Option<&Huddle> {
        let mut all = self.list.iter().map(|past| &past.huddle);
        all.find(|huddle| huddle.id == id)
    }
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.go(Page::Huddles, tx);
    huddle::themes::load(s);
    ask(s, false);
}

/// Puts other filters in place of the ones that are there.
pub fn filter(s: &mut State, filters: &str) {
    s.huddles.filters = filters.to_owned();
    s.huddles.load = Load::Now;
    ask(s, false);
}

/// Asks for the first page, or for the one after the list.
fn ask(s: &mut State, more: bool) {
    let mut params = vec![("limit", MANY.to_owned())];
    let (mut users, mut channels) = (Vec::new(), Vec::new());
    {
        let store = s.store();
        let place = |name: &str| {
            let user = name.strip_prefix('@');
            let user = user.and_then(|name| store.users().find(|user| user.handle == name));
            match user {
                Some(user) => store.dm_with(&user.id),
                None => {
                    let name = name.trim_start_matches('#');
                    let mut channels = store.channels();
                    let found = channels.find(|channel| channel.name == name);
                    found.map(|channel| channel.id.clone())
                }
            }
        };
        for word in s.huddles.filters.split_whitespace() {
            if let Some(name) = word.strip_prefix("with:@") {
                let found = store.users().find(|user| user.handle == name);
                users.extend(found.map(|user| user.id.to_string()));
            } else if let Some(name) = word.strip_prefix("in:") {
                channels.extend(place(name).map(|id| id.to_string()));
            }
        }
    }
    let plain = users.is_empty() && channels.is_empty() && !s.huddles.missed;
    if !plain {
        params.push(("missed_huddles_only", s.huddles.missed.to_string()));
        params.push(("users_only", "false".into()));
    }
    if !users.is_empty() {
        params.push(("users", users.join(",")));
    }
    if !channels.is_empty() {
        params.push(("channels", channels.join(",")));
    }
    if more {
        params.push(("cursor", s.huddles.next.clone()));
    }
    let ui = &mut s.huddles;
    if ui.load != Load::Done {
        ui.load = Load::Now;
    }
    ui.asked += 1;
    let asked = ui.asked;
    s.ask("huddles.history", params, move |s, result, tx| {
        if s.huddles.asked != asked {
            return;
        }
        let found = match result {
            Ok(found) => found,
            Err(error) if s.huddles.list.is_empty() => {
                s.huddles.load = Load::Failed(error);
                return;
            }
            Err(error) => return s.toast(format!("Could not load huddles. {error}"), tx),
        };
        land(s, &found, more, plain);
    });
}

fn land(s: &mut State, found: &Value, more: bool, plain: bool) {
    let me = s.store().me.clone();
    let read = |value: &Value| {
        let huddle = Huddle::from_json(value)?;
        Some(Past {
            missed: value["missed_participants"][&*me].is_object(),
            huddle,
            replies: 0,
        })
    };
    let rooms = found["huddles"].as_array().into_iter().flatten();
    let mut list: Vec<Past> = rooms.filter_map(read).collect();
    if plain && !more {
        s.huddles.often = often(s, &list);
    }
    // One that runs shows on its own card.
    list.retain(|past| !past.huddle.is_open());
    for person in list.iter().flat_map(|past| &past.huddle.history) {
        s.shared.store.borrow().want(person);
    }
    let threads: Vec<(Id, Ts)> = list
        .iter()
        .filter_map(|past| Some((past.huddle.channel.clone(), past.huddle.thread?)))
        .collect();
    let ui = &mut s.huddles;
    if more {
        ui.list.extend(list);
    } else {
        ui.list = list;
    }
    ui.load = Load::Done;
    ui.next = found["response_metadata"]["next_cursor"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    if threads.is_empty() {
        return;
    }
    // The answer does not say how long the threads are.
    cards::fetch(s, &threads, |s, found, _| {
        for past in &mut s.huddles.list {
            let Some(root) = past.huddle.thread else {
                continue;
            };
            if let Some(message) = found.get(&(past.huddle.channel.clone(), root)) {
                past.replies = message.reply_count;
            }
        }
    });
}

/// The places of the last week, as Slack suggests them.
fn often(s: &State, list: &[Past]) -> Vec<(Huddle, usize)> {
    let store = s.store();
    let since = times::now() - 7 * DAY;
    let mut found: Vec<(Huddle, usize)> = Vec::new();
    let mut at: FxHashMap<Id, usize> = FxHashMap::default();
    for past in list.iter().filter(|past| past.huddle.started >= since) {
        let id = &past.huddle.channel;
        if let Some(at) = at.get(id) {
            found[*at].1 += 1;
        } else {
            at.insert(id.clone(), found.len());
            found.push((past.huddle.clone(), 1));
        }
    }
    found.retain(|(huddle, _)| {
        let channel = store.channel(&huddle.channel);
        huddle.history.contains(&store.me)
            && channel.is_some_and(|channel| channel.user.is_some() || !channel.is_dm())
    });
    found.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
    found
}

// ---- the page ----

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.huddles;
    let filtered = ui.missed || !ui.filters.is_empty();
    let new = ui::icon_text_button("new-huddle", Icon::Plus, "New Huddle")
        .h(28.0)
        .radius(4.0)
        .on_press(open_start);
    let head = ui::page_header("Huddles").child(spacer()).child(new);
    let list = match &ui.load {
        Load::Done if !ui.list.is_empty() => recent(s),
        Load::Done if filtered => ui::notice(
            Icon::Search,
            "No results",
            "You may want to try adjusting your filters.",
        ),
        Load::Done => first(s),
        load => cards::retry(
            load.view(true, Icon::Headphones, "", "")
                .unwrap_or_else(rune::el),
            load,
            |s| ask(s, false),
        ),
    };
    let known = ui.load == Load::Done && (filtered || !ui.list.is_empty());
    let title = known.then(|| {
        col()
            .w_full()
            .pt(16.0)
            .gap(20.0)
            .child(
                text("Recent huddles")
                    .role("heading")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(filters(s))
    });
    let more = (ui.load == Load::Done && !ui.next.is_empty()).then(|| {
        ui::button("more-huddles", "Show older huddles", Look::Plain)
            .mt(12.0)
            .w_fit()
            .on_press(|s: &mut State, _: &mut Tx| ask(s, true))
    });
    col().w_full().h_full().min_h(0.0).child(head).child(
        ui::scroller("huddles").grow(1.0).child(
            col()
                .w_full()
                .px(20.0)
                .pt(19.0)
                .pb(20.0)
                .children(tiles(s))
                .children(title)
                .child(list)
                .children(more),
        ),
    )
}

/// How many cards have room side by side. The limits are those of Slack's client.
fn columns(s: &State) -> usize {
    let width = s.card_width[usize::from(s.is_split())].get() - 40.0;
    match width {
        width if width > 640.0 => 3,
        width if width > 428.0 => 2,
        _ => 1,
    }
}

/// The huddles that run, and after them where the user often was.
fn tiles(s: &State) -> Option<El> {
    let columns = columns(s);
    let mut live = live(s);
    let many = live.len();
    if !s.huddles.more_live {
        live.truncate(columns);
    }
    let mut cards: Vec<El> = live.iter().map(|huddle| live_tile(s, huddle)).collect();
    // Slack offers no other huddle to somebody who is in one.
    if s.huddle.live.is_none() {
        let runs = |id: &Id| live.iter().any(|huddle| huddle.channel == *id);
        let rest = s
            .huddles
            .often
            .iter()
            .filter(|(one, _)| !runs(&one.channel));
        let room = columns.saturating_sub(cards.len());
        cards.extend(rest.take(room).map(|(one, count)| tile(s, one, *count)));
    }
    if cards.is_empty() {
        return None;
    }
    let mut lines = Vec::new();
    let mut cards = cards.into_iter().peekable();
    while cards.peek().is_some() {
        let mut line: Vec<El> = cards.by_ref().take(columns).collect();
        // A short last line keeps the width of its cards.
        line.resize_with(columns, || el().grow(1.0).flex_basis(0.0));
        lines.push(row().w_full().gap(12.0).children(line));
    }
    let more = (many > columns).then(|| {
        let (label, icon) = if s.huddles.more_live {
            ("Show fewer live huddles", Icon::Up)
        } else {
            ("Show more live huddles", Icon::Down)
        };
        let line = || el().grow(1.0).h(1.0).fill(theme::border());
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(line())
            .child(
                ui::plain_button("more-live", label)
                    .gap(4.0)
                    .child(text(label).font(theme::LABEL).color(theme::link()))
                    .child(icon.el(16.0, theme::link()))
                    .on_press(|s: &mut State| s.huddles.more_live = !s.huddles.more_live),
            )
            .child(line())
    });
    Some(col().w_full().gap(12.0).children(lines).children(more))
}

/// The first pictures of a huddle, and how many more there are.
fn faces(s: &State, people: &[Id], size: f32, over: f32) -> El {
    let store = s.store();
    let hidden = people.len().saturating_sub(3);
    let shown = people.iter().take(3).enumerate().map(|(at, id)| {
        let face = ui::avatar(&s.pictures, store.user(id).map(|user| &**user), size);
        let more = (at == 2 && hidden > 0).then(|| {
            let font = if size > 30.0 {
                theme::NAME
            } else {
                theme::TINY_BOLD
            };
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .radius(size * 0.2)
                .fill(theme::alpha(rune::Color::BLACK, 0.5))
                .child(
                    text(format!("+{hidden}"))
                        .font(font)
                        .color(theme::on_color()),
                )
        });
        let face = el().size(size, size).child(face).children(more);
        match at {
            0 => face,
            // A ring keeps faces apart that lie on each other.
            _ if over < 0.0 => el()
                .size(size + 4.0, size + 4.0)
                .center()
                .radius(size * 0.2 + 2.0)
                .fill(theme::bg())
                .ml(over - 2.0)
                .mr(-2.0)
                .child(face),
            _ => face.ml(over),
        }
    });
    row().center_y().children(shown)
}

/// `#rust`, with the sign as an icon, or the name of a person.
fn place(s: &State, channel: &Id, font: rune::TextStyle, color: rune::Color) -> El {
    let (direct, private) = {
        let store = s.store();
        let known = store.channel(channel);
        (
            known.is_none_or(|channel| channel.is_dm()),
            known.is_some_and(|channel| channel.kind == ChannelKind::Private),
        )
    };
    let icon = match (direct, private) {
        (true, _) => None,
        (_, true) => Some(Icon::Lock),
        _ => Some(Icon::Hash),
    };
    row()
        .shrink()
        .center_y()
        .children(icon.map(|icon| icon.el(font.size, color)))
        .child(
            text(s.channel_name(channel).to_string())
                .font(font)
                .color(color)
                .shrink()
                .truncate(),
        )
}

fn is_direct(s: &State, channel: &Id) -> bool {
    let store = s.store();
    store.channel(channel).is_none_or(|channel| channel.is_dm())
}

fn card(key: String, label: String) -> El {
    col()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .h(200.0)
        .radius(8.0)
}

fn tile(s: &State, one: &Huddle, count: usize) -> El {
    let direct = is_direct(s, &one.channel);
    let (to, me) = (one.channel.clone(), s.store().me.clone());
    let times = ui::count(count, "time");
    let often = if direct {
        let other = one.history.iter().find(|user| **user != me);
        let store = s.store();
        let name = other.and_then(|user| store.user(user));
        let name = name.map_or("them", |user| user.full_name());
        format!("You huddled with {name} {times} in the last week")
    } else {
        format!("You huddled here {times} in the last week")
    };
    let words = if direct {
        "Start a huddle with"
    } else {
        "Start a huddle in"
    };
    let small = theme::LABEL_BOLD;
    let title = row()
        .max_w_frac(1.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .child(text(words).font(small).color(theme::text()))
        .child(
            row()
                .shrink()
                .center_y()
                .child(place(s, &one.channel, small, theme::text()))
                .child(text("?").font(small).color(theme::text())),
        );
    let label = format!("{words} {}?", s.channel_name(&one.channel));
    card(format!("often-{}", one.channel), label)
        .pt(17.0)
        .center()
        .fill(theme::surface())
        .border(1.0, theme::edge())
        .border_dash(3.0, 3.0)
        .hover_fill(theme::hover())
        .child(faces(s, &one.history, 40.0, 8.0).opacity(0.5).mb(16.0))
        .child(title)
        .child(
            text(often)
                .font(theme::LABEL)
                .color(theme::faint())
                .align(Align::Center)
                .wrap()
                // Room for 2 lines, so that the faces of all cards are at one height.
                .min_h(36.0)
                .px(8.0)
                .mt(3.0),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| huddle::enter(s, &to, tx))
}

fn live_tile(s: &State, one: &Huddle) -> El {
    let here = huddle::is_in(s, &one.channel);
    let (to, shown, name) = (
        one.channel.clone(),
        one.channel.clone(),
        s.channel_name(&one.channel).to_string(),
    );
    let topic = !one.name.is_empty();
    let title = if topic {
        text(one.name.clone())
            .font(theme::BODY_BOLD)
            .color(theme::text())
            .shrink()
            .truncate()
    } else {
        place(s, &one.channel, theme::BODY_BOLD, theme::text())
    };
    let title = row()
        .key("live-place")
        .role("link")
        .label(name.clone())
        .h(23.0)
        .max_w_frac(1.0)
        .center_y()
        .child(title)
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&shown, tx));
    let about = if topic {
        place(s, &one.channel, theme::LABEL, theme::faint())
    } else {
        text(huddle::people_count(one.people.len()))
            .font(theme::LABEL)
            .color(theme::faint())
    };
    let timer = el()
        .pin(Some(10.0), Some(9.0), None, None)
        .h(26.0)
        .px(8.0)
        .center()
        .radius(12.0)
        .fill(theme::raised())
        .child(
            text(clock(times::now() - one.started))
                .font(theme::SMALL_BOLD)
                .color(theme::text()),
        );
    let button = row()
        .w_full()
        .h(30.0)
        .mt(7.0)
        .gap(4.0)
        .center()
        .radius(4.0)
        .role("button")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer);
    let words = |words: &'static str| text(words).font(theme::LABEL_BOLD);
    let button = if here {
        let button = button
            .key("live-leave")
            .label("Leave")
            .on_hover_change(|s: &mut State, on, _: &mut Tx| s.huddles.leaving = on)
            .on_press(huddle::leave);
        if s.huddles.leaving {
            button
                .fill(theme::red())
                .child(words("Leave").color(theme::on_color()))
        } else {
            button
                .fill(theme::surface())
                .child(Icon::Headphones.el(20.0, theme::muted()))
                .child(words("Joined").color(theme::muted()))
        }
    } else {
        let to = to.clone();
        button
            .key("live-join")
            .label("Join huddle")
            .fill(theme::green())
            .hover_brightness(1.1)
            .child(words("Join Huddle").color(theme::on_color()))
            .on_press(move |s: &mut State, tx: &mut Tx| huddle::enter(s, &to, tx))
    };
    card(
        format!("live-{}", one.channel),
        format!("Join huddle in {name}"),
    )
    .clip_rounded(8.0)
    .border(1.0, theme::border())
    .child(
        el().w_full()
            .h(102.0)
            .pt(20.0)
            .center()
            .children(huddle::themes::behind(s, &one.theme))
            .child(faces(s, &one.people, 40.0, 8.0))
            .child(timer),
    )
    .child(
        col()
            .w_full()
            .padding(8.0)
            .child(title)
            .child(row().h(20.0).center_y().child(about))
            .child(button),
    )
    .on_press(move |s: &mut State, tx: &mut Tx| {
        if !huddle::is_in(s, &to) {
            huddle::enter(s, &to, tx);
        }
    })
}

/// `1 min 2 sec`, as the cards of huddles that run count.
fn clock(secs: i64) -> String {
    let secs = secs.max(0);
    let hours = match secs / 3600 {
        0 => None,
        1 => Some("1 hour".to_owned()),
        hours => Some(format!("{hours} hours")),
    };
    let minutes = (secs % 3600 >= 60).then(|| format!("{} min", secs % 3600 / 60));
    let rest = (secs % 60 > 0 || secs == 0).then(|| format!("{} sec", secs % 60));
    let parts: Vec<_> = hours.into_iter().chain(minutes).chain(rest).collect();
    parts.join(" ")
}

/// The huddles that run, the one of the user first.
pub fn live(s: &State) -> Vec<Huddle> {
    let mut live: Vec<Huddle> = {
        let store = s.store();
        let all = store.huddles();
        let seen = all.filter(|huddle| !huddle.people.is_empty());
        seen.cloned().collect()
    };
    live.sort_by_key(|huddle| (!huddle::is_in(s, &huddle.channel), huddle.started));
    live
}

/// Lets the time on the cards run. Returns whether the page changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.page != Page::Huddles || !s.store().huddles().any(|one| !one.people.is_empty()) {
        return false;
    }
    if now < s.huddles.tick_at {
        return false;
    }
    s.huddles.tick_at = now + 1.0;
    tx.wake_at(s.huddles.tick_at);
    true
}

fn filters(s: &State) -> El {
    let ui = &s.huddles;
    let missed = ui.missed;
    let kind = if missed {
        "Missed huddles"
    } else {
        "All huddles"
    };
    let kinds = ui::chip("huddles-kind", None, kind, missed, true)
        .radius(4.0)
        .border(1.0, theme::edge())
        .on_press(|s: &mut State, tx: &mut Tx| {
            let now = s.huddles.missed;
            let rows = [("All huddles", false), ("Missed huddles", true)].map(|(name, missed)| {
                Item::plain(name, move |s, _| {
                    s.huddles.missed = missed;
                    let filters = s.huddles.filters.clone();
                    filter(s, &filters);
                })
                .checked(now == missed)
                .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, "huddles-kind", Side::Bottom, Align::Start);
        });
    let with = |s: &State| search::people_rows(s, Of::Huddles, "with:");
    let inside = |s: &State| search::in_rows(s, Of::Huddles);
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(kinds)
        .child(
            search::many_chip(
                s,
                Of::Huddles,
                "huddles-with",
                None,
                ("With", "with:"),
                Some("Ex. Zoe Maxwell"),
                with,
            )
            .radius(4.0)
            .border(1.0, theme::edge()),
        )
        .child(
            search::many_chip(
                s,
                Of::Huddles,
                "huddles-in",
                None,
                ("In", "in:"),
                Some("Ex. #project-unicorn"),
                inside,
            )
            .radius(4.0)
            .border(1.0, theme::edge()),
        )
}

/// `3 hours ago`, in the largest unit that fits.
fn ago(secs: i64) -> String {
    let past = (times::now() - secs).max(0);
    let units = [
        (365 * DAY, "year"),
        (30 * DAY, "month"),
        (DAY, "day"),
        (3600, "hour"),
        (60, "minute"),
    ];
    let fits = units.iter().find(|(unit, _)| past >= *unit);
    fits.map_or_else(
        || "just now".to_owned(),
        |(unit, name)| format!("{} ago", ui::count((past / unit) as usize, name)),
    )
}

/// `1 hour 3 minutes`.
fn duration(secs: i64) -> String {
    let (hours, minutes) = (secs.max(0) / 3600, secs.max(0) % 3600 / 60);
    let hour = (hours > 0).then(|| ui::count(hours as usize, "hour"));
    let minute = (minutes > 0).then(|| ui::count(minutes as usize, "minute"));
    let parts: Vec<_> = hour.into_iter().chain(minute).collect();
    if parts.is_empty() {
        return ui::count(secs.max(0) as usize, "second");
    }
    parts.join(" ")
}

fn recent(s: &State) -> El {
    let list = &s.huddles.list;
    let last = list.len().saturating_sub(1);
    let rows = list.iter().enumerate().map(|(at, past)| {
        let line = if at == last { 0.0 } else { 1.0 };
        line_of(s, past)
            .h(62.0 + line)
            .border_sides([0.0, 0.0, line, 0.0], theme::border())
    });
    col()
        .w_full()
        .mt(20.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::border())
        .children(rows)
}

fn line_of(s: &State, past: &Past) -> El {
    let one = &past.huddle;
    let (ink, small) = if past.missed {
        (theme::danger(), theme::danger())
    } else {
        (theme::body(), theme::muted())
    };
    let direct = is_direct(s, &one.channel);
    let bold = theme::BODY_BOLD;
    let title = row().w_full().center_y();
    let title = if one.name.is_empty() {
        title.child(place(s, &one.channel, bold, ink))
    } else {
        let topic = text(one.name.clone())
            .font(bold)
            .color(ink)
            .shrink()
            .truncate();
        let rest = (!direct && columns(s) == 3).then(|| {
            row()
                .gap(4.0)
                .center_y()
                .child(text("in").font(bold).color(ink))
                .child(place(s, &one.channel, bold, ink))
        });
        title.gap(4.0).child(topic).children(rest)
    };
    let quiet = |words: String| text(words).font(theme::LABEL).color(small);
    let mut facts = row()
        .gap(4.0)
        .center_y()
        .child(quiet(ago(one.started)))
        .child(quiet("·".into()));
    facts = if past.missed {
        facts.child(quiet("Missed huddle invite".into()))
    } else {
        facts.child(quiet(duration(one.ended - one.started)))
    };
    let root = one.thread;
    if let Some(root) = root.filter(|_| past.replies > 0) {
        let label = match past.replies {
            1 => "1 reply".to_owned(),
            count => format!("{count} replies"),
        };
        let channel = one.channel.clone();
        facts = facts.child(quiet("·".into())).child(
            ui::link(format!("thread-{}", one.id), &label)
                .font(theme::LABEL)
                .help("Go to thread")
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_thread(&channel, root, tx)),
        );
    }
    let (channel, id, menu) = (
        one.channel.clone(),
        one.id.to_string(),
        format!("past-menu-{}", one.id),
    );
    let under = menu.clone();
    let shown = id.clone();
    row()
        .key(format!("past-{}", one.id))
        .role("button")
        .label(format!("Huddle in {}", s.channel_name(&one.channel)))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .pl(12.0)
        .pr(12.0)
        .gap(12.0)
        .center_y()
        .hover_fill(theme::hover())
        .child(
            el().size(36.0, 36.0)
                .center()
                .radius(6.0)
                .fill(if past.missed {
                    theme::danger_wash()
                } else {
                    theme::surface()
                })
                .child(Icon::Headphones.el(20.0, ink)),
        )
        .child(col().grow(1.0).shrink().child(title).child(facts))
        .child(
            ui::plain_button(format!("people-{}", one.id), "See participants")
                .h(36.0)
                .px(6.0)
                .hover_fill(theme::hover())
                .child(faces(s, &one.history, 24.0, -4.0))
                .on_press(move |s: &mut State| {
                    overlay::push(s, Overlay::Huddles(Window::People(shown.clone())));
                })
                .mr(-12.0),
        )
        .child(
            ui::icon_button(menu, "More actions", Icon::More)
                .size(36.0, 36.0)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let rows = menu_rows(s, &id);
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, under.clone(), Side::Bottom, Align::End);
                }),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| match root {
            Some(root) => s.open_message(&channel, root, tx),
            None => s.open_channel(&channel, tx),
        })
}

fn menu_rows(s: &State, id: &str) -> Vec<Row> {
    let Some(one) = s.huddles.find(id) else {
        return Vec::new();
    };
    let (people, topic) = (id.to_owned(), id.to_owned());
    let mut rows: Vec<Row> = vec![
        Item::plain("See participants", move |s, _| {
            overlay::push(s, Overlay::Huddles(Window::People(people.clone())));
        })
        .keys(ui::count(one.history.len(), "member"))
        .into(),
    ];
    if let Some(root) = one.thread {
        let channel = one.channel.clone();
        let save = move |s: &mut State, tx: &mut Tx| {
            s.send(Cmd::SaveForLater {
                channel: channel.clone(),
                ts: root,
                on: true,
            });
            s.toast("Saved for later".into(), tx);
        };
        rows.push(Item::plain("Save for later", save).into());
    }
    if !is_direct(s, &one.channel) {
        let channel = one.channel.clone();
        rows.push(
            Item::plain("Copy huddle link", move |s, tx| {
                let link = huddle::link(s, &channel);
                menus::copy(s, link, "the link", tx);
            })
            .into(),
        );
    }
    rows.push(
        Item::plain("Edit huddle topic", move |s, tx| {
            edit_topic(s, topic.clone(), tx);
        })
        .into(),
    );
    if one.thread.is_some() {
        let channel = one.channel.clone();
        let start = move |s: &mut State, tx: &mut Tx| huddle::enter(s, &channel, tx);
        rows.push(Item::plain("Start a huddle from thread", start).into());
    }
    rows
}

/// What a person sees who was in no huddle yet.
fn first(s: &State) -> El {
    let head = |title: &str, words: &str| {
        row()
            .gap(8.0)
            .center_y()
            .child(
                text(title)
                    .role("heading")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(text(words).font(theme::LABEL).color(theme::muted()))
    };
    let (people, channels) = {
        let store = s.store();
        let direct = |id: &&Id| {
            let user = store.channel(id).and_then(|channel| channel.user.as_ref());
            user.and_then(|user| store.user(user))
                .is_some_and(|user| !user.is_bot)
        };
        let open = |id: &&Id| {
            let known = store.channel(id);
            known.is_some_and(|channel| !channel.is_dm() && channel.is_member)
        };
        let order = crate::sidebar::order(s);
        let first = |fits: &dyn Fn(&&Id) -> bool| -> Vec<Id> {
            order.iter().filter(fits).take(3).cloned().collect()
        };
        (first(&direct), first(&open))
    };
    let start = |id: &Id| {
        let to = id.clone();
        row()
            .key(format!("first-{id}"))
            .role("button")
            .label(format!("Start a huddle in {}", s.channel_name(id)))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(56.0)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::border())
            .hover_fill(theme::hover())
            .child(crate::switcher::mark(
                s,
                &Target::Channel(id.clone()),
                theme::text(),
            ))
            .child(
                text(s.channel_name(id).to_string())
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                text("Start Huddle")
                    .font(theme::LABEL_BOLD)
                    .color(theme::text()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| huddle::enter(s, &to, tx))
    };
    let part = |title: &str, words: &str, list: &[Id]| {
        (!list.is_empty()).then(|| {
            col()
                .w_full()
                .gap(8.0)
                .child(head(title, words))
                .children(list.iter().map(start))
        })
    };
    col()
        .w_full()
        .gap(24.0)
        .children(part(
            "Direct messages",
            "Talk privately 1:1 with someone",
            &people,
        ))
        .children(part(
            "Channels",
            "Meet with a whole team, or just let people drop in and out",
            &channels,
        ))
}

// ---- the windows ----

const WITH: Spec = Spec {
    key: "huddle-with",
    label: "Search by name",
    get: |s| &s.huddles.with,
    of: |s| &mut s.huddles.with,
    allow: |s, target| {
        let to = &s.huddles.with.to;
        match target {
            // A channel, or people. Not both.
            Target::Channel(id) => to.is_empty() && !is_direct(s, id),
            Target::User(id) => {
                *id != s.store().me && !to.iter().any(|one| matches!(one, Target::Channel(_)))
            }
        }
    },
    changed: |_, _| {},
};

pub fn open_start(s: &mut State, tx: &mut Tx) {
    s.huddles.with = Picker::default();
    overlay::push(s, Overlay::Huddles(Window::Start));
    tx.focus_when_shown(WITH.key, false);
}

fn start(s: &mut State, tx: &mut Tx) {
    let to = std::mem::take(&mut s.huddles.with);
    let people = to.people();
    overlay::close(s, tx);
    match to.to.first() {
        Some(Target::Channel(channel)) => huddle::enter(s, channel, tx),
        Some(Target::User(_)) => huddle::enter_with(s, &people, tx),
        None => {}
    }
}

fn edit_topic(s: &mut State, id: String, tx: &mut Tx) {
    let name = s.huddles.find(&id).map(|huddle| huddle.name.clone());
    s.huddles.topic = TextEdit::new(name.unwrap_or_default());
    overlay::push(s, Overlay::Huddles(Window::Topic(id)));
    tx.focus_when_shown("past-topic", true);
}

fn save_topic(s: &mut State, id: &str, tx: &mut Tx) {
    let topic = s.huddles.topic.text.trim().to_owned();
    if topic.is_empty() {
        return;
    }
    overlay::close(s, tx);
    let params = vec![("huddle_id", id.to_owned()), ("topic", topic.clone())];
    let id = id.to_owned();
    s.ask(
        "huddles.update",
        params,
        move |s, result, tx| match result {
            Ok(_) => {
                let mut list = s.huddles.list.iter_mut();
                if let Some(past) = list.find(|past| past.huddle.id == id) {
                    past.huddle.name = topic;
                }
            }
            Err(error) => s.toast(format!("Could not change the topic. {error}"), tx),
        },
    );
}

pub fn window(s: &State, window: &Window) -> El {
    let ui = &s.huddles;
    let small = |words: String| text(words).font(theme::LABEL).color(theme::text());
    match window {
        Window::Start => {
            let hint = if ui.with.to.is_empty() {
                "Search by name"
            } else {
                ""
            };
            // The space above is that of the ring around the field.
            let mut body = vec![WITH.field(s, hint).mt(8.0)];
            body.extend(WITH.list(s, 472.0));
            let ok = ui::button("start-ok", "Start a Huddle", Look::Primary);
            let ok = if ui.with.to.is_empty() {
                ui::off_button("start-ok", "Start a Huddle")
            } else {
                ok.default_button().on_press(start)
            };
            ui::modal_about(
                "start-huddle",
                "Start a Huddle",
                Some(small("Find a person or channel to huddle with".into())),
                520.0,
                body,
                vec![
                    ui::button("start-cancel", "Cancel", Look::Plain).on_press(overlay::close),
                    ok,
                ],
                overlay::close,
            )
        }
        Window::People(id) => {
            let Some(one) = ui.find(id) else {
                return el();
            };
            let direct = is_direct(s, &one.channel);
            let name = s.channel_name(&one.channel).to_string();
            let me = s.store().me.clone();
            let about = one.history.contains(&me).then(|| {
                let word = if direct { "with" } else { "in" };
                let time = duration(one.ended - one.started);
                small(format!("You huddled here {word} {name} for {time}"))
            });
            let rows = one.history.iter().map(|id| {
                let store = s.store();
                let user = store.user(id);
                let you = if *id == me { " (you)" } else { "" };
                let title = user.map(|user| user.title.clone()).unwrap_or_default();
                let shown = id.clone();
                row()
                    .key(format!("was-{id}"))
                    .role("button")
                    .label(s.user_name(id).to_string())
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .mx(-8.0)
                    .px(8.0)
                    .h(61.0)
                    .gap(12.0)
                    .center_y()
                    .radius(6.0)
                    .hover_fill(theme::hover())
                    .child(ui::avatar(&s.pictures, user.map(|user| &**user), 36.0))
                    .child(
                        col()
                            .shrink()
                            .child(
                                text(format!("{}{you}", s.user_name(id)))
                                    .font(theme::BODY_BOLD)
                                    .color(theme::body())
                                    .truncate(),
                            )
                            .children((!title.is_empty()).then(|| {
                                text(title)
                                    .font(theme::BODY)
                                    .color(theme::muted())
                                    .truncate()
                            })),
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        overlay::close(s, tx);
                        s.open_profile(&shown, tx);
                    })
            });
            let title = if direct { name } else { format!("#{name}") };
            let list = col().w_full().children(rows);
            ui::modal_about(
                "huddle-people-window",
                &title,
                about,
                520.0,
                vec![list],
                Vec::new(),
                overlay::close,
            )
        }
        Window::Topic(id) => {
            let long = ui.topic.text.chars().count() > 250;
            let field = ui::labeled_field(
                "past-topic",
                "New topic",
                "Enter new topic",
                &ui.topic,
                |s| Some(&mut s.huddles.topic),
            );
            let hint = if long {
                ui::alert("The topic can’t be longer than 250 characters.")
            } else {
                text("The topic is visible to everyone in the huddle")
                    .font(theme::LABEL)
                    .color(theme::muted())
            };
            let id = id.clone();
            let ok = ui::button("topic-save", "Save", Look::Primary);
            let ok = if long || ui.topic.text.trim().is_empty() {
                ui::off_button("topic-save", "Save")
            } else {
                ok.default_button()
                    .on_press(move |s: &mut State, tx: &mut Tx| save_topic(s, &id, tx))
            };
            ui::modal(
                "past-topic-window",
                "Edit Topic",
                520.0,
                vec![field, hint],
                vec![
                    ui::button("topic-cancel", "Cancel", Look::Plain).on_press(overlay::close),
                    ok,
                ],
                overlay::close,
            )
        }
    }
}

/// States of the page for snapshots.
pub mod scenes {
    use super::*;

    /// Waits until the huddles are there.
    fn then(s: &mut State, run: fn(&mut State, &mut Tx)) {
        s.ask("api.test", Vec::new(), move |s, _, tx| {
            if s.huddles.load == Load::Done {
                run(s, tx);
            } else {
                std::thread::sleep(std::time::Duration::from_millis(10));
                then(s, run);
            }
        });
    }

    fn second(s: &State) -> String {
        let past = s.huddles.list.get(1);
        past.map(|past| past.huddle.id.to_string())
            .unwrap_or_default()
    }

    pub fn menu(s: &mut State, tx: &mut Tx) {
        open(s, tx);
        then(s, |s, tx| {
            let id = second(s);
            let rows = menu_rows(s, &id);
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, format!("past-menu-{id}"), Side::Bottom, Align::End);
        });
    }

    pub fn people(s: &mut State, tx: &mut Tx) {
        open(s, tx);
        then(s, |s, _| {
            let id = second(s);
            overlay::push(s, Overlay::Huddles(Window::People(id)));
        });
    }

    pub fn topic(s: &mut State, tx: &mut Tx) {
        open(s, tx);
        then(s, |s, tx| {
            let id = second(s);
            edit_topic(s, id, tx);
        });
    }

    pub fn live(s: &mut State, tx: &mut Tx) {
        if let Some(mock) = &s.mock {
            for (user, channel) in [("UADA", "general"), ("UWREN", "general"), ("ULEO", "code")] {
                let id = {
                    let store = s.store();
                    let mut channels = store.channels();
                    let found = channels.find(|one| one.name == channel);
                    found.map(|one| one.id.clone())
                };
                if let Some(id) = id {
                    mock.come(user, &id, ruck_huddle::Voice::Silence, false);
                }
            }
        }
        open(s, tx);
    }

    /// What a person sees who was in no huddle.
    pub fn none(s: &mut State, tx: &mut Tx) {
        open(s, tx);
        then(s, |s, _| {
            s.huddles.list.clear();
            s.huddles.often.clear();
        });
    }
}

#[cfg(test)]
mod tests {
    use rune::Key;

    use super::*;
    use crate::testing::Window;

    #[test]
    fn times_are_short() {
        assert_eq!(duration(63 * 60), "1 hour 3 minutes");
        assert_eq!(duration(2 * 3600 + 20), "2 hours");
        assert_eq!(duration(41), "41 seconds");
        assert_eq!(clock(62), "1 min 2 sec");
        assert_eq!(clock(2 * 3600 + 60), "2 hours 1 min");
        assert_eq!(ago(times::now() - 3 * 3600 - 9), "3 hours ago");
        assert_eq!(ago(times::now() - 40 * DAY), "1 month ago");
    }

    #[test]
    fn the_page_filters_and_changes_huddles_that_are_over() {
        let mut window = Window::new();
        window.run(open);
        let count = |s: &State| s.huddles.list.len();
        window.until("the huddles", |s| {
            count(s) == 7 && s.huddles.list.iter().any(|past| past.replies == 2)
        });
        let often: Vec<_> = window
            .rt
            .state
            .huddles
            .often
            .iter()
            .map(|it| it.1)
            .collect();
        assert_eq!(often, [2, 1, 1], "rust, ada, hardware");
        window.frame();
        let words: Vec<String> = window
            .rt
            .elements()
            .into_iter()
            .filter_map(|it| it.text)
            .collect();
        for line in ["Parser plan", "Missed huddle invite", "1 hour 3 minutes"] {
            assert!(words.iter().any(|it| it == line), "{line}");
        }

        window.run(|s, _| {
            s.huddles.missed = true;
            filter(s, "");
        });
        window.until("the missed one", |s| count(s) == 1);
        window.run(|s, _| {
            s.huddles.missed = false;
            filter(s, "with:@sam in:#rust");
        });
        window.until("those in rust", |s| count(s) == 2);

        let id = {
            let list = &window.rt.state.huddles.list;
            let named = list.iter().find(|past| past.huddle.name.is_empty());
            named.unwrap().huddle.id.to_string()
        };
        window.click(&format!("past-menu-{id}"));
        window.run(|s, tx| menus::pick(s, "Edit huddle topic", tx));
        window.frame();
        window.write("Borrow checker");
        window.press(Key::Enter);
        window.until("the topic", |s| {
            s.huddles
                .find(&id)
                .is_some_and(|it| it.name == "Borrow checker")
        });
        window.run(open);
        window.until("slack has it too", |s| {
            s.huddles
                .find(&id)
                .is_some_and(|it| it.name == "Borrow checker")
        });
    }

    #[test]
    fn a_card_joins_and_leaves_a_huddle_that_runs() {
        let mut window = Window::new();
        window.run(scenes::live);
        window.until("both huddles", |s| {
            live(s).iter().map(|one| one.people.len()).sum::<usize>() == 3
        });
        let code = {
            let store = window.rt.state.store();
            let mut channels = store.channels();
            channels.find(|one| one.name == "code").unwrap().id.clone()
        };
        window.run(|s, _| s.huddles.more_live = true);
        window.click(&format!("live-{code}"));
        window.click("confirm-ok");
        window.until("the huddle", |s| huddle::is_in(s, &code));
        let first = live(&window.rt.state).swap_remove(0);
        assert_eq!(first.channel, code, "the own huddle is first");
        window.click("live-leave");
        window.until("no huddle", |s| s.huddle.live.is_none());
    }
}

//! The search window at the top. It jumps to a conversation or person, and starts a search.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::ops::Range;
use std::rc::Rc;

use ruck_slack::Id;
use ruck_slack::engine::Cmd;
use ruck_slack::model::{Channel, ChannelKind, User};
use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, Mark, MarkRange, PillStyle, Side, Span, TextEdit, Tx,
    col, el, rich, row, text, text_input,
};

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::Overlay;
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, State};
use crate::{chrome, emoji_picker, feedback, search, sidebar, theme, times, ui};

const SHOWN: usize = 24;
/// How long the user must stop typing before Slack is asked for more people and channels.
const PAUSE: f64 = 0.15;
/// Shorter texts match too much to ask Slack for.
const ASK_FROM: usize = 2;

#[derive(Default)]
pub struct Ui {
    /// Whole filters are pills in it, whose ids are the filters as Slack reads them.
    edit: TextEdit,
    mode: Mode,
    /// Whether the row with quick filters shows.
    filters: bool,
    /// Whether an empty field offers the last searches in place of the usual list.
    searches: bool,
    /// The row under the keyboard, valid while the text is `at_for`.
    at: usize,
    at_for: String,
    asked: String,
    ask_at: Option<(String, f64)>,
    index: RefCell<Index>,
}

/// Which row the return key takes first.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Mode {
    #[default]
    Jump,
    Search,
}

/// Names in lower case. Folding thousands of names on every key would be slow.
#[derive(Default)]
struct Index {
    version: Option<((u64, u64), u64)>,
    entries: Rc<[Entry]>,
    found_for: Option<(String, Mode, bool)>,
    found: Rc<[Row]>,
}

struct Entry {
    target: Target,
    /// Every name to match, the shown one first.
    names: Vec<String>,
    /// Added to the score, so that places the user knows come first.
    bonus: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Channel(Id),
    User(Id),
}

#[derive(Clone, Debug, PartialEq)]
enum Row {
    /// Names what follows. The keys skip it.
    Head(&'static str),
    Line,
    Threads,
    /// Search messages for the text.
    Query(String),
    /// The same in the open conversation. The text names it.
    Here(String),
    Go(Target),
    /// Puts this filter in place of the one that the user types.
    Pick(String, String, Face),
    /// Opens a month to end this filter.
    Day(&'static str),
}

impl Row {
    fn is_quiet(&self) -> bool {
        matches!(self, Self::Head(_) | Self::Line)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Face {
    Target(Target),
    Icon(Icon),
    Emoji(String),
}

/// Opens it to jump somewhere.
pub fn open(s: &mut State, tx: &mut Tx) {
    show(s, Mode::Jump, "", tx);
}

/// Opens it to search messages for `query`.
pub fn open_search(s: &mut State, query: &str, tx: &mut Tx) {
    show(s, Mode::Search, query, tx);
}

/// The menu with more filters, for a picture.
pub fn scene(s: &mut State, tx: &mut Tx) {
    show(s, Mode::Search, "", tx);
    s.switcher.filters = true;
    more_filters(s, 5, tx);
}

fn show(s: &mut State, mode: Mode, query: &str, tx: &mut Tx) {
    s.enter_card(false);
    s.switcher.mode = mode;
    s.switcher.searches = false;
    fill(s, query);
    s.switcher.filters = s.switcher.edit.pills().next().is_some();
    s.switcher.index.borrow_mut().found_for = None;
    s.overlay = Some(Overlay::Switcher);
    tx.focus_when_shown("switcher-field", false);
}

// ---- filters in the field ----

/// What a filter says as a chip, and its picture. `None` for what is no whole filter.
fn chip(s: &State, filter: &str) -> Option<(String, Icon)> {
    let (name, value) = filter.split_once(':')?;
    let store = s.store();
    let mut label = filter.to_owned();
    let icon = match (name, value) {
        (_, "") => return None,
        ("in", "activity") => Icon::Bell,
        ("from" | "with" | "to" | "creator", "me") => {
            label = format!("{name}:{}", search::me(s));
            Icon::Person
        }
        ("from" | "with" | "to" | "creator" | "in", value) if value.starts_with('@') => {
            store.users().find(|user| user.handle == value[1..])?;
            Icon::Person
        }
        ("in", value) => {
            let value = value.trim_start_matches('#');
            let channel = store.channels().find(|one| one.name == value)?;
            label = format!("in:{value}");
            if channel.kind == ChannelKind::Private {
                Icon::Lock
            } else {
                Icon::Hash
            }
        }
        ("on" | "after" | "before" | "during", _) => Icon::Calendar,
        ("has" | "hasmy", value) if value.len() > 2 && value.starts_with(':') => {
            value.strip_suffix(':')?;
            Icon::Smile
        }
        ("has", value) => HAS.iter().find(|(one, ..)| *one == value)?.2,
        ("is", value) => IS.iter().find(|(one, ..)| *one == value)?.2,
        ("type", _) => Icon::Files,
        _ => return None,
    };
    Some((label, icon))
}

const HAS: [(&str, &str, Icon); 6] = [
    ("action", "Action", Icon::Play),
    ("link", "Link", Icon::Link),
    ("pin", "Pin", Icon::Pin),
    ("reaction", "Reaction", Icon::Smile),
    ("file", "File", Icon::Files),
    ("star", "Star", Icon::Star),
];

const IS: [(&str, &str, Icon); 3] = [
    ("saved", "Saved", Icon::Bookmark),
    ("thread", "Thread", Icon::Thread),
    ("dm", "DM", Icon::Dms),
];

const FILTERS: [&str; 11] = [
    "from:", "with:", "to:", "in:", "has:", "is:", "type:", "hasmy:", "on:", "before:", "after:",
];

/// The text with the filters as Slack reads them.
fn typed(edit: &TextEdit) -> String {
    let mut out = String::new();
    let mut at = 0;
    for (range, id) in edit.pills() {
        out.push_str(&edit.text[at..range.start]);
        out.push_str(id);
        at = range.end;
    }
    out + &edit.text[at..]
}

/// Puts a search into the field.
fn fill(s: &mut State, query: &str) {
    let mut edit = TextEdit::new("").rich();
    edit.insert(query);
    absorb(s, &mut edit, true);
    if edit.pills().any(|(range, _)| range.end == edit.text.len()) {
        edit.insert(" ");
    }
    s.switcher.edit = edit;
    s.switcher.at = 0;
}

/// Makes a pill of every whole filter. The last word can still grow, unless `all` says otherwise.
fn absorb(s: &State, edit: &mut TextEdit, all: bool) {
    let next = |edit: &TextEdit| {
        let text = &edit.text;
        let pills: Vec<_> = edit.pills().map(|(range, _)| range).collect();
        words(text)
            .filter(|word| all || word.end < text.len())
            .filter(|word| {
                !pills
                    .iter()
                    .any(|pill| pill.end > word.start && pill.start < word.end)
            })
            .find_map(|word| Some((word.clone(), chip(s, &text[word])?.0)))
    };
    while let Some((word, label)) = next(edit) {
        let after = edit.text.len() - edit.range().1.max(word.end);
        let filter = edit.text[word.clone()].to_owned();
        edit.replace_with_pill(word, filter, &label);
        edit.set_caret(edit.text.len() - after);
    }
    // Only the values of the filters are bold. A paste can bring other marks.
    let mut marks: Vec<MarkRange> = Vec::new();
    for mark in edit
        .marks()
        .iter()
        .filter(|one| matches!(one.mark, Mark::Pill(_)))
    {
        let value = edit.text[mark.start..mark.end].find(':').unwrap_or(0) + 1;
        marks.push(MarkRange {
            start: mark.start + value,
            end: mark.end,
            mark: Mark::Bold,
        });
        marks.push(mark.clone());
    }
    let same = marks.len() == edit.marks().len() && marks.iter().all(|m| edit.marks().contains(m));
    if !same {
        edit.set_marks(marks);
    }
}

/// Where the words of a text are.
fn words(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let start = move |word: &str| word.as_ptr() as usize - text.as_ptr() as usize;
    text.split_whitespace()
        .map(move |word| start(word)..start(word) + word.len())
}

/// The filter at the end of the text that has no value yet: where it begins, its name and what
/// the user typed after it.
fn half(edit: &TextEdit) -> Option<(usize, &'static str, &str)> {
    let start = edit.text.rfind(char::is_whitespace);
    let start = start.map_or(0, |at| {
        at + edit.text[at..].chars().next().map_or(1, char::len_utf8)
    });
    if edit.pills().any(|(range, _)| range.end > start) {
        return None;
    }
    let word = &edit.text[start..];
    let name = FILTERS.into_iter().find(|name| word.starts_with(name))?;
    Some((start, name, &word[name.len()..]))
}

/// Adds a filter, or takes it out.
fn flip(s: &mut State, filter: &str, tx: &mut Tx) {
    let query = search::flipped(&typed(&s.switcher.edit), filter);
    fill(s, &query);
    tx.focus("switcher-field", false);
}

/// The filters that most searches need, with their names.
fn quick(s: &State) -> Vec<(String, &'static str, Icon)> {
    let mut found = Vec::new();
    if let Page::Channel(channel) = &s.page {
        let filter = search::scope(s, channel).trim().to_owned();
        if let Some((_, icon)) = chip(s, &filter) {
            let label = if icon == Icon::Person {
                "In this DM"
            } else {
                "In this channel"
            };
            found.push((filter, label, icon));
        }
    }
    found.extend([
        ("from:me".to_owned(), "From me", Icon::Person),
        (
            format!("with:{}", search::me(s)),
            "Includes me",
            Icon::Person,
        ),
        ("has:link".to_owned(), "Has a link", Icon::Link),
        ("is:thread".to_owned(), "Threads only", Icon::Thread),
        ("in:activity".to_owned(), "In Activity", Icon::Bell),
        (search::last_week(), "Last 7 days", Icon::Calendar),
    ]);
    found
}

/// Opens the filters that have no room in the row, and the ones that need a value.
fn more_filters(s: &mut State, from: usize, tx: &mut Tx) {
    let query = typed(&s.switcher.edit);
    let mut rows = Vec::new();
    let rest = quick(s).into_iter().skip(from);
    let rest = rest.map(|(filter, label, icon)| {
        let on = search::has(&query, &filter);
        let item = Item::plain(label, move |s, tx| flip(s, &filter, tx));
        menus::Row::from(item.icon(icon).checked(on))
    });
    rows.extend(rest);
    if !rows.is_empty() {
        rows.insert(0, menus::Row::Heading("Quick filters".into()));
        rows.push(menus::Row::Line);
    }
    rows.push(menus::Row::Heading("More options".into()));
    let open = [
        ("From someone", "from:", Icon::Person),
        ("Includes someone", "with:", Icon::Person),
        ("In channel", "in:", Icon::Hash),
        ("Message has", "has:", Icon::Bubble),
        ("Message is", "is:", Icon::Bubble),
        ("File type", "type:", Icon::Files),
        ("My reaction", "hasmy:", Icon::Smile),
    ];
    rows.extend(open.map(|(label, name, icon)| {
        let item = Item::plain(label, move |s, tx| {
            let query = typed(&s.switcher.edit);
            fill(s, format!("{} {name}", query.trim()).trim());
            tx.focus("switcher-field", false);
        });
        item.icon(icon).keys(name).into()
    }));
    let dates = |_: &State| {
        let days = [("On", "on:"), ("Before", "before:"), ("After", "after:")];
        let rows = days.map(|(label, name)| {
            Item::plain(label, move |s, tx| pick_day(s, name, "search-add", tx)).into()
        });
        rows.into()
    };
    rows.push(Item::more("Date", dates).icon(Icon::Calendar).into());
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "search-add", Side::Bottom, Align::Start);
}

/// Opens a month, whose day ends a filter.
fn pick_day(s: &mut State, name: &'static str, anchor: &str, tx: &mut Tx) {
    let then = move |s: &mut State, day: i64, tx: &mut Tx| {
        let query = typed(&s.switcher.edit);
        // The filter can wait in the field already.
        let query = query.trim_end().strip_suffix(name).unwrap_or(&query);
        let query = format!("{query} {name}{}", search::date(day));
        fill(s, query.trim_start());
        tx.focus("switcher-field", false);
    };
    times::calendar(s, anchor, times::day_of(times::now()), Rc::new(then), tx);
}

/// Asks Slack for names that are not here yet, once the user stops typing.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let text = match (&s.overlay, &s.page) {
        (Some(Overlay::Switcher), _) => match s.switcher.edit.pills().next() {
            // Beside a filter, only another filter looks for names.
            Some(_) if half(&s.switcher.edit).is_none() => return false,
            _ => &s.switcher.edit,
        },
        (Some(Overlay::AddPeople), _) => &s.invite.people.find,
        (None, Page::Compose) => &s.compose.to.find,
        (None, Page::Browse) => match s.directory.outside() {
            Some(field) => field,
            None => return false,
        },
        (Some(Overlay::Menu), _) => match s.menus.field() {
            Some(field) => field,
            None => return false,
        },
        _ => return false,
    };
    let text = needle(&text.text);
    if text.chars().count() < ASK_FROM || text == s.switcher.asked {
        return false;
    }
    match &s.switcher.ask_at {
        Some((waiting, at)) if *waiting == text => {
            if now >= *at {
                s.switcher.ask_at = None;
                s.switcher.asked.clone_from(&text);
                s.send(Cmd::FindUsers {
                    query: text.clone(),
                });
                s.send(Cmd::FindChannels { query: text });
            }
        }
        _ => {
            s.switcher.ask_at = Some((text, now + PAUSE));
            tx.wake_at(now + PAUSE);
        }
    }
    false
}

/// What to match names with: the last word where the text ends in a filter, else all of it.
fn needle(text: &str) -> String {
    let last = text.rsplit(' ').next().unwrap_or_default();
    let filter = ["from:", "in:", "with:", "to:"]
        .iter()
        .find_map(|name| last.strip_prefix(name));
    let text = filter.unwrap_or(text).trim();
    text.trim_start_matches(['#', '@']).to_lowercase()
}

fn entries(s: &State) -> Rc<[Entry]> {
    let store = s.store();
    let version = Some((s.look(), store.channels_version()));
    let mut index = s.switcher.index.borrow_mut();
    if index.version != version {
        index.version = version;
        index.found_for = None;
        let names = |user: &User| {
            let mut names = vec![s.user_name(&user.id).to_lowercase()];
            for name in [&user.real_name, &user.display_name, &user.handle] {
                let name = name.to_lowercase();
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
            names
        };
        // People the user talks to come first, the ones talked to last at the front.
        let mut talks: Vec<&Channel> = store
            .channels()
            .filter(|channel| channel.kind == ChannelKind::Im && !channel.latest.is_zero())
            .filter(|channel| {
                channel
                    .user
                    .as_ref()
                    .is_none_or(|id| !store.user(id).is_some_and(|user| user.is_bot))
            })
            .collect();
        talks.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.id.cmp(&b.id)));
        let talk: rustc_hash::FxHashMap<&Id, i32> = talks
            .into_iter()
            .take(24)
            .enumerate()
            .map(|(at, channel)| (&channel.id, 300 - at as i32 * 10))
            .collect();
        let channel = |channel: &Channel| {
            if channel.is_archived
                || (channel.is_dm() && channel.latest.is_zero() && !channel.is_open)
            {
                return None;
            }
            let label = match (&channel.user, channel.kind) {
                (Some(user), _) => names(store.user(user)?),
                (None, ChannelKind::Mpim) => {
                    let people = channel.people.iter().filter(|id| **id != store.me);
                    let people = people.filter_map(|id| store.user(id));
                    let people: Vec<_> = people
                        .map(|user| s.user_name(&user.id).to_lowercase())
                        .collect();
                    let name = channel.is_named.then(|| channel.name.to_lowercase());
                    name.into_iter().chain([people.join(", ")]).collect()
                }
                _ => vec![channel.name.to_lowercase()],
            };
            let bonus = if channel.is_member { 60 } else { 0 }
                + if store.is_unread(channel) { 30 } else { 0 }
                - if store.is_muted(&channel.id) { 40 } else { 0 }
                - if channel.kind == ChannelKind::Mpim {
                    60
                } else {
                    0
                }
                + talk.get(&channel.id).copied().unwrap_or(0);
            Some(Entry {
                target: Target::Channel(channel.id.clone()),
                names: label,
                bonus,
            })
        };
        let direct: rustc_hash::FxHashSet<&Id> = store
            .channels()
            .filter(|channel| channel.is_open || !channel.latest.is_zero())
            .filter_map(|channel| channel.user.as_ref())
            .collect();
        let others = store
            .users()
            .filter(|user| !user.deleted && !direct.contains(&user.id));
        let people = others.map(|user| Entry {
            target: Target::User(user.id.clone()),
            names: names(user),
            bonus: if user.is_bot { -40 } else { 0 },
        });
        index.entries = store.channels().filter_map(channel).chain(people).collect();
    }
    index.entries.clone()
}

/// Split the query once for the entire workspace. Both the query and names are lower case.
fn matcher(query: &str) -> impl Fn(&str) -> Option<i32> + '_ {
    let separator = |c: char| matches!(c, ' ' | '-' | '_' | '.' | ',' | '/');
    let words: Vec<_> = query
        .split(separator)
        .filter(|word| !word.is_empty())
        .collect();
    let letters: Vec<_> = query.chars().filter(|c| !separator(*c)).collect();
    move |name| {
        if name == query {
            return Some(1000);
        }
        // Shorter names are closer to what the user typed.
        let length = (name.len() as i32 - query.len() as i32).clamp(0, 60);
        if name.starts_with(query) {
            return Some(800 - length);
        }
        let mut matches = name.match_indices(query);
        if let Some((at, _)) = matches.next() {
            let begins = name[..at].ends_with(separator)
                || matches.any(|(at, _)| name[..at].ends_with(separator));
            return Some(if begins {
                600 - length
            } else {
                380 - length - (at as i32).min(40)
            });
        }
        // Every word somewhere, as in "team rust" for "rust-team".
        if words.len() > 1 && words.iter().all(|word| name.contains(word)) {
            return Some(320 - length);
        }
        // The letters in order, as in "gnrl" for "general". Gaps cost.
        let mut rest = name.char_indices();
        let mut last = None;
        let mut gaps = 0;
        for &letter in &letters {
            let (at, _) = rest.find(|(_, c)| *c == letter)?;
            gaps += last.map_or(at as i32 * 2, |last| at as i32 - last as i32 - 1);
            if gaps >= 24 {
                return None;
            }
            last = Some(at);
        }
        Some(200 - gaps * 6 - length)
    }
}

pub fn matching(s: &State, query: &str, allow: impl Fn(&Target) -> bool) -> Vec<Target> {
    let entries = entries(s);
    let fit = matcher(query);
    // The worst of the visible results is at the top. The original position breaks ties
    // between people with identical names, as a stable sort would.
    let mut best = BinaryHeap::with_capacity(SHOWN);
    for (index, entry) in entries.iter().enumerate() {
        if !allow(&entry.target) {
            continue;
        }
        let place = || match &entry.target {
            Target::Channel(id) => s.recent.iter().position(|known| known == id),
            Target::User(_) => None,
        };
        let (score, length) = if query.is_empty() {
            (place().map_or(0, |at| 1000 - at as i32), 0)
        } else {
            let Some(score) = entry.names.iter().filter_map(|name| fit(name)).max() else {
                continue;
            };
            let recent = place().map_or(0, |at| 150 - (at as i32 * 3).min(140));
            (score + recent, entry.names[0].len())
        };
        let rank = (Reverse(score + entry.bonus), length, &entry.names, index);
        if best.len() < SHOWN {
            best.push(rank);
        } else if let Some(mut worst) = best.peek_mut()
            && rank < *worst
        {
            *worst = rank;
        }
    }
    let mut list = best.into_sorted_vec();
    // The first recent one is open now, so the return key goes to the one before it.
    if query.is_empty() && list.len() > 1 && list[0].0 <= Reverse(1000) && s.recent.len() > 1 {
        list.swap(0, 1);
    }
    list.into_iter()
        .map(|(.., index)| entries[index].target.clone())
        .collect()
}

fn rows(s: &State) -> Rc<[Row]> {
    let edit = &s.switcher.edit;
    let text = typed(edit).trim_start().to_owned();
    entries(s);
    let key = Some((text.clone(), s.switcher.mode, s.switcher.searches));
    if s.switcher.index.borrow().found_for == key {
        return s.switcher.index.borrow().found.clone();
    }
    let mut rows = Vec::new();
    if let Some((_, name, value)) = half(edit) {
        rows = values(s, name, value);
    } else if text.trim().is_empty() {
        idle(s, &mut rows);
    } else {
        let text = text.trim();
        let here = match &s.page {
            Page::Channel(channel) => Some(search::scope(s, channel)),
            _ => None,
        };
        match here {
            // The search began in this conversation.
            Some(here) if search::has(text, here.trim()) => {
                if !search::words(text).is_empty() {
                    rows.push(Row::Here(text.to_owned()));
                }
                rows.push(Row::Query(text.to_owned()));
            }
            here => {
                rows.push(Row::Query(text.to_owned()));
                let elsewhere = text.split_whitespace().any(|word| word.starts_with("in:"));
                let here = here.filter(|_| !elsewhere);
                rows.extend(here.map(|here| Row::Here(format!("{here}{text}"))));
            }
        }
        // A search with filters is no name.
        if edit.pills().next().is_none() {
            let mut found = matching(s, &needle(text), |_| true)
                .into_iter()
                .map(Row::Go);
            // The return key jumps in one mode and searches in the other.
            if s.switcher.mode == Mode::Jump
                && let Some(first) = found.next()
            {
                rows.insert(0, first);
            }
            let found: Vec<Row> = found.collect();
            if !found.is_empty() {
                rows.push(Row::Line);
                rows.extend(found);
            }
        }
    }
    let mut index = s.switcher.index.borrow_mut();
    index.found = rows.into();
    index.found_for = key;
    index.found.clone()
}

/// What can follow the name of a filter.
fn values(s: &State, name: &'static str, value: &str) -> Vec<Row> {
    let value = value.to_lowercase();
    let query = value.trim_start_matches(['#', '@']);
    let icons = |found: &[(&str, &str, Icon)]| -> Vec<Row> {
        let fits = found.iter().filter(|(word, label, _)| {
            word.starts_with(query) || label.to_lowercase().starts_with(query)
        });
        fits.map(|(word, label, icon)| {
            let label = (*label).to_owned();
            Row::Pick(format!("{name}{word}"), label, Face::Icon(*icon))
        })
        .collect()
    };
    match name {
        "from:" | "with:" | "to:" => {
            let people = matching(s, query, |target| match target {
                Target::User(_) => true,
                Target::Channel(id) => s.store().channel(id).is_some_and(|c| c.user.is_some()),
            });
            let rows = people.into_iter().filter_map(|target| {
                let store = s.store();
                let user = match &target {
                    Target::User(id) => store.user(id),
                    Target::Channel(id) => store.user(store.channel(id)?.user.as_ref()?),
                }?;
                let filter = format!("{name}@{}", user.handle);
                let label = user.name().to_owned();
                Some(Row::Pick(filter, label, Face::Target(target)))
            });
            rows.collect()
        }
        "in:" => {
            let mut rows = icons(&[("activity", "Activity", Icon::Bell)]);
            let places = matching(s, query, |target| match target {
                // Slack has no filter for a group of people.
                Target::Channel(id) => {
                    let store = s.store();
                    let channel = store.channel(id);
                    channel.is_some_and(|channel| channel.kind != ChannelKind::Mpim)
                }
                Target::User(_) => false,
            });
            rows.extend(places.into_iter().filter_map(|target| {
                let Target::Channel(id) = &target else {
                    return None;
                };
                let filter = format!("in:{}", search::place(s, id));
                Some(Row::Pick(filter, label(s, &target).0, Face::Target(target)))
            }));
            rows
        }
        "has:" if !query.starts_with(':') => icons(&HAS),
        "is:" => icons(&IS),
        "type:" => icons(&search::TYPES.map(|(label, word)| (word, label, Icon::Files))),
        "has:" | "hasmy:" => {
            let store = s.store();
            let found = match query.trim_matches(':') {
                "" => emoji_picker::frequent(&store, SHOWN),
                query => emoji_picker::find(&store, query, SHOWN),
            };
            let rows = found.into_iter().map(|emoji| {
                let filter = format!("{name}:{emoji}:");
                Row::Pick(filter, format!(":{emoji}:"), Face::Emoji(emoji))
            });
            rows.collect()
        }
        _ => {
            let today = times::day_of(times::now());
            let days = [("Today", today), ("Yesterday", today - 1)];
            let days = days.map(|(label, day)| (search::date(day), label));
            let days = days
                .iter()
                .map(|(day, label)| (day.as_str(), *label, Icon::Calendar));
            let mut rows = icons(&days.collect::<Vec<_>>());
            if query.is_empty() {
                rows.push(Row::Day(name));
            }
            rows
        }
    }
}

/// What the window offers before the user types.
fn idle(s: &State, rows: &mut Vec<Row>) {
    let searches = |rows: &mut Vec<Row>, count: usize| {
        if !s.prefs.searches.is_empty() {
            rows.push(Row::Head("Recent searches"));
            rows.extend(s.prefs.searches.iter().take(count).cloned().map(Row::Query));
        }
    };
    if s.switcher.searches {
        searches(rows, 10);
        return;
    }
    let here = match &s.page {
        Page::Channel(channel) => Some(channel),
        _ => None,
    };
    let jump = s.switcher.mode == Mode::Jump;
    let mut waiting: Vec<Row> = {
        let store = s.store();
        let mut found: Vec<_> = store
            .channels()
            .filter(|channel| store.is_unread(channel) || s.composer.has_draft(&channel.id))
            .map(|channel| (channel.mentions == 0, channel.latest, channel.id.clone()))
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        let channels = found.into_iter().take(7);
        let mut waiting: Vec<_> = channels
            .map(|(_, _, id)| Row::Go(Target::Channel(id)))
            .collect();
        waiting.extend(store.threads_unread.then_some(Row::Threads));
        waiting
    };
    let mut recent: Vec<Row> = s
        .recent
        .iter()
        .filter(|id| Some(*id) != here)
        .map(|id| Row::Go(Target::Channel(id.clone())))
        .filter(|row| jump || !waiting.contains(row))
        .take(8)
        .collect();
    if jump {
        waiting.retain(|row| !recent.contains(row));
    }
    if !waiting.is_empty() {
        waiting.insert(0, Row::Head("Unreads & drafts"));
    }
    if !recent.is_empty() {
        recent.insert(0, Row::Head("Recent"));
    }
    if jump {
        // One press of the return key goes back to the conversation before this one.
        rows.append(&mut recent);
        rows.append(&mut waiting);
        if rows.is_empty() {
            rows.push(Row::Head("Conversations"));
            rows.extend(matching(s, "", |_| true).into_iter().take(8).map(Row::Go));
        }
    } else {
        rows.append(&mut waiting);
        searches(rows, 5);
        rows.append(&mut recent);
    }
}

fn at(s: &State, rows: &[Row]) -> usize {
    let at = if s.switcher.at_for == s.switcher.edit.text {
        s.switcher.at.min(rows.len().saturating_sub(1))
    } else {
        0
    };
    step(rows, at, 0)
}

/// Goes `by` rows on, past the heads and around the ends.
fn step(rows: &[Row], from: usize, by: isize) -> usize {
    let count = rows.len().max(1) as isize;
    let mut at = (from as isize + by).rem_euclid(count);
    for _ in 0..count {
        if !rows.get(at as usize).is_some_and(Row::is_quiet) {
            break;
        }
        at = (at + if by < 0 { -1 } else { 1 }).rem_euclid(count);
    }
    at as usize
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let rows = rows(s);
    let now = at(s, &rows);
    let next = match event.key {
        Key::Down => step(&rows, now, 1),
        Key::Up => step(&rows, now, -1),
        Key::Tab => {
            // Tab fills in what the row says, so that the user can type on.
            if let Some(row @ Row::Pick(..)) = rows.get(now) {
                take(s, row, tx);
            } else if let Some(Row::Go(target)) = rows.get(now) {
                let name = label(s, target).0;
                fill(s, &name);
            }
            return true;
        }
        Key::Enter => {
            match rows.get(now) {
                Some(row) => take(s, row, tx),
                // Nothing fits the filter, so this searches for the text as it is.
                None => {
                    let query = typed(&s.switcher.edit).trim().to_owned();
                    take(s, &Row::Query(query), tx);
                }
            }
            return true;
        }
        _ => return false,
    };
    s.switcher.at = next;
    s.switcher.at_for = s.switcher.edit.text.clone();
    tx.scroll_into_view_in("switcher", format!("switcher-{next}"));
    true
}

fn take(s: &mut State, row: &Row, tx: &mut Tx) {
    match row {
        Row::Head(_) | Row::Line => {}
        Row::Threads => {
            s.overlay = None;
            s.open_threads(tx);
        }
        Row::Query(query) | Row::Here(query) => {
            s.overlay = None;
            if !query.is_empty() {
                search::open(s, query, tx);
            }
        }
        Row::Go(Target::Channel(channel)) => {
            s.overlay = None;
            s.jump_to(channel, tx);
        }
        Row::Go(Target::User(user)) => {
            s.overlay = None;
            match s.direct_with(std::slice::from_ref(user)) {
                Some(channel) => s.jump_to(&channel, tx),
                None => s.message_people(std::slice::from_ref(user), tx),
            }
        }
        Row::Pick(filter, ..) => {
            if let Some((start, ..)) = half(&s.switcher.edit) {
                let label = chip(s, filter).map_or_else(|| filter.clone(), |(label, _)| label);
                let mut edit = std::mem::take(&mut s.switcher.edit);
                edit.replace_with_pill(start..edit.text.len(), filter.clone(), &label);
                edit.insert(" ");
                absorb(s, &mut edit, false);
                s.switcher.edit = edit;
                s.switcher.at = 0;
            }
            tx.focus("switcher-field", false);
        }
        Row::Day(name) => pick_day(s, name, "switcher-field", tx),
    }
}

/// The name to show for a target and what to say after it.
pub fn label(s: &State, target: &Target) -> (String, String) {
    match target {
        Target::Channel(id) => {
            let name = s.channel_name(id).to_string();
            let store = s.store();
            let detail = match store.channel(id) {
                Some(channel) => match &channel.user {
                    Some(user) if *user == store.me => "you".to_owned(),
                    Some(user) => store
                        .user(user)
                        .map_or_else(String::new, |user| full_name(user)),
                    None if channel.is_member => String::new(),
                    None => "Not joined".to_owned(),
                },
                None => String::new(),
            };
            (name, detail)
        }
        Target::User(id) => {
            let detail = s
                .store()
                .user(id)
                .map_or_else(String::new, |user| full_name(user));
            (s.user_name(id).to_string(), detail)
        }
    }
}

fn full_name(user: &User) -> String {
    if user.real_name == user.name() {
        String::new()
    } else {
        user.real_name.clone()
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let rows = rows(s);
    let now = at(s, &rows);
    let (left, wide) = chrome::search_place(s, cx);
    let width = (wide + 50.0).max(480.0).min(cx.window_width() - 16.0);
    let left = (left - 24.0).min(cx.window_width() - width - 8.0).max(8.0);
    let half = half(&s.switcher.edit);
    let list = ui::scroller("switcher-list")
        .role("listbox")
        .shrink()
        .children(
            rows.iter()
                .enumerate()
                .map(|(at, row)| draw(s, row, at, at == now, half.is_some())),
        );
    let card = || {
        col()
            .min_h(0.0)
            .fill(theme::bg())
            .border(1.0, theme::border())
            .shadow(8.0, 40.0, theme::shadow())
    };
    let head = card()
        .w(width)
        .max_h((cx.window_height() - 24.0).min(620.0))
        .radius(8.0)
        .clip_rounded(8.0)
        .child(field(s, rows.get(now), now, width));
    let feedback = || {
        ui::plain_button("search-feedback", "Give feedback")
            .child(
                text("Give feedback")
                    .font(theme::LABEL)
                    .color(theme::link()),
            )
            .on_press(feedback::open)
    };
    let cards = col()
        .key("switcher")
        .role("dialog")
        .label("Search")
        .modal(true, |s: &mut State| s.overlay = None)
        .on_key_preview(on_key)
        .pin(Some(left), Some(4.0), None, None)
        .w(width);
    let cards = if let Some((start, name, _)) = half {
        // The values hang on the middle of the filter's name.
        let before = &s.switcher.edit.text[..start];
        let chips = s.switcher.edit.pills().count() as f32;
        let wide = |text: &str| rune::text::measure(text, &[], theme::BODY, None).0;
        let at = 56.0 + wide(before) + chips * CHIP_ROOM + wide(name) / 2.0;
        let foot = row()
            .w_full()
            .h(31.0)
            .px(20.0)
            .gap(4.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .child(
                text("Something off?")
                    .font(theme::SMALL)
                    .color(theme::muted()),
            )
            .child(feedback());
        let values = card()
            .w(481.0)
            .max_h(260.0)
            .corners([0.0, 0.0, 8.0, 8.0])
            .child(list.py(8.0))
            .child(foot);
        cards.child(head).child(
            row()
                .w_full()
                .pl(at.min(width - 481.0).max(0.0))
                .child(values),
        )
    } else {
        let empty = rows.is_empty().then(|| {
            text("Nothing here yet")
                .font(theme::BODY)
                .color(theme::muted())
                .px(16.0)
                .py(16.0)
        });
        let quiet = rows.first().is_some_and(Row::is_quiet);
        let list = list.pt(if quiet { 0.0 } else { 8.0 }).pb(12.0);
        let cap = |icon: Icon| {
            el().size(20.0, 20.0)
                .radius(4.0)
                .center()
                .fill(theme::raised())
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .child(icon.el(12.0, theme::text()))
        };
        let foot = row()
            .w_full()
            .h(44.0)
            .px(16.0)
            .gap(5.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .child(cap(Icon::CaretUp))
            .child(cap(Icon::CaretDown))
            .child(
                text("Select")
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .ml(2.0),
            )
            .child(rune::spacer())
            .child(feedback());
        let filters = s.switcher.filters.then(|| quick_row(s, width));
        let line = el().w_full().h(1.0).fill(theme::border());
        cards.child(
            head.children(filters)
                .child(line)
                .child(list.children(empty))
                .child(foot),
        )
    };
    el().key("switcher-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(cards)
}

/// What the picture and the edges of a chip add to its words.
const CHIP_ROOM: f32 = 27.0;

/// A chip in a text of the search.
fn chip_style(icon: Icon, loud: bool) -> PillStyle {
    let (fg, bg) = if loud {
        (theme::orange(), theme::mention_wash())
    } else {
        (theme::link(), theme::link_wash())
    };
    PillStyle::new()
        .bg(bg)
        .fg(fg)
        .icon(icon.glyph())
        .radius(2.0)
        .pad_x(4.0)
        .margin_x(1.0)
}

fn field(s: &State, chosen: Option<&Row>, now: usize, width: f32) -> El {
    let edit = &s.switcher.edit;
    let placeholder = match s.switcher.mode {
        Mode::Jump => "Jump to a channel, person or message",
        Mode::Search => "Search across people, channels, files, workflows, and more",
    };
    let icons: Vec<(String, Icon)> = edit
        .pills()
        .filter_map(|(_, id)| Some((id.to_owned(), chip(s, id)?.1)))
        .collect();
    let icon = move |id: &str| {
        let found = icons.iter().find(|(known, _)| known == id);
        found.map_or(Icon::Search, |(_, icon)| *icon)
    };
    // What the return key does, after the text.
    let hint = hint(s, chosen).and_then(|hint| {
        let room = rune::text::measure(&edit.text, &[], theme::BODY, None).0;
        let hint_wide = rune::text::measure(&hint, &[], theme::BODY, None).0;
        let chips = edit.pills().count() as f32 * (CHIP_ROOM + 4.0);
        if room + chips + hint_wide > width - 190.0 {
            return None;
        }
        // The same text, but clear, takes the same room.
        let mut spans = vec![Span::new(0, edit.text.len()).color(theme::CLEAR)];
        for mark in edit.marks().iter().filter(|one| one.mark == Mark::Bold) {
            spans.push(Span::new(mark.start, mark.end).weight(700.0));
        }
        let ghost = rich(format!("{}{hint}", edit.text), spans)
            .font(theme::BODY)
            .color(theme::muted())
            .truncate();
        let pills = edit.pills().map(|(range, id)| {
            let clear = chip_style(icon(id), false)
                .bg(theme::CLEAR)
                .fg(theme::CLEAR);
            (range, clear)
        });
        let ghost = ghost.pills(pills.collect::<Vec<_>>());
        Some(
            ghost
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .inert()
                .a11y_hidden(),
        )
    });
    let input = text_input(edit, theme::BODY)
        .key("switcher-field")
        .label("Search")
        .role("combobox")
        .single_line()
        .placeholder(placeholder, theme::faint())
        .color(theme::text())
        .pill_style(move |id| chip_style(icon(id), false))
        .autofocus()
        .no_focus_ring()
        .active_descendant(format!("switcher-{now}"))
        .on_edit(|s: &mut State| &mut s.switcher.edit)
        .on_input_change(|s: &mut State, _: &mut Tx| {
            let mut edit = std::mem::take(&mut s.switcher.edit);
            absorb(s, &mut edit, false);
            s.switcher.edit = edit;
        })
        .w_full()
        .h(24.0);
    let some = !edit.text.is_empty();
    let toggle = |key: &'static str, label: &str, icon: Icon, on: bool| {
        let button = el()
            .key(key)
            .role("button")
            .label(label)
            .help(label)
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .size(28.0, 28.0)
            .center()
            .radius(8.0);
        if on {
            let icon = icon.el(18.0, theme::bg());
            button.fill(theme::link()).child(icon)
        } else {
            let icon = icon.el(18.0, theme::muted());
            button.hover_fill(theme::hover()).child(icon)
        }
    };
    let clear = |s: &mut State, tx: &mut Tx| {
        fill(s, "");
        tx.focus("switcher-field", false);
    };
    row()
        .w_full()
        .h(48.5)
        .pl(20.0)
        .pr(12.0)
        .gap(4.0)
        .center_y()
        .child(Icon::Search.el(20.0, theme::muted()).mr(12.0))
        .child(
            el().grow(1.0)
                .shrink()
                .h(24.0)
                .clip_x()
                .children(hint)
                .child(input),
        )
        .children(some.then(|| {
            ui::plain_button("search-clear", "Clear")
                .h(28.0)
                .px(8.0)
                .hover_fill(theme::hover())
                .child(text("Clear").font(theme::LABEL).color(theme::muted()))
                .on_press(clear)
        }))
        .children(some.then(|| el().size(1.0, 16.0).ml(4.0).mr(4.0).fill(theme::border())))
        .child(
            toggle(
                "search-filters",
                "Filters",
                Icon::Filter,
                s.switcher.filters,
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.switcher.filters = !s.switcher.filters;
                tx.focus("switcher-field", false);
            }),
        )
        .children((!some).then(|| {
            toggle(
                "search-recent",
                "Recent searches",
                Icon::Clock,
                s.switcher.searches,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.switcher.searches = !s.switcher.searches;
                clear(s, tx);
            })
        }))
}

/// What the return key does with the chosen row, after what the user typed.
fn hint(s: &State, chosen: Option<&Row>) -> Option<String> {
    let text = &s.switcher.edit.text;
    if text.trim().is_empty() {
        return None;
    }
    let Some(Row::Go(target)) = chosen else {
        return Some(" \u{2014} Search".into());
    };
    let name = label(s, target).0;
    let rest = name.get(text.len()..).filter(|_| {
        let start = name.get(..text.len());
        start.is_some_and(|start| start.to_lowercase() == text.to_lowercase())
    });
    Some(format!("{} \u{2014} Open", rest.unwrap_or_default()))
}

/// The quick filters that have room, and a button for the others.
fn quick_row(s: &State, width: f32) -> El {
    let query = typed(&s.switcher.edit);
    let all = quick(s);
    let mut room = width - 32.0 - 28.0;
    let mut shown = 0;
    for (_, label, _) in &all {
        let words = rune::text::measure(label, &[], theme::SMALL_BOLD, None).0;
        room -= words + 18.0 + 24.0 + 8.0;
        if room < 0.0 {
            break;
        }
        shown += 1;
    }
    let button = |key: String, label: &str, on: bool| {
        let button = el()
            .key(key)
            .role("button")
            .label(label)
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .center()
            .radius(8.0);
        if on {
            button.fill(theme::link()).border(1.0, theme::link())
        } else {
            button
                .fill(theme::raised())
                .hover_fill(theme::hover())
                .border(1.0, theme::border())
        }
    };
    let filters = all.into_iter().take(shown).enumerate();
    let filters = filters.map(|(at, (filter, label, icon))| {
        let on = search::has(&query, &filter);
        let ink = if on { theme::bg() } else { theme::muted() };
        button(format!("search-quick-{at}"), label, on)
            .child(
                row()
                    .px(12.0)
                    .gap(4.0)
                    .center_y()
                    .child(icon.el(14.0, ink))
                    .child(text(label).font(theme::SMALL_BOLD).color(ink)),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| flip(s, &filter, tx))
    });
    row()
        .w_full()
        .h(40.0)
        .px(16.0)
        .pb(12.0)
        .gap(8.0)
        .children(filters)
        .child(
            button("search-add".into(), "More filters", false)
                .w(28.0)
                .expanded(menus::is_open(s, "search-add"))
                .child(Icon::Plus.el(16.0, theme::muted()))
                .on_press(move |s: &mut State, tx: &mut Tx| more_filters(s, shown, tx)),
        )
}

/// A search with its filters as chips and its words in bold.
fn said(s: &State, lead: &str, query: &str) -> El {
    let me = search::me(s);
    let mut words = lead.to_owned();
    let (mut spans, mut pills) = (Vec::new(), Vec::new());
    for word in query.split_whitespace() {
        if words.len() > lead.len() {
            words.push(' ');
        }
        let start = words.len();
        match chip(s, word) {
            Some((label, icon)) => {
                let value = start + label.find(':').map_or(0, |at| at + 1);
                let mine = label.split_once(':').is_some_and(|(_, value)| value == me);
                words.push_str(&label);
                spans.push(Span::new(value, words.len()).weight(700.0));
                pills.push((start..words.len(), chip_style(icon, mine)));
            }
            None => {
                words.push_str(word);
                spans.push(Span::new(start, words.len()).weight(700.0));
            }
        }
    }
    rich(words, spans)
        .font(theme::BODY)
        .color(theme::text())
        .shrink()
        .truncate()
        .pills(pills)
}

fn draw(s: &State, item: &Row, at: usize, selected: bool, value: bool) -> El {
    match item {
        Row::Head(label) => {
            return text(*label)
                .font(theme::LABEL)
                .color(theme::muted())
                .px(16.0)
                .pt(14.0)
                .pb(9.0);
        }
        Row::Line => {
            let line = el().w_full().h(1.0).fill(theme::border());
            return el().w_full().py(8.0).child(line);
        }
        _ => {}
    }
    let taken = item.clone();
    let line = row()
        .key(format!("switcher-{at}"))
        .role("option")
        .focus_selected(selected)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(40.0)
        .px(16.0)
        .gap(if value { 8.0 } else { 11.0 })
        .center_y()
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| take(s, &taken, tx));
    let line = if selected {
        line.fill(theme::raised())
    } else {
        line
    };
    let soft = |label: &str| {
        text(label)
            .font(theme::LABEL)
            .color(theme::muted())
            .shrink()
            .truncate()
    };
    let plate = |mark: El| {
        el().size(24.0, 24.0)
            .radius(4.0)
            .center()
            .fill(theme::hover())
            .child(mark)
    };
    let icon = |icon: Icon| plate(icon.el(17.0, theme::text()));
    let bare = |mark: El| el().size(24.0, 24.0).center().child(mark);
    // The part of a name that the user typed is bold.
    let name = |name: &str| {
        let typed = needle(&typed(&s.switcher.edit));
        let at = name
            .to_lowercase()
            .find(&typed)
            .filter(|_| !typed.is_empty());
        let bold = at.map(|at| at..at + typed.len());
        let bold = bold.filter(|range| name.get(range.clone()).is_some());
        let spans = bold.map(|range| Span::new(range.start, range.end).weight(700.0));
        rich(name.to_owned(), spans.into_iter().collect())
            .font(theme::BODY)
            .color(theme::text())
            .shrink()
            .truncate()
    };
    let place = |target: &Target| match target {
        Target::Channel(id) if s.composer.has_draft(id) => icon(Icon::Edit),
        Target::Channel(id) => {
            let store = s.store();
            match store.channel(id).and_then(|channel| channel.user.clone()) {
                Some(user) => {
                    drop(store);
                    ui::avatar_with_presence(s, &user, 24.0)
                }
                None => {
                    drop(store);
                    plate(mark(s, target, theme::text()))
                }
            }
        }
        Target::User(user) => ui::avatar_with_presence(s, user, 24.0),
    };
    let line = match item {
        Row::Head(_) | Row::Line => line,
        Row::Threads => line
            .label("Threads")
            .child(icon(Icon::Thread))
            .child(name("Threads"))
            .child(rune::spacer()),
        Row::Query(query) | Row::Here(query) => {
            let mut query = query.clone();
            let (mark, lead) = if s.switcher.edit.text.trim().is_empty() {
                // An older search, which the user did not type now.
                (Icon::Clock, "")
            } else if matches!(item, Row::Query(_)) {
                (Icon::Search, "Show results for: ")
            } else {
                if let Page::Channel(id) = &s.page {
                    query = search::flipped(&query, search::scope(s, id).trim());
                }
                (Icon::FindInPage, "Show results in this channel for: ")
            };
            line.label(format!("{lead}{query}"))
                .child(bare(mark.el(18.0, theme::text())))
                .child(said(s, lead, &query))
                .child(rune::spacer())
        }
        Row::Go(target) => {
            let (title, detail) = label(s, target);
            let blur = match target {
                Target::Channel(id) => blur_of(s, id).name,
                Target::User(_) => 0.0,
            };
            line.hover_group()
                .label(title.clone())
                .child(place(target))
                .child(blurred(name(&title), blur))
                .children((!detail.is_empty()).then(|| soft(&detail)))
                .children(status(s, target))
                .child(rune::spacer())
                .children(badge(s, target))
        }
        Row::Pick(filter, title, face) => {
            let (face, detail) = match face {
                Face::Target(target) => {
                    let detail = label(s, target).1;
                    let user = match target {
                        Target::User(user) => Some(user.clone()),
                        Target::Channel(id) => {
                            let store = s.store();
                            store.channel(id).and_then(|channel| channel.user.clone())
                        }
                    };
                    let face = match user {
                        Some(user) => {
                            ui::avatar(&s.pictures, s.store().user(&user).map(|user| &**user), 20.0)
                        }
                        None => mark(s, target, theme::text()),
                    };
                    (face, detail)
                }
                Face::Icon(icon) => (icon.el(18.0, theme::text()), String::new()),
                Face::Emoji(emoji) => {
                    let emoji = crate::messages::body::emoji(s, emoji, 18.0);
                    (emoji, String::new())
                }
            };
            line.label(filter.clone())
                .child(bare(face))
                .child(
                    text(title.clone())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .shrink()
                        .truncate(),
                )
                .children((!detail.is_empty()).then(|| soft(&detail)))
                .child(rune::spacer())
        }
        Row::Day(_) => line
            .label("Choose a day")
            .child(bare(Icon::Calendar.el(18.0, theme::text())))
            .child(
                text("Choose a day\u{2026}")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(rune::spacer()),
    };
    line.children(selected.then(|| {
        text("Enter")
            .font(theme::LABEL)
            .color(theme::text())
            .px(6.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
    }))
}

pub fn mark(s: &State, target: &Target, color: rune::Color) -> El {
    match target {
        Target::Channel(id) => match s.store().channel(id) {
            Some(channel) => sidebar::channel_mark(s, channel, color),
            None => el().size(20.0, 20.0),
        },
        Target::User(id) => ui::avatar_with_presence(s, id, 20.0),
    }
}

fn status(s: &State, target: &Target) -> Option<El> {
    let store = s.store();
    let user = match target {
        Target::User(id) => id,
        Target::Channel(id) => store.channel(id)?.user.as_ref()?,
    };
    let emoji = &store.user(user)?.status_emoji;
    (!emoji.is_empty()).then(|| crate::messages::body::emoji(s, emoji, 16.0))
}

fn badge(s: &State, target: &Target) -> Option<El> {
    let Target::Channel(id) = target else {
        return None;
    };
    let mentions = s.store().channel(id)?.mentions;
    (mentions > 0).then(|| ui::badge(s, mentions))
}

#[cfg(test)]
mod tests {
    use super::matcher;

    fn first<'a>(query: &str, names: &[&'a str]) -> &'a str {
        let fit = matcher(query);
        let best = names.iter().filter_map(|name| Some((fit(name)?, *name)));
        best.max_by_key(|(score, _)| *score).unwrap().1
    }

    #[test]
    fn closer_names_win() {
        assert_eq!(
            first("general", &["not-general", "general", "generally"]),
            "general"
        );
        assert_eq!(
            first("ship", &["friendship", "team-ship", "worship"]),
            "team-ship"
        );
        assert_eq!(first("gnrl", &["great-narrow-rail", "general"]), "general");
        assert_eq!(first("team rust", &["rust-team", "teamwork"]), "rust-team");
        assert_eq!(matcher("xyz")("general"), None);
        assert!(matcher("ß")("straße").is_some());
    }
}

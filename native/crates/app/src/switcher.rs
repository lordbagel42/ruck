//! The search window at the top. It jumps to a conversation or person, and starts a search.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{
    Cursor, Cx, El, Key, KeyEvent, Span, TextEdit, Tx, col, el, rich, row, text, text_input,
};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, ChannelKind, User};

use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, State};
use crate::{chrome, search, sidebar, theme, ui};

const SHOWN: usize = 24;
/// How long the user must stop typing before Slack is asked for more people and channels.
const PAUSE: f64 = 0.15;
/// Shorter texts match too much to ask Slack for.
const ASK_FROM: usize = 2;

#[derive(Default)]
pub struct Ui {
    edit: TextEdit,
    mode: Mode,
    /// What an empty field offers in place of the usual list.
    extra: Option<Extra>,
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Extra {
    Filters,
    Searches,
}

/// Names in lower case. Folding thousands of names on every key would be slow.
#[derive(Default)]
struct Index {
    version: Option<(u64, u64)>,
    entries: Rc<[Entry]>,
    found_for: Option<(String, Mode, Option<Extra>)>,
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
    Threads,
    /// Search messages for the text.
    Query(String),
    Go(Target),
    /// Puts this in place of the last word.
    Complete(String, Option<Target>, &'static str),
}

/// Opens it to jump somewhere.
pub fn open(s: &mut State, tx: &mut Tx) {
    show(s, Mode::Jump, "", tx);
}

/// Opens it to search messages for `query`.
pub fn open_search(s: &mut State, query: &str, tx: &mut Tx) {
    show(s, Mode::Search, query, tx);
}

fn show(s: &mut State, mode: Mode, query: &str, tx: &mut Tx) {
    s.enter_card(false);
    s.switcher.mode = mode;
    s.switcher.extra = None;
    s.switcher.edit = TextEdit::default();
    s.switcher.edit.insert(query);
    s.switcher.at = 0;
    s.switcher.index.borrow_mut().found_for = None;
    s.overlay = Some(Overlay::Switcher);
    tx.focus_when_shown("switcher-field", false);
}

/// Asks Slack for names that are not here yet, once the user stops typing.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let text = match (&s.overlay, &s.page) {
        (Some(Overlay::Switcher), _) => &s.switcher.edit,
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
    let version = Some((store.names_version, store.channels_version()));
    let mut index = s.switcher.index.borrow_mut();
    if index.version != version {
        index.version = version;
        index.found_for = None;
        let names = |user: &User| {
            let mut names = vec![user.name().to_lowercase()];
            for name in [&user.real_name, &user.handle] {
                let name = name.to_lowercase();
                if !name.is_empty() && !names.contains(&name) {
                    names.push(name);
                }
            }
            names
        };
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
                    vec![
                        people
                            .map(|user| user.name().to_lowercase())
                            .collect::<Vec<_>>()
                            .join(", "),
                    ]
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
                };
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

/// How well a name fits. `None` means not at all. Both are in lower case.
fn fit(query: &str, name: &str) -> Option<i32> {
    if name == query {
        return Some(1000);
    }
    // Shorter names are closer to what the user typed.
    let length = (name.len() as i32 - query.len() as i32).clamp(0, 60);
    if name.starts_with(query) {
        return Some(800 - length);
    }
    let separator = |c: char| matches!(c, ' ' | '-' | '_' | '.' | ',' | '/');
    let inside = name.match_indices(query).map(|(at, _)| at).next();
    if let Some(at) = inside {
        let begins = name
            .match_indices(query)
            .any(|(at, _)| name[..at].ends_with(separator));
        return Some(if begins {
            600 - length
        } else {
            380 - length - (at as i32).min(40)
        });
    }
    // Every word somewhere, as in "team rust" for "rust-team".
    let words: Vec<&str> = query
        .split(separator)
        .filter(|word| !word.is_empty())
        .collect();
    if words.len() > 1 && words.iter().all(|word| name.contains(word)) {
        return Some(320 - length);
    }
    // The letters in order, as in "gnrl" for "general". Gaps cost.
    let mut rest = name.char_indices();
    let mut last = None;
    let mut gaps = 0;
    for letter in query.chars().filter(|c| !separator(*c)) {
        let (at, _) = rest.find(|(_, c)| *c == letter)?;
        gaps += last.map_or(at as i32 * 2, |last| at as i32 - last as i32 - 1);
        last = Some(at);
    }
    (gaps < 24).then_some(200 - gaps * 6 - length)
}

pub fn matching(s: &State, query: &str, allow: impl Fn(&Target) -> bool) -> Vec<Target> {
    let entries = entries(s);
    let place = |target: &Target| match target {
        Target::Channel(id) => s.recent.iter().position(|known| known == id),
        Target::User(_) => None,
    };
    if query.is_empty() {
        let mut list: Vec<(i32, &Entry)> = entries
            .iter()
            .filter(|entry| allow(&entry.target))
            .map(|entry| {
                let recent = place(&entry.target).map_or(0, |at| 1000 - at as i32);
                (recent + entry.bonus, entry)
            })
            .collect();
        list.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.names.cmp(&b.1.names)));
        // The first recent one is open now, so the return key goes to the one before it.
        if list.len() > 1 && list[0].0 >= 1000 && s.recent.len() > 1 {
            list.swap(0, 1);
        }
        return list
            .iter()
            .take(SHOWN)
            .map(|(_, entry)| entry.target.clone())
            .collect();
    }
    let mut list: Vec<(i32, &Entry)> = entries
        .iter()
        .filter(|entry| allow(&entry.target))
        .filter_map(|entry| {
            let best = entry
                .names
                .iter()
                .filter_map(|name| fit(query, name))
                .max()?;
            let recent = place(&entry.target).map_or(0, |at| 150 - (at as i32 * 3).min(140));
            Some((best + entry.bonus + recent, entry))
        })
        .collect();
    list.sort_by(|a, b| {
        let size = |entry: &Entry| entry.names[0].len();
        b.0.cmp(&a.0)
            .then_with(|| size(a.1).cmp(&size(b.1)))
            .then_with(|| a.1.names.cmp(&b.1.names))
    });
    list.iter()
        .take(SHOWN)
        .map(|(_, entry)| entry.target.clone())
        .collect()
}

const FILTERS: [(&str, &str); 11] = [
    ("from:", "From someone"),
    ("with:", "Includes someone"),
    ("in:", "In a channel or DM"),
    ("has:", "Message has a link, pin, reaction or file"),
    ("is:", "Message is saved, in a thread or in a DM"),
    ("type:", "File type"),
    ("hasmy:", "My reaction"),
    ("on:", "On a date"),
    ("before:", "Before a date"),
    ("after:", "After a date"),
    ("during:", "During a month or year"),
];

/// The filters that most searches need, where the text does not have them yet.
fn quick(s: &State, text: &str) -> Vec<Row> {
    let mut found = Vec::new();
    if let Page::Channel(channel) = &s.page {
        let store = s.store();
        let direct = store.channel(channel).is_some_and(|one| one.is_dm());
        let label = if direct {
            "In this DM"
        } else {
            "In this channel"
        };
        drop(store);
        found.push((search::scope(s, channel).trim().to_owned(), label));
    }
    found.extend([
        ("from:me".to_owned(), "From me"),
        (format!("with:{}", search::me(s)), "Includes me"),
        ("has:link".to_owned(), "Has a link"),
        ("is:thread".to_owned(), "Threads only"),
        (search::last_week(), "Last 7 days"),
    ]);
    found.retain(|(filter, _)| !search::has(text, filter));
    let rows = found.into_iter();
    rows.map(|(filter, label)| Row::Complete(format!("{filter} "), None, label))
        .collect()
}

fn rows(s: &State) -> Rc<[Row]> {
    let text = s.switcher.edit.text.trim_start().to_owned();
    entries(s);
    let key = Some((text.clone(), s.switcher.mode, s.switcher.extra));
    if s.switcher.index.borrow().found_for == key {
        return s.switcher.index.borrow().found.clone();
    }
    let last = text.rsplit(' ').next().unwrap_or_default();
    let query = needle(&text);
    let mut rows = Vec::new();
    let search = Row::Query(text.trim().to_owned());
    if last.starts_with("from:") || last.starts_with("with:") || last.starts_with("to:") {
        let filter = &last[..=last.find(':').unwrap_or(0)];
        rows.push(search);
        let people = matching(s, &query, |target| match target {
            Target::User(_) => true,
            Target::Channel(id) => s.store().channel(id).is_some_and(|c| c.user.is_some()),
        });
        rows.extend(people.into_iter().filter_map(|target| {
            let store = s.store();
            let user = match &target {
                Target::User(id) => store.user(id),
                Target::Channel(id) => store.user(store.channel(id)?.user.as_ref()?),
            }?;
            Some(Row::Complete(
                format!("{filter}@{} ", user.handle),
                Some(target),
                "",
            ))
        }));
    } else if last.starts_with("in:") {
        rows.push(search);
        let channels = matching(s, &query, |target| matches!(target, Target::Channel(_)));
        rows.extend(channels.into_iter().filter_map(|target| {
            let Target::Channel(id) = &target else {
                return None;
            };
            let place = search::place(s, id);
            Some(Row::Complete(format!("in:{place} "), Some(target), ""))
        }));
    } else if text.trim().is_empty() {
        idle(s, &mut rows);
    } else if text.ends_with(' ') && search::words(&text).is_empty() {
        // Only filters so far, as in a search that began in a conversation.
        rows.push(search);
        rows.push(Row::Head("Quick filters"));
        rows.extend(quick(s, &text));
    } else {
        let mut found = matching(s, &query, |_| true).into_iter().map(Row::Go);
        // The return key jumps in one mode and searches in the other.
        if s.switcher.mode == Mode::Jump {
            rows.extend(found.next());
        }
        rows.push(search);
        if let Page::Channel(channel) = &s.page {
            rows.push(Row::Query(format!(
                "{}{}",
                search::scope(s, channel),
                text.trim()
            )));
        }
        rows.extend(found);
    }
    let mut index = s.switcher.index.borrow_mut();
    index.found = rows.into();
    index.found_for = key;
    index.found.clone()
}

/// What the window offers before the user types.
fn idle(s: &State, rows: &mut Vec<Row>) {
    if s.switcher.extra == Some(Extra::Filters) {
        rows.push(Row::Head("Quick filters"));
        rows.extend(quick(s, ""));
        rows.push(Row::Head("More options"));
        rows.extend(FILTERS.map(|(name, detail)| Row::Complete(name.to_owned(), None, detail)));
        return;
    }
    let searches = |rows: &mut Vec<Row>, count: usize| {
        if !s.prefs.searches.is_empty() {
            rows.push(Row::Head("Recent searches"));
            rows.extend(s.prefs.searches.iter().take(count).cloned().map(Row::Query));
        }
    };
    if s.switcher.extra == Some(Extra::Searches) {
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
        if !matches!(rows.get(at as usize), Some(Row::Head(_))) {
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
            if let Some(row @ Row::Complete(..)) = rows.get(now) {
                take(s, row, tx);
            } else if let Some(Row::Go(target)) = rows.get(now) {
                let name = label(s, target).0;
                s.switcher.edit = TextEdit::default();
                s.switcher.edit.insert(&name);
            }
            return true;
        }
        Key::Enter => {
            if let Some(row) = rows.get(now) {
                take(s, row, tx);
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
        Row::Head(_) => {}
        Row::Threads => {
            s.overlay = None;
            s.open_threads(tx);
        }
        Row::Query(query) => {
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
        Row::Complete(filled, ..) => {
            let text = &s.switcher.edit.text;
            let keep = text.rfind(' ').map_or(0, |at| at + 1);
            let whole = format!("{}{filled}", &text[..keep]);
            s.switcher.edit = TextEdit::default();
            s.switcher.edit.insert(&whole);
            tx.focus("switcher-field", false);
        }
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
    let placeholder = match s.switcher.mode {
        Mode::Jump => "Jump to a channel, person or message",
        Mode::Search => "Search across people, channels, files, workflows, and more",
    };
    let extra = |key: &'static str, label: &str, icon: Icon, extra: Extra| {
        let on = s.switcher.extra == Some(extra);
        let button =
            ui::icon_button(key, label, icon).on_press(move |s: &mut State, tx: &mut Tx| {
                s.switcher.extra = (!on).then_some(extra);
                s.switcher.edit = TextEdit::default();
                s.switcher.at = 0;
                tx.focus("switcher-field", false);
            });
        if on {
            button.fill(theme::hover())
        } else {
            button
        }
    };
    let field = row()
        .w_full()
        .h(49.0)
        .pl(20.0)
        .pr(10.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(Icon::Search.el(20.0, theme::muted()).mr(12.0))
        .child(
            text_input(&s.switcher.edit, theme::BODY)
                .key("switcher-field")
                .label("Search")
                .role("combobox")
                .single_line()
                .placeholder(placeholder, theme::faint())
                .color(theme::text())
                .autofocus()
                .no_focus_ring()
                .active_descendant(format!("switcher-{now}"))
                .on_edit(|s: &mut State| &mut s.switcher.edit)
                .grow(1.0)
                .shrink()
                .h(24.0),
        )
        .children((!s.switcher.edit.text.is_empty()).then(|| {
            ui::plain_button("search-clear", "Clear")
                .h(28.0)
                .px(8.0)
                .mr(4.0)
                .hover_fill(theme::hover())
                .child(text("Clear").font(theme::LABEL).color(theme::muted()))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.switcher.edit = TextEdit::default();
                    s.switcher.at = 0;
                    tx.focus("switcher-field", false);
                })
        }))
        .child(extra(
            "search-filters",
            "Filters",
            Icon::Filter,
            Extra::Filters,
        ))
        .children(s.switcher.edit.text.is_empty().then(|| {
            extra(
                "search-recent",
                "Recent searches",
                Icon::Clock,
                Extra::Searches,
            )
        }));
    let empty = rows.is_empty().then(|| {
        text("Nothing here yet")
            .font(theme::BODY)
            .color(theme::muted())
            .px(16.0)
            .py(16.0)
    });
    let list = ui::scroller("switcher-list")
        .role("listbox")
        .shrink()
        .pb(12.0)
        .children(
            rows.iter()
                .enumerate()
                .map(|(at, row)| draw(s, row, at, at == now)),
        )
        .children(empty);
    let cap = |icon: Icon| {
        el().size(20.0, 20.0)
            .radius(4.0)
            .center()
            .border(1.0, theme::border())
            .child(icon.el(12.0, theme::text()))
    };
    let hint = |label: &str| text(label).font(theme::LABEL).color(theme::muted());
    let foot = row()
        .w_full()
        .h(44.0)
        .px(16.0)
        .gap(5.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(cap(Icon::CaretUp))
        .child(cap(Icon::CaretDown))
        .child(hint("Select").ml(4.0))
        .child(rune::spacer())
        .child(ui::keycap("Tab"))
        .child(hint("Complete").ml(4.0));
    el().key("switcher-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(
            col()
                .key("switcher")
                .role("dialog")
                .label("Search")
                .modal(true, |s: &mut State| s.overlay = None)
                .on_key_preview(on_key)
                .pin(Some(left), Some(4.0), None, None)
                .w(width)
                .max_h((cx.window_height() - 24.0).min(620.0))
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .shadow(8.0, 40.0, theme::shadow())
                .child(field)
                .child(list)
                .child(foot),
        )
}

fn draw(s: &State, item: &Row, at: usize, selected: bool) -> El {
    if let Row::Head(label) = item {
        return text(*label)
            .font(theme::LABEL)
            .color(theme::muted())
            .px(16.0)
            .pt(14.0)
            .pb(9.0);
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
        .gap(11.0)
        .center_y()
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| take(s, &taken, tx));
    let line = if selected {
        line.fill(theme::raised())
    } else {
        line
    };
    let strong = |label: &str| {
        text(label)
            .font(theme::BODY)
            .color(theme::text())
            .shrink()
            .truncate()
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
        Row::Head(_) => line,
        Row::Threads => line
            .label("Threads")
            .child(icon(Icon::Thread))
            .child(strong("Threads"))
            .child(rune::spacer()),
        Row::Query(query) => {
            let typed = s.switcher.edit.text.trim();
            let here = match &s.page {
                Page::Channel(id) => search::scope(s, id),
                _ => String::new(),
            };
            let (mark, lead, query) = match query.strip_prefix(&here) {
                // An older search, which the user did not type now.
                _ if typed.is_empty() => (Icon::Clock, "", query.as_str()),
                Some(rest) if !here.is_empty() && rest == typed => {
                    (Icon::FindInPage, "Show results in this channel for: ", rest)
                }
                _ => (Icon::Search, "Show results for: ", query.as_str()),
            };
            let label = format!("{lead}{query}");
            let bold = Span::new(lead.len(), label.len()).weight(700.0);
            line.label(label.clone())
                .child(
                    el().size(24.0, 24.0)
                        .center()
                        .child(mark.el(18.0, theme::text())),
                )
                .child(
                    rich(label, vec![bold])
                        .font(theme::BODY)
                        .color(theme::text())
                        .shrink()
                        .truncate(),
                )
                .child(rune::spacer())
        }
        Row::Go(target) => {
            let (name, detail) = label(s, target);
            let blur = match target {
                Target::Channel(id) => blur_of(s, id).name,
                Target::User(_) => 0.0,
            };
            line.hover_group()
                .label(name.clone())
                .child(place(target))
                .child(blurred(strong(&name), blur))
                .children((!detail.is_empty()).then(|| soft(&detail)))
                .children(status(s, target))
                .child(rune::spacer())
                .children(badge(s, target))
        }
        Row::Complete(filled, target, detail) => {
            let detail = match target {
                Some(target) => label(s, target).0,
                None => (*detail).to_owned(),
            };
            line.label(filled.trim().to_owned())
                .child(match target {
                    Some(target) => place(target),
                    None => icon(Icon::Filter),
                })
                .child(strong(filled.trim()))
                .child(soft(&detail))
                .child(rune::spacer())
        }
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
    use super::fit;

    fn first<'a>(query: &str, names: &[&'a str]) -> &'a str {
        let best = names
            .iter()
            .filter_map(|name| Some((fit(query, name)?, *name)));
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
        assert_eq!(fit("xyz", "general"), None);
        assert!(fit("ß", "straße").is_some());
    }
}

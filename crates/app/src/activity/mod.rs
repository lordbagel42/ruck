//! The Activity page: what happened to the user, in tabs with filters. A row opens its
//! conversation or thread beside the list.

mod filter;
mod head;
mod item;
mod row;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::collections::{BTreeSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;

use ruck_slack::engine::Event;
use ruck_slack::model::Message;
use ruck_slack::{Id, Ts};
use rune::{El, Key, KeyEvent, TextEdit, Tx, col};
use serde_json::{Value, json};

use crate::cards::{self, Load};
use crate::overlay::{self, Confirm};
use crate::state::{Page, Pane, State, Tab};
use crate::{connect, lists, messages, settings, theme, ui};
use filter::{Filter, View};
use item::{Item, What};

pub use head::{Window, window};

/// How many new messages stay here until Slack says what they are.
const RECENT: usize = 64;
/// The key of the list that scrolls.
const LIST: &str = "activity-list";
/// A user who scrolled less than this is still at the top.
const NEAR_TOP: f32 = 40.0;
/// How many lists of tabs and filters stay loaded.
const KEPT: usize = 8;
/// How long a new reaction shows in place of the bell on the rail.
const FLASH: f64 = 3.0;

pub struct Ui {
    views: Vec<View>,
    /// The ID of the open tab.
    here: String,
    /// One line for each item.
    dense: bool,
    /// What Slack sent, for each filter that the user looked at. The first one has no filter.
    lists: Vec<List>,
    /// The words that the rows must have, while their field is open.
    find: Option<TextEdit>,
    picked: Option<Picked>,
    /// The row whose conversation is open beside the list.
    pub open: Option<String>,
    /// The row that has the keyboard, and the one under the pointer.
    active: Option<String>,
    hovered: Option<String>,
    /// The pointer is on the list.
    over: bool,
    /// Keys put the keyboard in a row, so the reader may be reading there. A click may give a row
    /// the keyboard too, and that says nothing about reading.
    reading: bool,
    /// When the pointer last moved, scrolled or pressed in the list. A pointer that rests on the
    /// list says nothing, while its person types elsewhere.
    touched: Option<f64>,
    /// The page that opens now belongs beside the list.
    pub opens: bool,
    /// The choices under "Mentions" show in the menu with the filters.
    unfolded: bool,
    /// The newest messages of all conversations. Slack tells about them before it says that they
    /// belong here.
    recent: VecDeque<(Id, Arc<Message>)>,
    /// How wide the list is.
    pub width: Cell<f32>,
    make: head::Make,
    /// When the ages of the open list grow by a minute.
    counted: f64,
    /// Which words an empty list shows.
    turn: usize,
    /// The reaction that the rail shows in place of its bell for a moment.
    flash: Option<Flash>,
}

struct Flash {
    name: String,
    /// When it leaves the bell, on the runtime's clock. `None` until a tick sets it.
    until: Option<f64>,
}

/// The rows that the user acts on together.
#[derive(Default)]
struct Picked {
    keys: BTreeSet<String>,
    /// Also what is not loaded yet.
    everything: bool,
}

#[derive(Default)]
struct List {
    filter: Filter,
    load: Load,
    items: Vec<Item>,
    /// Where the next page starts.
    next: Option<String>,
    /// The next page is on its way.
    busy: bool,
}

impl Default for Ui {
    fn default() -> Self {
        let all = View::all();
        Self {
            here: all.id.clone(),
            views: vec![all],
            dense: false,
            lists: vec![List::default()],
            find: None,
            picked: None,
            open: None,
            active: None,
            hovered: None,
            over: false,
            reading: false,
            touched: None,
            opens: false,
            unfolded: false,
            recent: VecDeque::new(),
            width: Cell::new(0.0),
            make: Default::default(),
            counted: 0.0,
            turn: 0,
            flash: None,
        }
    }
}

impl Ui {
    fn view(&self) -> &View {
        let here = self.views.iter().find(|view| view.id == self.here);
        here.unwrap_or(&self.views[0])
    }

    fn view_mut(&mut self) -> &mut View {
        let at = self.views.iter().position(|view| view.id == self.here);
        &mut self.views[at.unwrap_or(0)]
    }

    fn list(&self) -> &List {
        let now = &self.view().now;
        let here = self.lists.iter().find(|list| list.filter == *now);
        here.unwrap_or(&self.lists[0])
    }

    fn item(&self, key: &str) -> Option<&Item> {
        let here = self.list().items.iter();
        let all = here.chain(self.lists.iter().flat_map(|list| &list.items));
        let mut all = all.filter(|item| item.key == key);
        all.next()
    }

    /// Changes an item in every list that has it.
    fn change(&mut self, key: &str, change: impl Fn(&mut Item)) {
        let lists = self.lists.iter_mut().flat_map(|list| &mut list.items);
        lists.filter(|item| item.key == key).for_each(change);
    }

    pub fn is_unread(&self) -> bool {
        self.lists[0].items.iter().any(|item| item.unread)
    }
}

/// The number on the tab. As in Slack, reactions are news without a number.
pub fn count(s: &State) -> u32 {
    let items = s.activity.lists[0].items.iter();
    let items = items.filter(|item| !matches!(item.what, What::Reaction { .. }));
    items.map(|item| item.count(s)).sum()
}

/// The reaction that the rail shows in place of its bell for a moment, as in Slack.
pub fn flash(s: &State) -> Option<&str> {
    s.activity.flash.as_ref().map(|flash| flash.name.as_str())
}

/// Whether the page fills the card in place of the sidebar.
pub fn is_page(s: &State) -> bool {
    s.tab == Tab::Activity && crate::view::is_wide(s)
}

// ---- what Slack sends ----

/// Shows the page. The socket keeps what is loaded up to date.
pub fn visit(s: &mut State) {
    if s.directory.connect.is_new() {
        connect::load_invites(s);
    }
    if s.activity.lists[0].load == Load::Done {
        return reload(s);
    }
    open(s);
}

/// Loads the newest activity. Each new connection does this, for the number on the tab.
pub fn open(s: &mut State) {
    s.ask("activity.views", Vec::new(), |s, result, _| {
        if let Ok(found) = result {
            take_views(s, &found);
        }
    });
    ask(s, Filter::default(), false);
    reload(s);
}

fn take_views(s: &mut State, found: &Value) {
    let views = found["views"].as_array().into_iter().flatten();
    let mut views: Vec<View> = views.filter_map(View::from_json).collect();
    if views.is_empty() {
        return;
    }
    let ui = &mut s.activity;
    if let Some(density) = found["prefs"]["density"].as_str() {
        ui.dense = density == "dense";
    }
    // What the user set in a tab stays.
    for view in &mut views {
        let known = ui.views.iter().find(|known| known.id == view.id);
        if let Some(known) = known.filter(|known| known.saved == view.saved) {
            view.now = known.now.clone();
        }
    }
    if !views.iter().any(|view| view.id == ui.here) {
        ui.here = views[0].id.clone();
    }
    ui.views = views;
}

/// Loads the first page of what the open tab shows. The list without a filter always loads.
fn reload(s: &mut State) {
    let filter = s.activity.view().now.clone();
    if filter != Filter::default() {
        ask(s, filter, false);
    }
}

/// Asks for the first page of a list, or for the one after what is here.
fn ask(s: &mut State, filter: Filter, more: bool) {
    let ui = &mut s.activity;
    let at = match ui.lists.iter().position(|list| list.filter == filter) {
        Some(at) => at,
        None => {
            if ui.lists.len() >= KEPT {
                ui.lists.remove(1);
            }
            ui.lists.push(List {
                filter: filter.clone(),
                ..List::default()
            });
            ui.lists.len() - 1
        }
    };
    let list = &mut ui.lists[at];
    if more && (list.busy || list.next.is_none()) {
        return;
    }
    if more {
        list.busy = true;
    } else if list.load != Load::Done {
        list.load = Load::Now;
    }
    let cursor = list.next.clone().filter(|_| more);
    let params = filter.params(cursor.as_deref(), &hidden(s));
    s.ask("activity.feed", params, move |s, result, _| {
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                if let Some(list) = list_of(s, &filter) {
                    list.busy = false;
                    // A list that is here already is better than an error.
                    if list.items.is_empty() {
                        list.load = Load::Failed(error);
                    }
                }
                return;
            }
        };
        let items = found["items"].as_array().into_iter().flatten();
        let mut items: Vec<Item> = items.filter_map(Item::from_json).collect();
        let next = found["response_metadata"]["next_cursor"].as_str();
        let next = next.filter(|next| !next.is_empty()).map(str::to_owned);
        let missing = know(s, &mut items);
        if missing.is_empty() {
            return land(s, &filter, items, next, more);
        }
        cards::fetch(s, &missing, move |s, found, _| {
            items.iter_mut().for_each(|item| item.fill(&found));
            land(s, &filter, items, next, more);
        });
    });
}

/// Gives the items the messages that are here. Answers which ones are missing.
fn know(s: &State, items: &mut [Item]) -> Vec<(Id, Ts)> {
    let store = s.store();
    let ui = &s.activity;
    let mut missing = Vec::new();
    for item in items {
        let known = |channel: &Id, ts: Ts| {
            let newest = || store.newest(channel).filter(|one| one.ts == ts);
            let recent = || {
                let mut recent = ui.recent.iter();
                let one = recent.find(|(place, one)| place == channel && one.ts == ts)?;
                Some(&one.1)
            };
            let listed = || {
                let mut items = ui.lists.iter().flat_map(|list| &list.items);
                items.find_map(|item| {
                    let on = item.channel == *channel;
                    let message = item.message.as_ref().filter(|_| on && item.ts == ts);
                    message.or(item.root.as_ref().filter(|_| on && item.thread == Some(ts)))
                })
            };
            let here = store.message(channel, ts).or_else(newest);
            here.or_else(recent).or_else(listed).cloned()
        };
        item.message = known(&item.channel, item.ts);
        if item.message.is_none() && item.has_message() {
            missing.push((item.channel.clone(), item.ts));
        }
        if let Some((channel, root)) = item.root_place() {
            item.root = known(&channel, root);
            if item.root.is_none() {
                missing.push((channel, root));
            }
        }
    }
    missing
}

fn list_of<'a>(s: &'a mut State, filter: &Filter) -> Option<&'a mut List> {
    let mut lists = s.activity.lists.iter_mut();
    lists.find(|list| list.filter == *filter)
}

fn land(s: &mut State, filter: &Filter, items: Vec<Item>, next: Option<String>, more: bool) {
    let Some(list) = list_of(s, filter) else {
        return;
    };
    list.load = Load::Done;
    let old = std::mem::replace(&mut list.items, items);
    drop_twins(&mut list.items);
    if more {
        list.busy = false;
        list.next = next;
        let new = std::mem::replace(&mut list.items, old);
        for item in new {
            if !list.items.iter().any(|known| known.key == item.key) {
                list.items.push(item);
            }
        }
        drop_twins(&mut list.items);
        return;
    }
    // The pages after the first one stay, where they still fit under it.
    let last = list.items.last().map(|item| item.at);
    let rest = old
        .into_iter()
        .filter(|item| last.is_some_and(|last| item.at < last));
    let rest: Vec<Item> = if next.is_some() {
        rest.collect()
    } else {
        Vec::new()
    };
    if rest.is_empty() {
        list.next = next;
    }
    list.items.extend(rest);
}

/// Slack also sends the thread, DM or channel of a mention, and shows only the mention.
fn drop_twins(items: &mut Vec<Item>) {
    let mentions = items.iter().filter(|item| item.is_mention());
    let mentions: BTreeSet<Ts> = mentions.map(|item| item.at).collect();
    items.retain(|item| match item.kind.as_str() {
        "thread_v2" => !mentions.contains(&item.at),
        "dm" | "channel" => !mentions.contains(&item.ts),
        _ => true,
    });
}

/// Something arrived. Slack says what belongs on the page, so nothing loads again.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    follow_marks(s, event);
    match event {
        Event::Message { channel, message } => {
            let recent = &mut s.activity.recent;
            if recent.len() >= RECENT {
                recent.pop_front();
            }
            recent.push_back((channel.clone(), message.clone()));
        }
        Event::Changed { channel, message } => {
            let is = |item: &Item, ts| item.channel == *channel && ts == message.ts;
            for item in s.activity.lists.iter_mut().flat_map(|list| &mut list.items) {
                if is(item, item.ts) && item.message.is_some() {
                    item.message = Some(message.clone());
                }
                if item.thread.is_some_and(|root| is(item, root)) && item.root.is_some() {
                    item.root = Some(message.clone());
                }
            }
        }
        Event::Other { kind, value } => match (kind.as_str(), value["subtype"].as_str()) {
            ("activity", Some("activity_updated")) => {
                if let Some(item) = Item::from_json(&value["entry"]) {
                    let known = s
                        .activity
                        .lists
                        .iter()
                        .flat_map(|list| &list.items)
                        .any(|known| known.key == item.key);
                    if let (Some(name), false) = (reaction_name(&item), known) {
                        s.activity.flash = Some(Flash {
                            name: name.to_owned(),
                            until: None,
                        });
                    }
                    arrive(s, item, tx);
                }
            }
            ("activity", Some("activity_deleted")) => {
                let key = value["key"].as_str().unwrap_or_default();
                for list in &mut s.activity.lists {
                    list.items.retain(|item| item.key != key);
                }
            }
            ("activity", Some("activity_invalidated")) => open(s),
            ("activity_views_updated", _) => take_views(s, value),
            _ => {}
        },
        _ => {}
    }
}

/// Puts something new on the lists, with its message.
fn arrive(s: &mut State, item: Item, tx: &mut Tx) {
    if hidden(s).iter().any(|kind| *kind == item.kind) {
        return;
    }
    if item.kind.starts_with("external_") {
        connect::load_invites(s);
    }
    let mut items = [item];
    let missing = know(s, &mut items);
    let [mut item] = items;
    if missing.is_empty() {
        return put(s, item, tx);
    }
    cards::fetch(s, &missing, move |s, found, tx| {
        item.fill(&found);
        put(s, item, tx);
    });
}

/// Shows the newest row, unless the reader is in the list further down. That is so while the
/// window has the focus, and the keyboard is in a row or the last input was in the list.
fn show_newest(tx: &mut Tx) {
    tx.read_scroll_offset(LIST, |s: &mut State, at, tx| {
        let Some(at) = at else { return };
        let last_input = s.activity.touched.is_some_and(|at| at >= s.touched);
        let reads = s.window_focused && (s.activity.reading || s.activity.over && last_input);
        if at.offset[1] > 0.0 && (at.offset[1] < NEAR_TOP || !reads) {
            tx.scroll_to(LIST, 0.0, 0.0);
        }
    });
}

fn put(s: &mut State, item: Item, tx: &mut Tx) {
    show_newest(tx);
    let fits: Vec<bool> = {
        let lists = s.activity.lists.iter();
        lists.map(|list| list.filter.fits(s, &item)).collect()
    };
    for (list, fits) in s.activity.lists.iter_mut().zip(fits) {
        if list.load != Load::Done {
            continue;
        }
        let known = list.items.iter().position(|known| known.key == item.key);
        match known {
            // What the user reads stays under "Unreads" until the next visit.
            Some(at) if list.items[at].at == item.at || !item.unread => {
                list.items[at] = item.clone();
                continue;
            }
            Some(at) => drop(list.items.remove(at)),
            None => {}
        }
        if !fits {
            continue;
        }
        let at = list.items.partition_point(|known| known.at > item.at);
        // Later pages bring the older ones.
        if at < list.items.len() || list.next.is_none() {
            list.items.insert(at, item.clone());
            drop_twins(&mut list.items);
        }
    }
}

/// What the user does not want on the page, by Slack's names.
fn hidden(s: &State) -> Vec<&'static str> {
    let store = s.store();
    let mut out = Vec::new();
    if store.pref_on("activity_dms_opt_out", false) {
        out.extend(["dm", "mpdm"]);
    }
    if !store.pref_on("global_reminders_in_activity", true) {
        out.push("saved_reminder");
    }
    out
}

/// What the user reads in a conversation is also read here.
fn follow_marks(s: &mut State, event: &Event) {
    let read: Box<dyn Fn(&Item) -> bool> = match event {
        Event::Marked {
            channel,
            ts,
            unread: false,
            ..
        } => {
            let (channel, ts) = (channel.clone(), *ts);
            Box::new(move |item| item.channel == channel && item.thread.is_none() && item.ts <= ts)
        }
        Event::ThreadMarked { channel, root, ts } => {
            let (channel, root, ts) = (channel.clone(), *root, *ts);
            Box::new(move |item| {
                item.channel == channel && item.thread == Some(root) && item.ts <= ts
            })
        }
        _ => return,
    };
    let items = s.activity.lists.iter_mut().flat_map(|list| &mut list.items);
    let items = items.filter(|item| !matches!(item.what, What::Reminder));
    for item in items.filter(|item| item.unread && read(item)) {
        item.unread = false;
    }
}

/// Tells if the ages of the open list are out of date.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut moved = false;
    if let Some(flash) = s.activity.flash.as_mut() {
        match flash.until {
            None => {
                flash.until = Some(now + FLASH);
                tx.wake_at(now + FLASH);
                changed = true;
                moved = true;
            }
            Some(until) if now >= until => {
                s.activity.flash = None;
                changed = true;
                moved = true;
            }
            Some(until) => tx.wake_at(until),
        }
    }
    if matches!(s.tab, Tab::Activity | Tab::Dms) && now >= s.activity.counted {
        s.activity.counted = now + 60.0;
        tx.wake_after(std::time::Duration::from_secs(60));
        changed = true;
    }
    if moved {
        tx.animated();
    }
    changed
}

/// The name of the emoji that somebody reacted with, for a reaction item.
fn reaction_name(item: &Item) -> Option<&str> {
    match &item.what {
        What::Reaction { name, .. } => Some(name),
        _ => None,
    }
}

// ---- what the user does ----

/// Shows only the list of the open tab, as another press on the tab does.
pub fn home(s: &mut State, tx: &mut Tx) {
    s.activity.open = None;
    s.later.open = None;
    s.pane = None;
    s.go(Page::Blank, tx);
}

fn show_view(s: &mut State, id: &str, tx: &mut Tx) {
    let ui = &mut s.activity;
    ui.here = id.to_owned();
    ui.picked = None;
    ui.find = None;
    ui.turn += 1;
    tx.scroll_to_instant(LIST, 0.0, 0.0);
    reload(s);
}

fn change_filter(s: &mut State, change: impl FnOnce(&mut Filter)) {
    change(&mut s.activity.view_mut().now);
    s.activity.picked = None;
    s.activity.turn += 1;
    reload(s);
}

fn set_dense(s: &mut State, dense: bool) {
    s.activity.dense = dense;
    let density = if dense { "dense" } else { "compact" };
    let params = vec![("sort", "newest".to_owned()), ("density", density.into())];
    s.ask("activity.prefs.update", params, |_, _, _| {});
}

/// Marks items as read or unread, here and at Slack.
fn mark(s: &mut State, keys: &[String], read: bool) {
    let ui = &mut s.activity;
    let mut sent = Vec::new();
    for key in keys {
        let Some(item) = ui.item(key).filter(|item| item.unread == read) else {
            continue;
        };
        sent.push((item.kind.clone(), item.at.to_string(), key.clone()));
        ui.change(key, |item| item.unread = !read);
    }
    let method = if read {
        "activity.markRead"
    } else {
        "activity.markUnread"
    };
    let params = match sent.as_slice() {
        [] => return,
        [(kind, at, key)] => vec![
            ("type", kind.clone()),
            ("feed_ts", at.clone()),
            ("key", key.clone()),
        ],
        many => {
            let entry = |(kind, at, key): &(String, String, String)| json!({"type": kind, "key": key, "feed_ts": at});
            let entries: Vec<Value> = many.iter().map(entry).collect();
            vec![("entries", Value::Array(entries).to_string())]
        }
    };
    s.ask(method, params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not change this. {error}"), tx);
            reload(s);
        }
    });
}

/// Marks the mentions in a thread that the user read in another place.
pub fn read_thread(s: &mut State, channel: &Id, root: Ts) {
    let items = s.activity.lists.iter().flat_map(|list| &list.items);
    let items = items.filter(|item| item.unread && item.channel == *channel);
    let items = items.filter(|item| item.thread == Some(root));
    let mut keys: Vec<String> = items.map(|item| item.key.clone()).collect();
    keys.sort_unstable();
    keys.dedup();
    if !keys.is_empty() {
        mark(s, &keys, true);
    }
}

/// Takes items off the page, or brings them back.
fn clear(s: &mut State, keys: &[String], cleared: bool) {
    let ui = &mut s.activity;
    let mut sent = Vec::new();
    for key in keys {
        let Some(item) = ui.item(key) else { continue };
        sent.push((item.kind.clone(), item.at.to_string(), key.clone()));
        ui.change(key, |item| item.cleared = cleared);
    }
    let method = if cleared {
        "activity.archive"
    } else {
        "activity.unarchive"
    };
    let params = match sent.as_slice() {
        [] => return,
        [(kind, at, key)] => vec![
            ("type", kind.clone()),
            ("key", key.clone()),
            ("ts", at.clone()),
        ],
        many => {
            let entry = |(kind, at, key): &(String, String, String)| json!({"type": kind, "key": key, "ts": at});
            let entries: Vec<Value> = many.iter().map(entry).collect();
            vec![("entries", Value::Array(entries).to_string())]
        }
    };
    s.ask(method, params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not change this. {error}"), tx);
            open(s);
        }
    });
}

/// Clears one item and offers to take that back.
fn clear_one(s: &mut State, key: &str, tx: &mut Tx) {
    let Some(item) = s.activity.item(key) else {
        return;
    };
    let keys = [key.to_owned()];
    if item.cleared {
        return clear(s, &keys, false);
    }
    clear(s, &keys, true);
    let undo = Rc::new(move |s: &mut State, _: &mut Tx| clear(s, &keys, false));
    let words = "Activity item cleared".to_owned();
    overlay::toast_with(s, words, Some(("Undo", undo)), tx);
}

/// Asks before it clears all that is older than an item.
fn clear_before(s: &mut State, at: Ts) {
    let filter = s.activity.view().now.clone();
    let plain = filter == Filter::default();
    let text = if plain {
        "This will clear all notifications older than this one from your activity feed."
    } else {
        "This will clear all notifications matching your current filters that are older than this one."
    };
    let run = move |s: &mut State, _: &mut Tx| {
        let mut params = vec![("before_ts", at.to_string())];
        if filter != Filter::default() {
            params.push(("filters", filter.json().to_string()));
        }
        s.ask("activity.clearBefore", params, |s, result, tx| {
            if let Err(error) = result {
                s.toast(format!("Could not clear these. {error}"), tx);
            }
            s.activity.lists.iter_mut().for_each(|list| {
                list.items.clear();
                list.next = None;
            });
            open(s);
        });
    };
    overlay::confirm(
        s,
        Confirm {
            title: "Clear all before this?".into(),
            text: text.into(),
            ok: "Clear".into(),
            danger: false,
            run: Rc::new(run),
        },
    );
}

/// The keys of the rows that show.
fn shown(s: &State) -> Vec<String> {
    let items = row::shown(s);
    let list = s.activity.list();
    let key = |at: usize| list.items[at].key.clone();
    items.into_iter().map(key).collect()
}

fn pick(s: &mut State, fits: impl Fn(&Item) -> bool) {
    let mut keys = shown(s);
    keys.retain(|key| s.activity.item(key).is_some_and(&fits));
    s.activity.picked = Some(Picked {
        keys: keys.into_iter().collect(),
        everything: false,
    });
}

fn pick_one(s: &mut State, key: &str) {
    let picked = s.activity.picked.get_or_insert_default();
    picked.everything = false;
    if !picked.keys.remove(key) {
        picked.keys.insert(key.to_owned());
    }
    if picked.keys.is_empty() {
        s.activity.picked = None;
    }
}

/// Marks the picked items as read, and also clears them where `gone` is set.
fn finish_picked(s: &mut State, gone: bool, tx: &mut Tx) {
    let Some(picked) = s.activity.picked.take() else {
        return;
    };
    let keys: Vec<String> = picked.keys.into_iter().collect();
    if picked.everything {
        return finish_everything(s, &keys, gone, tx);
    }
    if gone {
        clear(s, &keys, true);
    } else {
        mark(s, &keys, true);
    }
    let done = if gone { "cleared" } else { "marked as read" };
    s.toast(format!("{} {done}", ui::count(keys.len(), "item")), tx);
}

fn finish_everything(s: &mut State, keys: &[String], gone: bool, tx: &mut Tx) {
    for key in keys {
        s.activity.change(key, |item| {
            item.unread = false;
            item.cleared |= gone;
        });
    }
    let filter = s.activity.view().now.clone();
    let (method, params) = if gone {
        let mut params = Vec::new();
        if filter != Filter::default() {
            params.push(("filters", filter.json().to_string()));
        }
        ("activity.clearAll", params)
    } else {
        // It takes the same words as the list, without the page.
        let mut params = filter.params(None, &hidden(s));
        params.retain(|(key, _)| !matches!(*key, "limit" | "mode"));
        ("activity.markAllRead", params)
    };
    s.ask(method, params, move |s, result, tx| {
        match result {
            Err(error) => s.toast(format!("Could not change these. {error}"), tx),
            Ok(found) if gone => {
                let key = found["undo_key"].as_str().unwrap_or_default().to_owned();
                let undo = Rc::new(move |s: &mut State, _: &mut Tx| {
                    let params = vec![("undo_key", key.clone())];
                    s.ask("activity.clearAll", params, |s, _, _| open(s));
                });
                let words = "All items cleared".to_owned();
                overlay::toast_with(s, words, Some(("Undo", undo)), tx);
            }
            Ok(_) => {}
        }
        open(s);
    });
    if !gone {
        s.toast("All items marked as read".to_owned(), tx);
    }
}

/// Opens what an item is about, beside the list.
fn press(s: &mut State, key: &str, tx: &mut Tx) {
    let Some(item) = s.activity.item(key).cloned() else {
        return;
    };
    s.activity.open = Some(key.to_owned());
    s.activity.opens = is_page(s);
    mark(s, &[key.to_owned()], true);
    if s.activity.opens {
        s.pane = None;
    }
    open_item(s, &item, tx);
    s.activity.opens = false;
}

fn open_item(s: &mut State, item: &Item, tx: &mut Tx) {
    if let What::List(news) = &item.what {
        if s.window_by_keys(Pane::List(news.list.clone()), None, tx) {
            return;
        }
        lists::open_page(s, &news.list, tx);
        return lists::open_item(s, &news.list, &news.record, tx);
    }
    if item.channel.is_empty() {
        return;
    }
    let message = item.message.as_ref();
    let root = item
        .thread
        .or(message.and_then(|message| message.thread_ts));
    let alone = root.filter(|root| *root != item.ts || matches!(item.what, What::Thread { .. }));
    match alone {
        // The thread stands alone beside the list, without its channel.
        Some(root) if s.activity.opens => {
            s.go(Page::Blank, tx);
            s.open_thread(&item.channel, root, tx);
            messages::thread::show(s, &item.channel, root, item.ts, tx);
        }
        Some(root) => s.open_reply(&item.channel, root, item.ts, tx),
        None => s.open_message(&item.channel, item.ts, tx),
    }
}

/// A key while a row has the keyboard.
fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(key) = s.activity.active.clone().or(s.activity.hovered.clone()) else {
        return false;
    };
    if s.overlay.is_some() || event.mods.cmd || event.mods.ctrl {
        return false;
    }
    let letter = match &event.key {
        Key::Text(text) => text.to_lowercase(),
        Key::Escape if s.activity.picked.is_some() => {
            s.activity.picked = None;
            return true;
        }
        _ => return false,
    };
    let some = s.activity.picked.is_some();
    match (letter.as_str(), event.mods.alt) {
        ("u", true) if some => finish_picked(s, false, tx),
        ("c", true) if some => finish_picked(s, true, tx),
        ("x" | " ", false) => pick_one(s, &key),
        ("u", false) if !some => {
            let read = s.activity.item(&key).is_some_and(|item| item.unread);
            mark(s, &[key], read);
        }
        ("c", false) if !some => clear_one(s, &key, tx),
        (letter @ ("a" | "f" | "m" | "s"), false) if !some => {
            return row::run_key(s, &key, letter, tx);
        }
        _ => return false,
    }
    true
}

// ---- views ----

/// The tabs that show under the title, and the lists under them.
pub fn view(s: &State) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .child(head::title(s))
        .child(side(s))
}

/// The title and the tabs over the whole page.
pub fn top(s: &State) -> El {
    head::title(s)
}

/// The list with its filters, which stands under the title at the left.
pub fn side(s: &State) -> El {
    col()
        .key("activity")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .on_key(on_key)
        .child(head::bar(s))
        .children(head::banner(s))
        .child(row::list(s))
}

/// The list that shows while the pointer rests on the tab.
pub fn peek(s: &State) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .child(head::peek_title(s))
        .child(row::list(s))
}

/// For the snapshots: only what apps wrote.
pub fn scene(s: &mut State, tx: &mut Tx) {
    s.open_tab(Tab::Activity, tx);
    change_filter(s, |filter| filter.turn(&[filter::Kind::Apps]));
}

/// What "What to show" in the menu changes.
fn turn_pref(s: &mut State, name: &'static str) {
    let on = s
        .store()
        .pref_on(name, name == "global_reminders_in_activity");
    settings::set(s, name, if on { "false" } else { "true" });
    open(s);
}

//! The To-dos page and the Saved page: messages, files, items of lists and notes that the user
//! keeps, with their reminders. A row opens what it is about beside the list.

mod head;
mod item;
mod note;
mod row;
#[cfg(test)]
mod tests;

use std::rc::Rc;
use std::sync::Arc;

use rune::{El, Tx, col};
use serde_json::{Value, json};
use taut_slack::Ts;
use taut_slack::engine::Event;
use taut_slack::model::{File, Message};

use crate::cards::{self, Load};
use crate::messages;
use crate::overlay::{self, Confirm, Run};
use crate::state::{Page, Pane, State, Tab};
use crate::{files, lists, theme, times};
use item::{Item, Kept, What};

pub use head::saved_page;
pub use note::{pane, stop_writing};

/// Slack's own client asks for this many at a time.
const PAGE: &str = "15";
/// How often the times on the page change, in seconds.
const MINUTE: f64 = 60.0;

const SORT: &str = "later_todo_sort_order";
const SHOWS_OPEN: &str = "later_todo_show_in_progress";
const SHOWS_DONE: &str = "later_todo_show_completed";
/// The preferences that hide late to-dos, those with a later reminder, and those without one.
const HIDES: [&str; 3] = [
    "later_todo_hide_overdue",
    "later_todo_hide_pending",
    "later_todo_hide_no_reminder",
];

#[derive(Default)]
pub struct Ui {
    /// Everything that is loaded, in no order.
    items: Vec<Item>,
    feeds: [Feed; 2],
    counts: Counts,
    /// What the user ticked in the menu with the filters, until the page closes.
    picks: Option<Picks>,
    /// The folded parts: what is in progress, and what is done.
    folded: [bool; 2],
    /// The row that is open beside the list.
    pub open: Option<String>,
    active: Option<String>,
    hovered: Option<String>,
    /// The pointer is over the card of a note.
    on_card: bool,
    note: note::Ui,
    counted: f64,
    /// The items whose change is on its way to Slack, once for each change.
    sent: Vec<String>,
    /// The items that changed while a list was on its way. The list can be older than that.
    news: Vec<String>,
}

/// The two lists that Slack has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Of {
    Todos,
    Saved,
}

/// How much of a list is here.
#[derive(Default)]
struct Feed {
    load: Load,
    next: Option<String>,
    busy: bool,
}

#[derive(Default)]
struct Counts {
    /// To-dos that the filters show.
    open: usize,
    done: usize,
    late: u32,
}

/// The ticks in the menu: in progress, done, late, with a later reminder, without a reminder.
type Picks = [bool; 5];

impl Ui {
    fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|item| item.key() == key)
    }

    fn item_mut(&mut self, key: &str) -> Option<&mut Item> {
        self.items.iter_mut().find(|item| item.key() == key)
    }

    /// Slack told about a change that a list on its way may not have.
    fn note_news(&mut self, item: &Item) {
        if self.feeds.iter().any(|feed| feed.busy) {
            self.news.push(item.key());
        }
    }

    /// Counts an item as another one, until Slack says its own numbers.
    fn recount(&mut self, old: Option<&Item>, new: Option<&Item>) {
        let counts = &mut self.counts;
        for (item, more) in [(old, false), (new, true)] {
            let Some(item) = item else { continue };
            let turn = |count: usize| match more {
                true => count + 1,
                false => count.saturating_sub(1),
            };
            match item.kept {
                Kept::Todo => counts.open = turn(counts.open),
                Kept::Done => counts.done = turn(counts.done),
                Kept::Saved => {}
            }
            if item.is_late() {
                counts.late = turn(counts.late as usize) as u32;
            }
        }
    }

    fn count(&mut self, counts: &Value) {
        let number = |key: &str| counts[key].as_u64();
        if let Some(late) = number("uncompleted_overdue_count") {
            self.counts.late = late as u32;
        }
        if let Some(open) = number("todo_count") {
            self.counts.open = open as usize;
        }
        if let Some(done) = number("completed_count") {
            self.counts.done = done as usize;
        }
    }
}

/// The number on the tab: the to-dos that are late.
pub fn count(s: &State) -> u32 {
    s.later.counts.late
}

#[cfg(test)]
pub fn is_loading(s: &State) -> bool {
    s.later.feeds[Of::Todos as usize].load != Load::Done
}

/// Whether Slack told the page about a message.
#[cfg(test)]
pub fn has(s: &State, channel: &taut_slack::Id, ts: Ts) -> bool {
    let place = Some((channel.clone(), ts));
    s.later.items.iter().any(|item| item.place() == place)
}

// ---- what Slack sends ----

/// Shows the page. The socket keeps what is loaded up to date.
pub fn visit(s: &mut State) {
    if s.later.feeds[Of::Todos as usize].load != Load::Done {
        open(s);
    }
}

/// Loads the first to-dos. Each new connection does this, for the number on the tab.
pub fn open(s: &mut State) {
    ask(s, Of::Todos, false);
    if s.page == Page::Saved {
        ask(s, Of::Saved, false);
    }
}

pub fn open_saved(s: &mut State, tx: &mut Tx) {
    s.go(Page::Saved, tx);
    if s.later.feeds[Of::Saved as usize].load != Load::Done {
        ask(s, Of::Saved, false);
    }
}

/// Asks for the first page of a list, or for the one after what is here.
fn ask(s: &mut State, of: Of, more: bool) {
    let sort = s.store().pref_text(SORT).to_owned();
    let feed = &mut s.later.feeds[of as usize];
    if feed.busy || more && feed.next.is_none() {
        return;
    }
    feed.busy = true;
    if feed.load != Load::Done {
        feed.load = Load::Now;
    }
    let filter = match of {
        Of::Todos => "todo_with_completed",
        Of::Saved => "saved_with_archived",
    };
    let mut params = vec![
        ("limit", PAGE.to_owned()),
        ("filter", filter.into()),
        ("include_tombstones", "true".into()),
    ];
    if let Some(next) = feed.next.clone().filter(|_| more) {
        params.push(("cursor", next));
    }
    let direction = match sort.as_str() {
        "earliest_date_created" => Some("asc"),
        "latest_date_created" => Some("desc"),
        _ => None,
    };
    if let Some(direction) = direction.filter(|_| of == Of::Todos) {
        params.push(("sort_by", "date_created".into()));
        params.push(("sort_direction", direction.into()));
    }
    s.ask("saved.list", params, move |s, result, _| {
        let feed = &mut s.later.feeds[of as usize];
        feed.busy = false;
        let news = if s.later.feeds.iter().any(|feed| feed.busy) {
            s.later.news.clone()
        } else {
            std::mem::take(&mut s.later.news)
        };
        let feed = &mut s.later.feeds[of as usize];
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                if feed.load != Load::Done {
                    feed.load = Load::Failed(error);
                }
                return;
            }
        };
        feed.load = Load::Done;
        let next = found["response_metadata"]["next_cursor"].as_str();
        feed.next = next.filter(|next| !next.is_empty()).map(str::to_owned);
        if news.is_empty() {
            s.later.count(&found["counts"]);
        }
        let is_old = |item: &Item| news.contains(&item.key());
        let items = found["saved_items"].as_array().into_iter().flatten();
        let items = items.filter_map(Item::from_json);
        let items: Vec<Item> = items.filter(|item| !is_old(item)).collect();
        let old = if more {
            Vec::new()
        } else {
            let here =
                |item: &mut Item| !is_old(item) && (item.kept == Kept::Saved) == (of == Of::Saved);
            s.later.items.extract_if(.., here).collect()
        };
        for item in items {
            put(s, item, &old);
        }
        fill(s);
    });
}

/// Puts an item in the place of the one that it is, with what is already known about it.
fn put(s: &mut State, mut item: Item, old: &[Item]) {
    let key = item.key();
    let at = s.later.items.iter().position(|known| known.key() == key);
    let known = at.map(|at| &s.later.items[at]);
    let known = known.or_else(|| old.iter().find(|known| known.key() == key));
    if let Some(known) = known
        && !matches!(item.what, What::Note(_))
    {
        item.what = known.what.clone();
    }
    match at {
        Some(at) => s.later.items[at] = item,
        None => s.later.items.push(item),
    }
}

/// Looks up the messages and files that the rows show, and asks for the missing ones.
fn fill(s: &mut State) {
    let mut missing = Vec::new();
    let mut wanted = Vec::new();
    let mut found = Vec::new();
    for item in s.later.items.iter().filter(|item| !item.gone) {
        match (&item.what, item.place()) {
            (What::Message(None), Some((channel, ts))) => {
                match s.store().message(&channel, ts).cloned() {
                    Some(message) => found.push((item.key(), message)),
                    None => missing.push((channel, ts)),
                }
            }
            (What::File(None), _) => wanted.push(item.id.clone()),
            _ => {}
        }
    }
    for (key, message) in found {
        take(s, &key, message);
    }
    if !missing.is_empty() {
        let asked = missing.clone();
        cards::fetch(s, &missing, move |s, mut found, _| {
            let items = s.later.items.iter_mut();
            for item in items.filter(|item| matches!(item.what, What::Message(None))) {
                // Another answer brings what this one did not ask for.
                let place = item.place().filter(|place| asked.contains(place));
                let Some(place) = place else { continue };
                match found.remove(&place) {
                    Some(message) => item.what = What::Message(Some(message)),
                    None => item.gone = true,
                }
            }
        });
    }
    for id in wanted {
        let params = vec![("file", id.to_string())];
        s.ask("files.info", params, move |s, result, _| {
            let file = result.ok().and_then(|found| {
                let file: File = serde_json::from_value(found["file"].clone()).ok()?;
                Some(Arc::new(file))
            });
            let items = s.later.items.iter_mut();
            for item in items.filter(|item| item.id == id) {
                match &file {
                    Some(file) if !file.is_deleted() => item.what = What::File(Some(file.clone())),
                    _ => item.gone = true,
                }
            }
        });
    }
}

fn take(s: &mut State, key: &str, message: Arc<Message>) {
    if let Some(item) = s.later.item_mut(key) {
        item.what = What::Message(Some(message));
    }
}

/// Something changed at Slack, here or in another client.
pub fn landed(s: &mut State, event: &Event) {
    match event {
        Event::Changed { channel, message } => {
            let ts = message.ts.to_string();
            let items = s.later.items.iter_mut();
            for item in items.filter(|item| item.id == *channel && item.ts == ts) {
                item.what = What::Message(Some(message.clone()));
                item.gone |= message.is_deleted();
            }
        }
        Event::Deleted { channel, ts, .. } => {
            let ts = ts.to_string();
            let items = s.later.items.iter_mut();
            for item in items.filter(|item| item.id == *channel && item.ts == ts) {
                item.gone = true;
            }
        }
        Event::Other { kind, value } => match kind.as_str() {
            "saved_added" | "saved_updated" | "saved_due" => {
                if let Some(item) = Item::from_json(&value["saved"]) {
                    s.later.note_news(&item);
                    // This can be the news of a change before the last one of the user.
                    if s.later.sent.contains(&item.key()) {
                        return;
                    }
                    let old = s.later.item(&item.key()).cloned();
                    if old.is_some() || kind == "saved_added" {
                        s.later.recount(old.as_ref(), Some(&item));
                    }
                    tell_message(s, &item, true);
                    put(s, item, &[]);
                    fill(s);
                }
                s.later.count(&value["counts"]);
            }
            "saved_deleted" => {
                if let Some(item) = Item::from_json(&value["saved"]) {
                    s.later.note_news(&item);
                    tell_message(s, &item, false);
                    let key = item.key();
                    let old = s.later.item(&key).cloned();
                    s.later.recount(old.as_ref(), None);
                    s.later.items.retain(|known| known.key() != key);
                }
                s.later.count(&value["counts"]);
            }
            "saved_clear" | "saved_bulk_updated" => open(s),
            _ => {}
        },
        _ => {}
    }
}

/// The mark over a message agrees with the list.
fn tell_message(s: &mut State, item: &Item, here: bool) {
    let Some((channel, ts)) = item.place() else {
        return;
    };
    let kept = here && item.kept != Kept::Done;
    let due = (kept && item.kept == Kept::Todo).then_some(item.due.max(2));
    s.store_mut()
        .know_saved(&channel, ts, kept, due, item.created);
}

/// Tells if the times on the page are out of date.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    note::tick(s);
    let shows = s.tab == Tab::Later || s.page == Page::Saved;
    if !shows || now < s.later.counted {
        return false;
    }
    s.later.counted = now + MINUTE;
    tx.wake_after(std::time::Duration::from_secs_f64(MINUTE));
    true
}

// ---- the filters ----

/// What the filters of the user show: what is open, what is done, and which reminders.
fn shows(s: &State) -> (bool, bool, [bool; 3]) {
    let store = s.store();
    let hides = HIDES.map(|name| store.pref_on(name, false));
    (
        store.pref_on(SHOWS_OPEN, true),
        store.pref_on(SHOWS_DONE, true),
        hides.map(|hides| !hides),
    )
}

fn picks(s: &State) -> Picks {
    if let Some(picks) = s.later.picks {
        return picks;
    }
    let (open, done, reminders) = shows(s);
    let some = reminders.contains(&false);
    if open && done && !some {
        return Picks::default();
    }
    let [late, later, none] = reminders.map(|shown| some && shown);
    // Without what is done, the reminders alone say what shows.
    [open && (done || !some), done, late, later, none]
}

/// How many filters the user ticked.
fn picked(s: &State) -> usize {
    picks(s).iter().filter(|on| **on).count()
}

fn pick(s: &mut State, picks: Picks) {
    s.later.picks = Some(picks);
    let [open, done, reminders @ ..] = picks;
    let all = !picks.contains(&false);
    let (status, some) = (open || done, reminders.contains(&true));
    let shown = |on: bool| all || on;
    let mut wanted = vec![
        (SHOWS_OPEN, shown(!status || open)),
        (SHOWS_DONE, shown(if status { done } else { !some })),
    ];
    let hidden = HIDES.iter().zip(reminders);
    wanted.extend(hidden.map(|(name, on)| (*name, some && !on)));
    let changed = {
        let store = s.store();
        let usual = |name: &str| !HIDES.contains(&name);
        wanted.retain(|(name, on)| store.pref_on(name, usual(name)) != *on);
        wanted
    };
    if changed.is_empty() {
        return;
    }
    let mut sent = json!({});
    for (name, on) in changed {
        sent[name] = json!(on);
        // One call for all of them follows.
        s.store_mut().set_pref(name, on);
    }
    let params = vec![("prefs", sent.to_string())];
    s.ask("users.prefs.set", params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not change the filter. {error}"), tx);
        }
        ask(s, Of::Todos, false);
    });
}

fn sort_by(s: &mut State, order: &'static str) {
    let cmd = s.store_mut().set_pref(SORT, order);
    s.send(cmd);
    ask(s, Of::Todos, false);
}

/// The items of a part of the page, in their order.
fn part(s: &State, kept: Kept) -> Vec<&Item> {
    let (open, done, reminders) = shows(s);
    let now = times::now();
    let shown = |item: &&Item| match (kept, item.reminds()) {
        _ if item.kept != kept => false,
        (Kept::Saved, _) => true,
        (Kept::Done, _) => done,
        (Kept::Todo, due) => {
            let turn = due.map_or(2, |due| usize::from(due > now));
            open && reminders[turn]
        }
    };
    let mut out: Vec<&Item> = s.later.items.iter().filter(shown).collect();
    let store = s.store();
    let sort = store.pref_text(SORT);
    match kept {
        Kept::Done => out.sort_by_key(|item| -item.completed),
        Kept::Saved => out.sort_by_key(|item| -item.created),
        Kept::Todo => match sort {
            "earliest_date_created" => out.sort_by_key(|item| item.created),
            "latest_date_created" => out.sort_by_key(|item| -item.created),
            _ => out.sort_by_key(|item| match item.reminds() {
                Some(due) => (0, due),
                None => (1, -item.created),
            }),
        },
    }
    out
}

// ---- what the user does ----

/// What happens to an item.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Change {
    Complete,
    Reopen,
    Remind(Option<i64>),
    ToSaved,
    ToTodos,
    Clear,
}

/// Changes an item here at once, and then at Slack.
fn change(s: &mut State, key: &str, change: Change, tx: &mut Tx) {
    let Some(item) = s.later.item_mut(key) else {
        return;
    };
    let old = item.clone();
    let was_saved = item.kept == Kept::Saved;
    let mut params = item.names();
    let mut say = |due: i64, kept: &str| {
        params.push(("date_due", due.to_string()));
        params.push(("todo_state", kept.to_owned()));
    };
    match change {
        Change::Complete => {
            (item.kept, item.due, item.completed) = (Kept::Done, 0, times::now());
            say(0, "completed");
            params.push(("mark", "completed".into()));
        }
        Change::Reopen => {
            (item.kept, item.due, item.completed) = (Kept::Todo, item.created, 0);
            say(item.created, "to_do");
            params.push(("mark", "uncompleted".into()));
        }
        Change::Remind(at) => {
            item.due = at.unwrap_or(item.created);
            params.push(("date_due", item.due.to_string()));
        }
        Change::ToSaved => {
            (item.kept, item.due, item.completed) = (Kept::Saved, 0, 0);
            say(0, "saved");
        }
        Change::ToTodos => {
            (item.kept, item.due) = (Kept::Todo, item.created);
            say(item.created, "to_do");
        }
        Change::Clear => {}
    }
    let item = item.clone();
    let clears = change == Change::Clear;
    s.later.recount(Some(&old), (!clears).then_some(&item));
    // The row moves away from the pointer, and its buttons with it.
    s.later.active = None;
    tell_message(s, &item, !clears);
    if clears {
        s.later.items.retain(|known| known.key() != key);
        if s.pane == Some(Pane::Todo(Some(key.to_owned()))) {
            s.open_pane(None, tx);
        }
    }
    let method = if clears {
        "saved.delete"
    } else {
        "saved.update"
    };
    s.later.sent.push(key.to_owned());
    let sent = key.to_owned();
    s.ask(method, params, move |s, result, tx| {
        let at = s.later.sent.iter().position(|key| *key == sent);
        at.map(|at| s.later.sent.remove(at));
        match result {
            Ok(_) if s.later.sent.contains(&sent) => {}
            Ok(found) => s.later.count(&found["counts"]),
            Err(error) => {
                s.toast(format!("Could not change this. {error}"), tx);
                open(s);
            }
        }
    });
    let todos: (&str, Run) = ("View to-dos", Rc::new(|s, tx| s.open_tab(Tab::Later, tx)));
    let on_page = s.tab == Tab::Later;
    let (words, link) = match change {
        Change::Complete => ("To-do marked complete".to_owned(), Some(todos)),
        Change::Reopen => ("To-do marked incomplete".to_owned(), Some(todos)),
        Change::Remind(None) => return,
        Change::Remind(Some(at)) => {
            let when = times::on(s, at);
            let when = when.strip_prefix("on ").unwrap_or(&when);
            (format!("Reminder set for {when}"), Some(todos))
        }
        Change::ToSaved => {
            let words = "To-do moved to Saved".to_owned();
            let saved: Run = Rc::new(open_saved);
            overlay::toast_with(s, words, Some(("View saved", saved)), tx);
            return;
        }
        Change::ToTodos => ("Moved to to-dos".to_owned(), Some(todos)),
        Change::Clear if was_saved => ("Saved item cleared".to_owned(), None),
        Change::Clear => ("To-do cleared".to_owned(), Some(todos)),
    };
    overlay::toast_with(s, words, link.filter(|_| !on_page), tx);
}

/// Changes many items at Slack, which then says what is left.
fn bulk(
    s: &mut State,
    method: &'static str,
    params: Vec<(&'static str, String)>,
    done: &'static str,
) {
    s.ask(method, params, move |s, result, tx| {
        match result {
            Err(error) => s.toast(format!("Could not change these. {error}"), tx),
            Ok(_) if done.is_empty() => {}
            Ok(_) => s.toast(done.to_owned(), tx),
        }
        s.later.feeds[Of::Saved as usize].load = Load::Never;
        open(s);
    });
}

/// The same after a question.
fn bulk_after(
    s: &mut State,
    [title, text, ok]: [&str; 3],
    danger: bool,
    run: impl Fn(&mut State) + 'static,
) {
    overlay::confirm(
        s,
        Confirm {
            title: title.to_owned(),
            text: text.to_owned(),
            ok: ok.to_owned(),
            danger,
            run: Rc::new(move |s, _| run(s)),
        },
    );
}

/// Opens what an item is about, beside the list or, from the Saved page, in its place.
fn press(s: &mut State, key: &str, tx: &mut Tx) {
    let Some(item) = s.later.item(key).cloned() else {
        return;
    };
    if item.gone {
        return;
    }
    s.later.open = Some(key.to_owned());
    s.activity.opens = s.tab == Tab::Later;
    open_item(s, &item, tx);
    s.activity.opens = false;
}

fn open_item(s: &mut State, item: &Item, tx: &mut Tx) {
    let beside = s.activity.opens;
    match &item.what {
        What::Message(message) => {
            let Some((channel, ts)) = item.place() else {
                return;
            };
            let root = message.as_ref().and_then(|message| message.thread_ts);
            match root.filter(|root| *root != ts) {
                // The thread stands alone beside the list, without its channel.
                Some(root) if beside => {
                    s.pane = None;
                    s.go(Page::Blank, tx);
                    s.open_thread(&channel, root, tx);
                    messages::thread::show(s, &channel, root, ts, tx);
                }
                Some(root) => s.open_reply(&channel, root, ts, tx),
                None => {
                    if beside {
                        s.pane = None;
                    }
                    s.open_message(&channel, ts, tx);
                }
            }
        }
        What::File(Some(file)) => files::show(s, &file.clone(), tx),
        What::File(None) => {}
        What::Record => {
            if beside {
                s.go(Page::Blank, tx);
            }
            lists::open_item(s, &item.id, &item.ts, tx);
        }
        What::Note(_) => {
            if beside {
                s.go(Page::Blank, tx);
            }
            s.open_pane(Some(Pane::Todo(Some(item.key()))), tx);
        }
    }
}

/// What the split card or a window shows of an item.
fn pane_of(item: &Item) -> Option<(Pane, Option<Ts>)> {
    match &item.what {
        What::Message(message) => {
            let (channel, ts) = item.place()?;
            let root = message.as_ref().and_then(|message| message.thread_ts);
            let pane = match root.filter(|root| *root != ts) {
                Some(root) => Pane::Thread { channel, root },
                None => Pane::Channel(channel),
            };
            Some((pane, Some(ts)))
        }
        What::File(Some(file)) if files::is_canvas(file) => {
            Some((Pane::Canvas(file.id.clone()), None))
        }
        What::File(Some(file)) if files::is_list(file) => Some((Pane::List(file.id.clone()), None)),
        _ => None,
    }
}

// ---- views ----

/// The page where the sidebar is, for the simple layout.
pub fn view(s: &State) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .child(head::title(s))
        .child(side(s))
}

/// The title over the whole page.
pub fn top(s: &State) -> El {
    head::title(s)
}

/// The list with its filters, which stands under the title at the left.
pub fn side(s: &State) -> El {
    col()
        .key("todos")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(head::bar(s))
        .child(row::list(s))
}

/// The list that shows while the pointer rests on the tab.
pub fn peek(s: &State) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::raised())
        .child(head::peek_title(s))
        .child(row::cards(s))
}

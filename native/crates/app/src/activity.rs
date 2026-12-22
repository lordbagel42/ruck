//! The Activity tab: mentions, replies in threads and reactions.

use std::sync::Arc;

use rune::{El, Tx, col, row};
use serde_json::Value;
use taut_slack::engine::Event;
use taut_slack::lists::number;
use taut_slack::model::Message;
use taut_slack::{Id, Ts};

use crate::cards::{self, Line, Load};
use crate::icons::Icon;
use crate::messages::body;
use crate::plugin_ui::blur_of;
use crate::state::{Page, State};
use crate::{lists, sidebar, times, ui};

#[derive(Default)]
pub struct Ui {
    load: Load,
    items: Vec<Item>,
    show: Show,
    unread_only: bool,
    open: Option<String>,
    /// When to ask again, after something happened that belongs on the list.
    ask_at: Option<f64>,
}

struct Item {
    key: String,
    /// Slack's name for what happened.
    kind: String,
    /// When it happened, which is later than the message for a reaction.
    at: Ts,
    what: What,
    channel: Id,
    ts: Ts,
    thread: Option<Ts>,
    unread: bool,
    message: Option<Arc<Message>>,
}

enum What {
    Mention,
    Everyone,
    Thread {
        unread: u64,
    },
    Reaction {
        user: Id,
        name: String,
    },
    /// Something about an item of a list.
    List(ListNews),
    Other,
}

struct ListNews {
    list: Id,
    record: String,
    /// The field that changed.
    column: String,
    user: Option<Id>,
    /// The day of a reminder.
    due: Option<i64>,
}

impl ListNews {
    /// Slack gives each kind of news its own name for the same facts.
    fn from_json(item: &Value) -> Option<Self> {
        let facts = item.as_object()?.values();
        let mut facts = facts.filter(|facts| facts["list_id"].is_string());
        let facts = facts.next()?;
        let string = |key: &str| facts[key].as_str().unwrap_or_default().to_owned();
        let who = ["assigned_by", "mentioned_by", "edited_by"];
        let mut who = who.iter().filter_map(|key| facts[*key].as_str());
        let due = &facts["due_date"];
        Some(Self {
            list: Id::new(&string("list_id")),
            record: string("row_id"),
            column: string("column_id"),
            user: who.next().map(Id::new),
            due: due
                .as_str()
                .and_then(number)
                .or(due.as_i64().map(times::day_of)),
        })
    }
}

/// When a reminder's day is, as Slack says it.
fn due_words(days: i64) -> String {
    match days {
        ..=-2 => format!("This item is overdue by {} days.", -days),
        -1 => "This item is overdue by 1 day.".into(),
        0 => "This item is due today.".into(),
        1 => "This item is due tomorrow.".into(),
        2.. => format!("This item is due in {days} days."),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Show {
    #[default]
    All,
    Mentions,
    Threads,
    Reactions,
}

/// Slack needs a moment to put news on the list, and news often comes in groups.
const PAUSE: f64 = 2.0;

const TYPES: &str = "thread_v2,message_reaction,at_user,at_user_group,at_channel,at_everyone,keyword,\
     list_record_assigned,list_user_mentioned,list_record_edited,list_todo_notification";

impl Item {
    fn from_json(value: &Value) -> Option<Self> {
        let item = &value["item"];
        let entry = &item["bundle_info"]["payload"]["thread_entry"];
        let ts = |value: &Value| Ts::parse(value.as_str()?);
        let kind = item["type"].as_str()?;
        let what = match kind {
            "at_user" | "at_user_group" | "keyword" => What::Mention,
            "at_channel" | "at_everyone" => What::Everyone,
            "thread_v2" | "thread_reply" => What::Thread {
                unread: entry["unread_msg_count"].as_u64().unwrap_or(0),
            },
            "message_reaction" => What::Reaction {
                user: Id::new(item["reaction"]["user"].as_str()?),
                name: item["reaction"]["name"].as_str()?.to_owned(),
            },
            kind if kind.starts_with("list_") => What::List(ListNews::from_json(item)?),
            _ => What::Other,
        };
        let message = &item["message"];
        let at = ts(&value["feed_ts"])?;
        let (channel, place) = match &what {
            What::List(news) => (news.record.clone(), at),
            _ => {
                let channel = message["channel"].as_str();
                let channel = channel.or(entry["channel_id"].as_str())?;
                let place = ts(&message["ts"]).or_else(|| ts(&entry["latest_ts"]))?;
                (channel.to_owned(), place)
            }
        };
        Some(Self {
            key: value["key"]
                .as_str()
                .map_or_else(|| format!("{kind}-{channel}-{at}"), str::to_owned),
            kind: kind.to_owned(),
            at,
            what,
            channel: Id::new(&channel),
            ts: place,
            thread: ts(&message["thread_ts"]).or_else(|| ts(&entry["thread_ts"])),
            unread: value["is_unread"] == true,
            message: None,
        })
    }

    fn shows(&self, show: Show) -> bool {
        match show {
            Show::All => true,
            Show::Mentions => matches!(self.what, What::Mention | What::Everyone),
            Show::Threads => matches!(self.what, What::Thread { .. }),
            Show::Reactions => matches!(self.what, What::Reaction { .. }),
        }
    }
}

impl Ui {
    /// How many new things name the user, and how many threads have replies.
    pub fn count(&self, threads: bool) -> u32 {
        let counts =
            |item: &&Item| item.unread && (threads || !matches!(item.what, What::Thread { .. }));
        self.items.iter().filter(counts).count() as u32
    }

    pub fn is_unread(&self) -> bool {
        self.items.iter().any(|item| item.unread)
    }
}

/// Loads the newest activity. The start of the app calls this too, for the dot on the tab.
pub fn open(s: &mut State) {
    if s.activity.load != Load::Done {
        s.activity.load = Load::Now;
    }
    let params = vec![
        ("types", TYPES.to_owned()),
        ("mode", "chrono_reads_and_unreads".into()),
        ("limit", "50".into()),
    ];
    s.ask("activity.feed", params, |s, result, _| {
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                // A list that is here already is better than an error.
                if s.activity.items.is_empty() {
                    s.activity.load = Load::Failed(error);
                }
                return;
            }
        };
        let items = found["items"].as_array().into_iter().flatten();
        let mut items: Vec<Item> = items.filter_map(Item::from_json).collect();
        for item in &mut items {
            item.message = s.store().message(&item.channel, item.ts).cloned();
        }
        let missing: Vec<(Id, Ts)> = items
            .iter()
            .filter(|item| item.message.is_none() && !matches!(item.what, What::List(_)))
            .map(|item| (item.channel.clone(), item.ts))
            .collect();
        s.activity.items = items;
        if missing.is_empty() {
            s.activity.load = Load::Done;
            return;
        }
        cards::fetch(s, &missing, |s, found, _| {
            for item in &mut s.activity.items {
                if item.message.is_none() {
                    let place = (item.channel.clone(), item.ts);
                    item.message = found.get(&place).cloned();
                }
            }
            s.activity.load = Load::Done;
        });
    });
}

/// Something arrived. A mention, a reply or a reaction belongs on the list, and Slack knows how.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    let store = s.store();
    let news = match event {
        Event::Message { channel, message } => {
            let replied = message.thread_ts.filter(|_| message.is_reply());
            let followed = replied
                .and_then(|root| store.message(channel, root))
                .is_some_and(|root| root.subscribed);
            message.user.as_ref() != Some(&store.me)
                && (followed || store.mentions_me(channel, message))
        }
        Event::Reaction {
            channel, ts, user, ..
        } => {
            let mine = |message: &Arc<Message>| message.user.as_ref() == Some(&store.me);
            *user != store.me && store.message(channel, *ts).is_some_and(mine)
        }
        // Somebody may have given an item to the user.
        Event::Other { kind, value } => {
            let changed = matches!(kind.as_str(), "list_cells_updated" | "list_record_created");
            changed && value.to_string().contains(&*store.me)
        }
        _ => false,
    };
    drop(store);
    if news && s.activity.ask_at.is_none() {
        s.activity.ask_at = Some(tx.clock() + PAUSE);
        tx.wake_at(tx.clock() + PAUSE);
    }
}

pub fn tick(s: &mut State, now: f64) {
    if s.activity.ask_at.is_some_and(|at| now >= at) {
        s.activity.ask_at = None;
        open(s);
    }
}

fn read(s: &mut State, key: &str) {
    if let Some(item) = s.activity.items.iter_mut().find(|item| item.key == key)
        && item.unread
    {
        item.unread = false;
        let params = vec![
            ("type", item.kind.clone()),
            ("feed_ts", item.at.to_string()),
            ("key", item.key.clone()),
        ];
        s.ask("activity.markRead", params, |_, _, _| {});
    }
}

fn read_all(s: &mut State, _: &mut Tx) {
    for item in &mut s.activity.items {
        item.unread = false;
    }
    let params = vec![("types", TYPES.to_owned())];
    s.ask("activity.markAllRead", params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not mark all as read. {error}"), tx);
        }
    });
}

pub fn view(s: &State) -> El {
    let ui = &s.activity;
    let header = row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(10.0)
        .gap(8.0)
        .center_y()
        .child(sidebar::title(s, "Activity"))
        .child(rune::spacer())
        .child(
            ui::switch(s, "activity-unreads", "Unreads", ui.unread_only)
                .on_press(|s: &mut State| s.activity.unread_only = !s.activity.unread_only),
        )
        .child(
            sidebar::tool(s, "activity-read", "Mark all as read", Icon::CheckBox)
                .on_press(read_all),
        );
    let tab = |key: &'static str, label: &str, show: Show| {
        cards::tab(s, key, label, ui.show == show)
            .on_press(move |s: &mut State| s.activity.show = show)
    };
    let tabs = cards::tabs(
        s,
        [
            tab("activity-all", "All", Show::All),
            tab("activity-mentions", "Mentions", Show::Mentions),
            tab("activity-threads", "Threads", Show::Threads),
            tab("activity-reactions", "Reactions", Show::Reactions),
        ],
    );
    let shown: Vec<&Item> = ui
        .items
        .iter()
        .filter(|item| item.shows(ui.show) && (item.unread || !ui.unread_only))
        .collect();
    let page = col().w_full().h_full().min_h(0.0).child(header).child(tabs);
    if shown.is_empty() || ui.load != Load::Done {
        let (title, detail) = if ui.unread_only {
            ("You are all caught up", "New activity shows here.")
        } else {
            (
                "Nothing here yet",
                "Mentions, replies in threads and reactions to your messages show here.",
            )
        };
        return page.child(cards::notice(s, &ui.load, Icon::Bell, title, detail));
    }
    page.child(
        ui::scroller("activity-list")
            .grow(1.0)
            .children(shown.into_iter().map(|item| line(s, item))),
    )
}

fn line(s: &State, item: &Item) -> El {
    let place = cards::place(s, &item.channel);
    let message = item.message.as_deref();
    let icon = |icon: Icon| icon.el(14.0, s.prefs.chrome().text);
    let mut user = message.and_then(|message| message.user.clone());
    let mut name = message.map_or_else(|| "…".to_owned(), |message| ui::author(s, message));
    let mut text = message.map_or_else(
        || "This message is not available".to_owned(),
        |message| cards::words(s, message),
    );
    let mut mark = None;
    let head = match &item.what {
        What::Mention => vec![
            icon(Icon::Mention),
            cards::quiet(s, format!("Mention in {place}")),
        ],
        What::Everyone => vec![
            icon(Icon::Megaphone),
            cards::quiet(s, format!("Notified everyone in {place}")),
        ],
        What::Thread { unread } => {
            let mut head = vec![
                icon(Icon::Thread),
                cards::quiet(s, format!("Thread in {place}")),
            ];
            if *unread > 1 {
                head.push(cards::quiet(s, format!("{unread} new replies")));
            }
            head
        }
        What::Reaction {
            user: who,
            name: emoji,
        } => {
            mark = Some(body::emoji(s, emoji, 14.0));
            text = format!("Reacted to “{text}”");
            name = s.user_name(who).to_string();
            user = Some(who.clone());
            vec![
                icon(Icon::Smile),
                cards::quiet(s, format!("Reaction in {place}")),
            ]
        }
        What::List(news) => {
            let (item_name, value) = lists::peek(s, &news.list, &news.record, &news.column);
            let of = if item_name.is_empty() {
                "a list item".to_owned()
            } else {
                item_name
            };
            text = value;
            match &news.user {
                Some(who) => {
                    name = s.user_name(who).to_string();
                    user = Some(who.clone());
                }
                None => name = lists::title(s, &news.list),
            }
            let (icon_of, head) = match item.kind.as_str() {
                "list_record_assigned" => (Icon::Person, format!("Assignment in {of}")),
                "list_user_mentioned" => (Icon::Mention, format!("Mention in {of}")),
                "list_todo_notification" => {
                    if let Some(due) = news.due {
                        text = due_words(due - times::day_of(times::now()));
                    }
                    (Icon::Clock, format!("Reminder in {of}"))
                }
                _ => (Icon::CheckList, format!("Update in {of}")),
            };
            vec![icon(icon_of), cards::quiet(s, head)]
        }
        What::Other => vec![icon(Icon::Bell), cards::quiet(s, place)],
    };
    let about = match &item.what {
        What::List(news) => Some((news.list.clone(), news.record.clone())),
        _ => None,
    };
    let here = matches!(&s.page, Page::Channel(open) if *open == item.channel);
    let key = item.key.clone();
    let (channel, ts, thread) = (item.channel.clone(), item.ts, item.thread);
    Line {
        key: format!("activity-{}", item.key),
        head,
        user: user.as_ref(),
        mark,
        name,
        text,
        when: item.at,
        unread: item.unread,
        selected: here && s.activity.open.as_ref() == Some(&item.key),
        blur: blur_of(s, &item.channel),
    }
    .view(s)
    .on_press(move |s: &mut State, tx: &mut Tx| {
        s.activity.open = Some(key.clone());
        read(s, &key);
        if let Some((list, record)) = &about {
            lists::open_page(s, list, tx);
            return lists::open_item(s, list, record, tx);
        }
        match thread.filter(|root| *root != ts) {
            Some(root) => s.open_reply(&channel, root, ts, tx),
            None => s.open_message(&channel, ts, tx),
        }
    })
}

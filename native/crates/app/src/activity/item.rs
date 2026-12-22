//! One thing that happened to the user, and what a row says about it.

use std::sync::Arc;

use serde_json::Value;
use taut_slack::body::{Block, Inline, Style};
use taut_slack::lists::number;
use taut_slack::model::Message;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::messages::body;
use crate::state::State;
use crate::{lists, times, ui};

#[derive(Clone)]
pub struct Item {
    pub key: String,
    /// Slack's name for what happened.
    pub kind: String,
    /// When it happened, which is later than the message for a reaction.
    pub at: Ts,
    pub what: What,
    /// The conversation. Empty for what happened elsewhere, such as in a list.
    pub channel: Id,
    pub ts: Ts,
    pub thread: Option<Ts>,
    pub unread: bool,
    pub cleared: bool,
    /// An app did it.
    pub by_app: bool,
    pub message: Option<Arc<Message>>,
    /// The first message of a thread.
    pub root: Option<Arc<Message>>,
}

#[derive(Clone)]
pub enum What {
    Mention,
    Thread {
        unread: u64,
    },
    Reaction {
        user: Id,
        name: String,
    },
    /// Somebody added the user to a conversation.
    Added,
    /// An app wrote to the user.
    App {
        unread: u64,
    },
    Direct,
    /// A message in a channel of which the user wants to know everything.
    Post,
    Reminder,
    /// Something about an item of a list.
    List(ListNews),
    Other,
}

#[derive(Clone)]
pub struct ListNews {
    pub list: Id,
    pub record: String,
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

/// Who a row is about.
pub struct Who {
    pub user: Option<Id>,
    pub name: String,
    /// How many other people did the same.
    pub others: usize,
    pub app: bool,
}

/// Where it happened, for the last line of a row.
pub enum Place {
    /// What happened there, and the channel.
    Channel(&'static str, Id, &'static str),
    /// Such as "Direct message".
    Words(String),
    /// The same after quiet words.
    In(&'static str, String),
}

impl Item {
    pub fn from_json(value: &Value) -> Option<Self> {
        let item = &value["item"];
        let bundle = &item["bundle_info"];
        let payload = &bundle["payload"];
        let thread = &payload["thread_entry"];
        let ts = |value: &Value| Ts::parse(value.as_str()?);
        let kind = item["type"].as_str()?;
        let at = ts(&value["feed_ts"])?;
        let empty = Value::Null;
        let mut message = &empty;
        let what = match kind {
            "at_user" | "at_user_group" | "keyword" | "at_channel" | "at_everyone" => {
                message = &item["message"];
                What::Mention
            }
            "thread_v2" | "thread_reply" => What::Thread {
                unread: thread["unread_msg_count"].as_u64().unwrap_or(0),
            },
            "message_reaction" => {
                message = &item["message"];
                What::Reaction {
                    user: Id::new(item["reaction"]["user"].as_str()?),
                    name: item["reaction"]["name"].as_str()?.to_owned(),
                }
            }
            "internal_channel_invite" => {
                message = &item["message"];
                What::Added
            }
            "bot_dm_bundle" => {
                message = &payload["message"];
                What::App {
                    unread: bundle["unread_count"].as_u64().unwrap_or(0),
                }
            }
            "dm" | "mpdm" => {
                message = &payload["dm_entry"]["latest_message"];
                What::Direct
            }
            "channel" => {
                message = &payload["channel_entry"]["latest_message"];
                What::Post
            }
            "saved_reminder" => What::Reminder,
            kind if kind.starts_with("list_") => What::List(ListNews::from_json(item)?),
            _ => What::Other,
        };
        let text = |value: &Value| value.as_str().map(str::to_owned);
        let (channel, place, root) = match kind {
            "thread_v2" | "thread_reply" => {
                let first = ts(&thread["min_unread_ts"]);
                let place = first.or_else(|| ts(&thread["latest_ts"]))?;
                let channel = text(&thread["channel_id"])?;
                (channel, place, ts(&thread["thread_ts"]))
            }
            "saved_reminder" => {
                let about = &item["saved_reminder_payload"];
                let on_message = about["item_type"] == "message";
                let channel = text(&about["item_id"]).filter(|_| on_message);
                let place = ts(&about["item_id_2"]).unwrap_or(at);
                (channel.unwrap_or_default(), place, None)
            }
            // The facts of these are not in a message.
            "quietly_added_to_channel"
            | "unjoined_channel_mention"
            | "code_review_requested"
            | "team_joiner_invite"
            | "prejoin_dm_welcome_party_alert" => {
                let facts = item.as_object()?.values();
                let mut facts = facts.filter(|facts| facts["channel_id"].is_string());
                let facts = facts.next()?;
                let place = ts(&facts["message_ts"]).unwrap_or(at);
                (text(&facts["channel_id"])?, place, None)
            }
            _ if matches!(what, What::List(_)) => (String::new(), at, None),
            _ => {
                let channel = text(&message["channel"])?;
                let place = ts(&message["ts"]).unwrap_or(at);
                (channel, place, ts(&message["thread_ts"]))
            }
        };
        let what = match kind {
            "quietly_added_to_channel" => What::Added,
            "unjoined_channel_mention" | "code_review_requested" => What::Mention,
            _ => what,
        };
        let key = text(&value["key"]);
        Some(Self {
            key: key.unwrap_or_else(|| format!("{kind}-{channel}-{at}")),
            kind: kind.to_owned(),
            at,
            what,
            channel: Id::new(&channel),
            ts: place,
            thread: root,
            unread: value["is_unread"] == true,
            cleared: value["is_archived"] == true,
            by_app: value["is_bot"] == true || kind == "bot_dm_bundle",
            message: None,
            root: None,
        })
    }

    /// The first message of the thread that it is about.
    pub fn root_place(&self) -> Option<(Id, Ts)> {
        let thread = matches!(self.what, What::Thread { .. });
        let root = self.thread.filter(|_| thread)?;
        Some((self.channel.clone(), root))
    }

    /// Takes the messages that were missing.
    pub fn fill(&mut self, found: &crate::cards::Found) {
        if self.message.is_none() {
            let place = (self.channel.clone(), self.ts);
            self.message = found.get(&place).cloned();
        }
        if self.root.is_none() {
            self.root = self.root_place().and_then(|at| found.get(&at).cloned());
        }
    }

    /// Whether it is about a message that Slack has.
    pub fn has_message(&self) -> bool {
        !self.channel.is_empty() && !matches!(self.kind.as_str(), "quietly_added_to_channel")
    }

    /// The number in the mark of an unread row.
    pub fn count(&self, s: &State) -> u32 {
        if !self.unread {
            return 0;
        }
        let known = match &self.what {
            What::Thread { unread } | What::App { unread } => *unread as u32,
            What::Direct => {
                let store = s.store();
                store.channel(&self.channel).map_or(1, |one| one.mentions)
            }
            _ => 1,
        };
        known.max(1)
    }

    pub fn who(&self, s: &State) -> Who {
        let message = self.message.as_deref();
        let me = s.store().me.clone();
        let mut who = Who {
            user: message.and_then(|message| message.user.clone()),
            name: message.map_or_else(|| "…".to_owned(), |message| ui::author(s, message)),
            others: 0,
            app: false,
        };
        let one = |id: &Id| Who {
            user: Some(id.clone()),
            name: s.user_name(id).to_string(),
            others: 0,
            app: false,
        };
        match &self.what {
            What::Reminder => who.name = "Reminder".into(),
            What::Reaction { user, .. } => {
                who = one(user);
                let marks = message.map_or(&[][..], |message| &message.reactions);
                let mut all: Vec<&Id> = marks.iter().flat_map(|mark| &mark.users).collect();
                all.sort_unstable();
                all.dedup();
                who.others = all.iter().filter(|id| **id != user).count();
            }
            What::Thread { .. } => {
                let people = self.root.iter().flat_map(|root| &root.reply_users);
                let others = people.filter(|id| **id != me && Some(*id) != who.user.as_ref());
                who.others = others.count();
            }
            What::Direct | What::App { .. } => {
                let user = s
                    .store()
                    .channel(&self.channel)
                    .and_then(|c| c.user.clone());
                if let Some(user) = user {
                    who = one(&user);
                }
                who.app = matches!(self.what, What::App { .. });
            }
            What::Added => {
                if let Some(user) = message.and_then(|message| message.inviter.clone()) {
                    who = one(&user);
                }
            }
            What::List(news) => {
                who = match &news.user {
                    Some(user) => one(user),
                    None => Who {
                        user: None,
                        name: lists::title(s, &news.list),
                        others: 0,
                        app: false,
                    },
                };
            }
            _ => {}
        }
        if let Some(message) = message.filter(|_| matches!(self.what, What::Mention | What::Post)) {
            who.app |= message.bot_id.is_some();
        }
        who
    }

    pub fn icon(&self) -> Icon {
        match &self.what {
            What::Mention | What::Other => Icon::Mention,
            What::Thread { .. } => Icon::Thread,
            What::Reaction { .. } => Icon::Smile,
            What::Added => Icon::Send,
            What::App { .. } => Icon::Apps,
            What::Direct => Icon::Dms,
            What::Post => Icon::Hash,
            What::Reminder => Icon::Reminder,
            What::List(_) => match self.kind.as_str() {
                "list_todo_notification" => Icon::Reminder,
                "list_record_edited" => Icon::CheckList,
                _ => Icon::Mention,
            },
        }
    }

    pub fn place(&self, s: &State) -> Place {
        let id = self.channel.clone();
        let direct = s.store().channel(&id).is_some_and(|one| one.is_dm());
        let replied = self.thread.is_some_and(|root| root != self.ts);
        let after = if replied { "thread" } else { "" };
        let with = |s: &State, user: &str| {
            let store = s.store();
            let channel = store.channel(&id);
            channel.is_some_and(|one| one.user.as_deref() == Some(user))
        };
        match &self.what {
            What::App { .. } => Place::Words("App".into()),
            What::Added => Place::Words("Invitation".into()),
            What::List(news) => {
                let (item, _) = lists::peek(s, &news.list, &news.record, &news.column);
                let words = match self.kind.as_str() {
                    "list_todo_notification" => "Reminder from",
                    "list_record_edited" => "Update in",
                    "list_record_assigned" => "Assignment in",
                    _ => "Mention in",
                };
                Place::In(words, or(item, "a list"))
            }
            What::Reminder if id.is_empty() => Place::Words("Reminder".into()),
            _ if direct => {
                let one = s.store().channel(&id).is_some_and(|one| one.user.is_some());
                let words = match self.what {
                    What::Reminder => {
                        let name = s.channel_name(&id).to_string();
                        return Place::In("Reminder from", name);
                    }
                    What::Thread { .. } => return Place::Words("Thread in direct message".into()),
                    _ if with(s, "USLACKBOT") => "Slackbot".into(),
                    _ if one => "Direct message".into(),
                    _ => s.channel_name(&id).to_string(),
                };
                Place::Words(words)
            }
            What::Mention => Place::Channel("Mention in", id, after),
            What::Thread { .. } => Place::Channel("Thread in", id, ""),
            What::Reminder => Place::Channel("Reminder from", id, ""),
            _ => Place::Channel("", id, ""),
        }
    }

    /// What a row says, in parts that [`body::run`] draws. `lines` is how many it has room for.
    pub fn words(&self, s: &State, lines: usize) -> Vec<Inline> {
        let plain = |words: String| Inline::Text(words, Style::default());
        let bold = |words: &str| Inline::Text(words.to_owned(), Style::BOLD);
        let message = self.message.as_deref();
        let lead = match &self.what {
            What::Reaction { name, .. } => {
                vec![bold("Reacted "), Inline::Emoji(name.clone()), bold(" to: ")]
            }
            What::Direct if message.is_some_and(|m| m.user.as_ref() == Some(&s.store().me)) => {
                vec![plain("You: ".into())]
            }
            What::Added => {
                let channel = Inline::Channel {
                    id: self.channel.clone(),
                    name: None,
                    style: Style::default(),
                };
                return vec![plain("Added you to ".into()), channel];
            }
            What::List(news) => {
                let (_, value) = lists::peek(s, &news.list, &news.record, &news.column);
                let due = news.due.filter(|_| self.kind == "list_todo_notification");
                let days = due.map(|due| due_words(due - times::day_of(times::now())));
                return vec![plain(days.unwrap_or(value))];
            }
            _ => Vec::new(),
        };
        let Some(message) = message else {
            let gone = self
                .has_message()
                .then_some("This message is not available");
            return vec![plain(gone.unwrap_or_default().to_owned())];
        };
        let mut out = lead;
        if message.body.is_empty() {
            out.push(plain(crate::cards::words(s, message)));
        } else {
            out.extend(first_lines(s, message, lines));
        }
        out
    }
}

fn or(words: String, other: &str) -> String {
    if words.is_empty() {
        other.to_owned()
    } else {
        words
    }
}

/// The first lines of a message, with a mark where more follows.
fn first_lines(s: &State, message: &Message, lines: usize) -> Vec<Inline> {
    let plain = |words: &str| Inline::Text(words.to_owned(), Style::default());
    let mut left = lines;
    let mut out: Vec<Inline> = Vec::new();
    for block in &message.body {
        let words;
        let items = match block {
            Block::Text(items) | Block::Quote(items) => items.as_slice(),
            other => {
                words = [plain(&body::plain(s, &vec![other.clone()]))];
                &words
            }
        };
        if !out.is_empty() && !items.is_empty() {
            left -= 1;
            if left == 0 {
                out.push(plain("…"));
                return out;
            }
            out.push(plain("\n"));
        }
        for item in items {
            let Inline::Text(text, style) = item else {
                out.push(item.clone());
                continue;
            };
            let mut parts = text.split('\n');
            let first = parts.next().unwrap_or_default();
            out.push(Inline::Text(first.to_owned(), *style));
            for part in parts {
                left -= 1;
                if left == 0 {
                    out.push(plain("…"));
                    return out;
                }
                out.push(Inline::Text(format!("\n{part}"), *style));
            }
        }
    }
    out
}

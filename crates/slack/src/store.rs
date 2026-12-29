//! What the UI knows about the workspace. It lives on the UI thread and only [`Store::apply`] and
//! the user-action methods change it. Plugins never write here.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, VecDeque, hash_map};
use std::sync::Arc;
use std::sync::atomic::{self, AtomicU64};
use std::time::{Duration, Instant};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::body::{Body, Inline};
use crate::client::Error;
use crate::emoji;
use crate::engine::{ChannelNews, Cmd, Event, Outgoing, PAGE, Part, REPLIES, Todo};
use crate::huddles::Huddle;
use crate::id::{Id, Ts};
use crate::model::{
    AppAction, Attachment, Boot, Channel, ChannelKind, ChannelPrefs, Command, CustomEmoji,
    Delivery, Draft, File, Message, Prefs, Reaction, SearchHit, Section, Team, ThreadPreview,
    ThreadsState, Unsaid, User, Usergroup,
};
use crate::trace;
use crate::unread_threads::{UnreadThread, UnreadThreads};

/// How many conversations stay in memory after the user leaves them. The others load again.
const MAX_TIMELINES: usize = 100;
/// How many messages a conversation keeps after the user leaves it.
const MAX_IDLE_MESSAGES: usize = 200;
/// An open conversation keeps this many while it only follows the newest one.
const MAX_FOLLOWED_MESSAGES: usize = 1_000;
/// A thread that is open loads this many replies without a scroll. They take 5 requests, and Slack
/// asks for a pause after about 15.
const FULL_THREAD: usize = 1_000;
/// Gives each store its own range of versions.
static STORES: AtomicU64 = AtomicU64::new(1);
/// The filter of the sidebar where each section has its own.
const CUSTOM: &str = "hide_read_channels_unless_starred";
const TYPING_LASTS: Duration = Duration::from_secs(6);

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Load {
    #[default]
    Empty,
    Loading,
    Ready,
    Failed(Error),
}

/// The loaded messages of one conversation or thread, oldest first.
#[derive(Clone, Debug, Default)]
pub struct Timeline {
    pub messages: Vec<Arc<Message>>,
    pub load: Load,
    pub has_more: bool,
    pub loading_older: bool,
    pub loading_newer: bool,
    /// Why the next page did not load. It loads again when the user asks or the socket opens.
    pub page_error: Option<Error>,
    /// Ruck asked for a page before it connected again, so a failure says nothing about now.
    asked_before: bool,
    /// The messages do not reach the newest one, because the user jumped back.
    pub detached: bool,
    /// Events may have been missed since the messages were loaded.
    pub stale: bool,
    /// Grows on every change.
    pub version: u64,
    /// The newest page is on its way.
    asking: bool,
    /// The part of a thread that was asked for last. Answers to earlier questions do not count.
    part: Option<Part>,
    /// What that page may not have, because it came after the request: new messages, and the
    /// user's own ones while the list does not reach the newest message.
    late: Vec<Arc<Message>>,
    /// The time of the newest message that the user sent from here.
    pub own: Option<Ts>,
    used: u64,
}

impl Timeline {
    fn position(&self, ts: Ts) -> Result<usize, usize> {
        // Nearly every lookup is for a recent message.
        match self.messages.last() {
            Some(last) if last.ts < ts => Err(self.messages.len()),
            _ => self
                .messages
                .binary_search_by_key(&ts, |message| message.ts),
        }
    }

    pub fn get(&self, ts: Ts) -> Option<&Arc<Message>> {
        self.position(ts).ok().map(|at| &self.messages[at])
    }

    pub fn index_of(&self, ts: Ts) -> Option<usize> {
        self.position(ts).ok()
    }

    fn put(&mut self, message: Arc<Message>) {
        match self.position(message.ts) {
            Ok(at) => self.messages[at] = message,
            Err(at) => self.messages.insert(at, message),
        }
        self.version += 1;
    }

    /// The newest page is asked for now.
    fn ask(&mut self) {
        self.asking = true;
        self.late
            .retain(|message| message.delivery != Delivery::Sent);
    }

    fn remove(&mut self, ts: Ts) -> bool {
        self.late.retain(|message| message.ts != ts);
        let Ok(at) = self.position(ts) else {
            return false;
        };
        self.messages.remove(at);
        self.version += 1;
        true
    }

    /// The oldest and the newest message that Slack knows.
    fn first_sent(&self) -> Option<Ts> {
        self.messages.iter().find(|m| m.is_sent()).map(|m| m.ts)
    }

    fn last_sent(&self) -> Option<Ts> {
        let mut newest = self.messages.iter().rev();
        newest.find(|m| m.is_sent()).map(|m| m.ts)
    }

    fn has_unsent(&self) -> bool {
        self.messages.iter().chain(&self.late).any(|m| !m.is_sent())
    }

    /// Drops the oldest messages, but none that Slack never got.
    fn shorten(&mut self, keep: usize) {
        let extra = self.messages.len().saturating_sub(keep);
        if extra > 0 {
            let old: Vec<_> = self.messages.drain(..extra).collect();
            let unsent = old.into_iter().filter(|m| !m.is_sent());
            self.messages.splice(..0, unsent);
            self.has_more = true;
            self.version += 1;
        }
    }

    fn remove_pending(&mut self, client_msg_id: &str) {
        let before = self.messages.len();
        let stays = |message: &Arc<Message>| {
            message.delivery == Delivery::Sent
                || message.client_msg_id.as_deref() != Some(client_msg_id)
        };
        self.messages.retain(stays);
        self.late.retain(stays);
        if self.messages.len() != before {
            self.version += 1;
        }
    }

    /// Merges a page that ends at the newest message.
    fn merge_newest(&mut self, page: Vec<Arc<Message>>, has_more: bool) {
        let first = page.first().map_or(Ts(u64::MAX), |message| message.ts);
        let gap = has_more && self.last_sent().is_none_or(|last| last < first);
        // The page is what Slack had when it answered. What came later stays, as it is now.
        let mut keep: Vec<_> = self
            .messages
            .iter()
            .filter(|message| {
                message.delivery != Delivery::Sent
                    || self.late.iter().any(|late| late.ts == message.ts)
            })
            .cloned()
            .collect();
        if self.detached {
            keep.append(&mut self.late);
        }
        keep.retain(|message| {
            let sent = |known: &Arc<Message>| {
                known.ts == message.ts
                    || message.client_msg_id.is_some()
                        && known.client_msg_id == message.client_msg_id
            };
            !page.iter().any(sent)
        });
        if gap || !has_more || self.detached {
            self.messages.clear();
            self.has_more = has_more;
        } else {
            self.messages.retain(|message| message.ts < first);
        }
        self.messages.extend(page);
        self.detached = false;
        self.version += 1;
        for message in keep {
            self.put(message);
        }
    }

    /// Lets go of the messages for messages around another one.
    fn replace(&mut self, page: Vec<Arc<Message>>, has_more: bool) {
        let old = std::mem::replace(&mut self.messages, page);
        let own = old.into_iter();
        self.late
            .extend(own.filter(|message| message.delivery != Delivery::Sent));
        self.has_more = has_more;
        self.detached = true;
        self.loading_older = false;
        self.loading_newer = false;
        self.version += 1;
    }
}

/// What only a thread does. Its first message is always there, also where the replies that follow
/// it are not loaded.
impl Timeline {
    /// The first reply that is loaded.
    fn first_reply(&self, root: Ts) -> Option<Ts> {
        let mut replies = self.messages.iter().filter(|m| m.is_sent());
        replies.find(|m| m.ts != root).map(|m| m.ts)
    }

    /// How many replies the thread has, also those that are not loaded.
    pub fn reply_total(&self, root: Ts) -> usize {
        let loaded = self.messages.iter().filter(|m| m.ts != root).count();
        let said = self.get(root).map_or(0, |root| root.reply_count as usize);
        if self.has_more || self.detached {
            said.max(loaded)
        } else {
            loaded
        }
    }

    /// Whether what a part would bring is here.
    pub fn has_part(&self, root: Ts, part: Part) -> bool {
        self.load == Load::Ready
            && match part {
                Part::Start => !self.has_more,
                Part::End => !self.detached,
                Part::Around(ts) | Part::Before(ts) | Part::After(ts) => self.covers(root, ts),
            }
    }

    /// Whether the replies around a time are loaded.
    pub fn covers(&self, root: Ts, ts: Ts) -> bool {
        let Some(last) = self.messages.last() else {
            return false;
        };
        let after_first = || self.first_reply(root).is_some_and(|first| first <= ts);
        (!self.has_more || after_first()) && (!self.detached || ts <= last.ts)
    }

    /// Takes in a part of the thread that has this first message.
    fn add_part(
        &mut self,
        root: Ts,
        part: Part,
        mut page: Vec<Arc<Message>>,
        older: bool,
        newer: bool,
    ) {
        let first = page.iter().position(|message| message.ts == root);
        let first = first.map(|at| page.remove(at));
        match part {
            Part::Before(before) => {
                self.loading_older = false;
                if self.first_reply(root) == Some(before) {
                    page.retain(|message| message.ts < before);
                    self.has_more = older;
                    self.messages.extend(page);
                    self.messages.sort_by_key(|message| message.ts);
                }
            }
            Part::After(after) => {
                self.loading_newer = false;
                if self.detached && self.messages.last().is_some_and(|m| m.ts == after) {
                    self.messages
                        .extend(page.into_iter().filter(|m| m.ts > after));
                    self.detached = newer;
                    if !newer {
                        for message in std::mem::take(&mut self.late) {
                            self.put(message);
                        }
                    }
                }
            }
            Part::Start | Part::Around(_) | Part::End if self.part != Some(part) => {}
            Part::Start | Part::Around(_) | Part::End => {
                let known = self.position(root).ok().map(|at| self.messages.remove(at));
                if newer {
                    self.replace(page, older);
                } else {
                    self.merge_newest(page, older);
                    self.late.clear();
                    self.loading_older = false;
                    self.loading_newer = false;
                }
                if let Some(message) = known {
                    self.put(message);
                }
                self.asking = false;
                self.load = Load::Ready;
            }
        }
        if let Some(message) = first {
            self.put(message);
        }
        self.version += 1;
    }
}

/// How long Slack can take to report a changed setting.
const REPORT_LIMIT: Duration = Duration::from_secs(5);
/// The name in [`Chosen`] for the section that holds a conversation.
const SECTION: &str = "section";

/// The settings that the user changed and that Slack did not report yet. Slack reports each
/// change, so the report of an older one must not put its value back.
#[derive(Default)]
struct Chosen(FxHashMap<(Id, String), (VecDeque<Value>, Instant)>);

impl Chosen {
    /// A setting without a channel has an empty one.
    fn add(&mut self, channel: &Id, name: &str, value: Value) {
        let key = (channel.clone(), name.to_owned());
        let fresh = || (VecDeque::new(), Instant::now());
        let (values, since) = self.0.entry(key).or_insert_with(fresh);
        values.push_back(value);
        *since = Instant::now();
    }

    /// The user's last choice, where Slack reports an older value.
    fn newer(&mut self, channel: &Id, name: &str, reported: &Value, now: Instant) -> Option<Value> {
        let key = (channel.clone(), name.to_owned());
        let (values, since) = self.0.get_mut(&key)?;
        // Slack reports some values as text.
        let text = |value: &Value| {
            value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned)
        };
        if values
            .front()
            .is_some_and(|value| text(value) == text(reported))
        {
            values.pop_front();
        }
        if values.is_empty() || now.saturating_duration_since(*since) > REPORT_LIMIT {
            self.0.remove(&key);
            return None;
        }
        values.back().cloned()
    }
}

#[derive(Clone, Debug)]
struct Typist {
    channel: Id,
    thread: Option<Ts>,
    user: Id,
    until: Instant,
}

/// What a conversation tells the user about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    All,
    Mentions,
    Muted,
}

/// One group in the sidebar, ready to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct SidebarSection {
    pub id: String,
    pub name: String,
    pub emoji: String,
    /// Slack's type, as in [`Section::kind`].
    pub kind: String,
    pub direct: bool,
    pub channels: Vec<Id>,
    /// Muted conversations that show only in the section's menu, or when they mention the user.
    pub muted: Vec<Id>,
}

/// How much of the list of all custom emoji is here. A workspace can have tens of thousands.
#[derive(Default)]
enum Pages {
    #[default]
    Before,
    /// The next page starts at this marker.
    Next(String),
    /// With the number of emoji before it.
    Loading(usize),
    All,
}

/// What the user may do with the threads of others.
#[derive(Clone, Copy, Debug, Default)]
pub struct Moderates {
    /// Stop the replies, and permit them again.
    pub lock: bool,
    /// Hide a thread from everyone.
    pub hide: bool,
}

/// A message that a link names, or `None` where the user cannot see one.
pub type Linked = Option<Arc<Message>>;

#[derive(Default)]
pub struct Store {
    /// None until someone asks Slack.
    pub moderates: Option<Moderates>,
    pub me: Id,
    pub team: Team,
    /// The user set themselves to away.
    pub is_away: bool,
    /// The user is an admin of the workspace, as Slack's `team_user` says.
    pub workspace_admin: bool,
    pub booted: bool,
    /// The GIFs of messages that are not sent yet, by the name of the message.
    unsent: FxHashMap<String, Vec<Value>>,
    pub connected: bool,
    /// The conversations in the views, which keep all their messages.
    pub shown: Vec<Id>,
    /// The conversations and threads in windows of their own.
    pub held: Vec<(Id, Option<Ts>)>,
    pub emoji: CustomEmoji,
    emoji_pages: Pages,
    pub threads: Vec<ThreadPreview>,
    pub threads_loaded: bool,
    /// Slack has older threads than these.
    threads_more: bool,
    pub threads_unread: bool,
    pub thread_mentions: u32,
    pub unread_threads: UnreadThreads,
    pub usergroups: Vec<Usergroup>,
    /// The slash commands, once a message box asked for them.
    pub commands: Vec<Command>,
    pub app_actions: Vec<AppAction>,
    /// How often the user picked each emoji.
    pub emoji_use: FxHashMap<String, u32>,
    /// 0 for the yellow skin, or Slack's 2 to 6.
    pub skin_tone: u8,
    pub prefs: Prefs,
    /// The user's settings in Slack, by Slack's names.
    settings: Map<String, Value>,
    /// What the user wrote and did not send, newest first, with the messages that go out later.
    pub drafts: Vec<Draft>,
    users: FxHashMap<Id, Arc<User>>,
    /// People from disk, shown at once and refreshed when a view reads them.
    stale_users: FxHashSet<Id>,
    /// The lowercase names of each user, for suggestions while the user types.
    directory: Vec<(Id, Box<str>)>,
    directory_at: FxHashMap<Id, u32>,
    channels: FxHashMap<Id, Channel>,
    members: FxHashMap<Id, Vec<Id>>,
    timelines: FxHashMap<Id, Timeline>,
    replies: FxHashMap<(Id, Ts), Timeline>,
    /// The newest message of conversations that are not loaded.
    previews: FxHashMap<Id, Arc<Message>>,
    /// Messages that a search found, so that the user can act on them without their conversation.
    found: FxHashMap<(Id, Ts), Arc<Message>>,
    /// Messages that other messages link to. Slack does not show those without a message.
    linked: FxHashMap<(Id, Ts), Linked>,
    /// Those that views needed, and whether the request for one is on its way.
    wanted_links: RefCell<FxHashMap<(Id, Ts), bool>>,
    sections: Vec<Section>,
    /// The conversations with new messages since the socket opened, and which of these name the
    /// user, while the counts are on their way.
    uncounted: Option<FxHashMap<Id, Vec<Ts>>>,
    /// People that Slack does not know.
    nobody: FxHashSet<Id>,
    /// What the user read and Slack did not hear yet.
    marking: FxHashMap<Id, Ts>,
    /// The newest message that the counts include, where the socket did not bring it yet.
    counted: FxHashMap<Id, Ts>,
    chosen: Chosen,
    muted: FxHashSet<Id>,
    /// The channels that tell the user about every message.
    channel_prefs: ChannelPrefs,
    active: FxHashSet<Id>,
    /// The huddles that run, by conversation.
    huddles: FxHashMap<Id, Huddle>,
    /// Other companies whose people write here.
    companies: FxHashMap<Id, Team>,
    typing: Vec<Typist>,
    /// Users that a view asked for and that are not loaded.
    wanted: RefCell<FxHashSet<Id>>,
    /// Runs when something is wanted, because a window that rests does not ask on its own.
    pub on_want: Option<Arc<dyn Fn() + Send + Sync>>,
    asked: FxHashSet<Id>,
    /// Grows when a name, picture or emoji changes, so that rows showing one redraw.
    pub names_version: u64,
    /// Grows when the channel list, its order or its unread marks change.
    pub sidebar_version: u64,
    /// Grows when [`Store::sidebar`] may answer differently.
    pub order_version: u64,
    /// Grows when something else about a channel changes, such as its topic.
    detail_version: u64,
    revision: u64,
    clock: u64,
}

impl Store {
    /// Forgets the workspace. The versions differ from those of every other store, so no cache takes
    /// new data for old.
    pub fn reset(&mut self) {
        let base = STORES.fetch_add(1, atomic::Ordering::Relaxed) << 32;
        *self = Self {
            names_version: base,
            sidebar_version: base,
            order_version: base,
            revision: base,
            ..Self::default()
        };
    }

    /// Lets go of what only an open workspace needs. It keeps the newest messages of one
    /// conversation and one thread, to show them when the user comes back.
    pub fn rest(&mut self, open: Option<&Id>, thread: Option<(Id, Ts)>) {
        let held = &self.held;
        let is_held = |id: &Id| held.iter().any(|(held, root)| held == id && root.is_none());
        self.timelines
            .retain(|id, _| Some(id) == open || is_held(id));
        self.replies.retain(|key, _| {
            Some(key) == thread.as_ref()
                || held
                    .iter()
                    .any(|(id, root)| *id == key.0 && *root == Some(key.1))
        });
        self.members.clear();
        self.typing.clear();
        for (id, timeline) in &mut self.timelines {
            if self.held.iter().any(|(held, _)| held == id) {
                continue;
            }
            if timeline.detached || timeline.load != Load::Ready {
                *timeline = Timeline::default();
            }
            timeline.shorten(PAGE);
        }
    }

    /// Lets go of old messages while the user stays at the newest ones for a long time.
    pub fn limit_followed(&mut self, channel: &Id) {
        if let Some(timeline) = self.timelines.get_mut(channel)
            && !timeline.loading_older
            && timeline.messages.len() > MAX_FOLLOWED_MESSAGES
        {
            timeline.shorten(MAX_IDLE_MESSAGES);
        }
    }

    /// Keeps a conversation short while nobody reads it.
    pub fn limit(&mut self, channel: &Id) {
        if let Some(timeline) = self.timelines.get_mut(channel)
            && !self.held.iter().any(|(held, _)| held == channel)
            && timeline.messages.len() > MAX_IDLE_MESSAGES
        {
            timeline.shorten(PAGE);
        }
    }

    /// The huddle that runs in a conversation.
    pub fn huddle(&self, channel: &str) -> Option<&Huddle> {
        self.huddles.get(channel)
    }

    pub fn huddles(&self) -> impl Iterator<Item = &Huddle> {
        self.huddles.values()
    }

    pub fn user(&self, id: &str) -> Option<&Arc<User>> {
        let user = self.users.get(id);
        if user.is_none() || self.stale_users.contains(id) {
            self.want(id);
        }
        user
    }

    /// Whether Slack has no name for a person.
    pub fn is_nobody(&self, id: &str) -> bool {
        self.nobody.contains(id)
    }

    /// Asks once for a user or channel that is not loaded.
    pub fn want(&self, id: &str) {
        if id.is_empty() || self.asked.contains(id) {
            return;
        }
        let mut wanted = self.wanted.borrow_mut();
        wanted.insert(Id::new(id));
        if wanted.len() == 1
            && let Some(wake) = &self.on_want
        {
            wake();
        }
    }

    /// The address of a custom emoji, or `alias:` and another name.
    pub fn custom_emoji(&self, name: &str) -> Option<&String> {
        let found = self.emoji.get(name);
        // Text can have colons for other reasons, as in `10:30:45` and `https://a:80:`.
        let plain = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '\'');
        let fits = name.len() <= 100 && name.chars().all(plain);
        if found.is_none()
            && fits
            && name.contains(char::is_alphabetic)
            && emoji::get(name).is_none()
        {
            self.want(&format!(":{name}"));
        }
        found
    }

    /// Asks for more of all custom emoji, unless they are all here or on their way.
    pub fn more_emoji(&mut self) -> Option<Cmd> {
        let marker = match &self.emoji_pages {
            Pages::Before => None,
            Pages::Next(marker) => Some(marker.clone()),
            Pages::Loading(_) | Pages::All => return None,
        };
        self.emoji_pages = Pages::Loading(self.emoji.len());
        Some(Cmd::MoreEmoji(marker))
    }

    pub fn usergroup(&self, id: &str) -> Option<&Usergroup> {
        let group = self.usergroups.iter().find(|group| *group.id == *id);
        if group.is_none() {
            self.want(id);
        }
        group
    }

    /// Another company. Slack tells about it later where it is not known yet.
    pub fn company(&self, id: &str) -> Option<&Team> {
        let company = self.companies.get(id);
        if company.is_none() {
            self.want(id);
        }
        company
    }

    /// The user's own company.
    pub fn home(&self) -> Id {
        self.user(&self.me)
            .map(|user| user.home.clone())
            .unwrap_or_default()
    }

    pub fn users(&self) -> impl Iterator<Item = &Arc<User>> {
        self.users.values()
    }

    /// Finds people by the start of any word in their names, best first. `near` gives people who
    /// matter more here a higher number.
    pub fn find_users(&self, query: &str, limit: usize, near: &FxHashMap<Id, u8>) -> Vec<Id> {
        let query = query.to_lowercase();
        // One key looks at every name, so this keeps only the best few and sorts nothing else.
        let mut best = BinaryHeap::<(u8, u8, &str, &Id)>::with_capacity(limit + 1);
        for (id, names) in &self.directory {
            let Some(rank) = rank_inside(names, &query) else {
                continue;
            };
            let one = (rank, u8::MAX, &**names, id);
            if best.len() < limit {
                best.push(one);
            } else if best.peek().is_some_and(|last| one < *last) {
                best.pop();
                best.push(one);
            }
        }
        let mut found = best.into_vec();
        found.retain(|(.., id)| near.get(*id).is_none_or(|near| *near == 0));
        found.extend(near.iter().filter_map(|(id, near)| {
            let (id, names) = &self.directory[*self.directory_at.get(id)? as usize];
            let rank = rank_inside(names, &query).filter(|_| *near > 0)?;
            Some((rank, u8::MAX - near, &**names, id))
        }));
        found.sort_unstable();
        found.truncate(limit);
        found.into_iter().map(|(.., id)| id.clone()).collect()
    }

    fn list_user(&mut self, user: &User) {
        if user.deleted {
            return;
        }
        let mut names = user.name().to_lowercase();
        for name in [&user.real_name, &user.handle] {
            let name = name.to_lowercase();
            if !names.split('\n').any(|known| known == name) {
                names.push('\n');
                names.push_str(&name);
            }
        }
        let names = names.into_boxed_str();
        match self.directory_at.get(&user.id) {
            Some(at) => self.directory[*at as usize].1 = names,
            None => {
                let at = self.directory.len() as u32;
                self.directory_at.insert(user.id.clone(), at);
                self.directory.push((user.id.clone(), names));
            }
        }
    }

    /// The direct conversation with one person.
    pub fn dm_with(&self, user: &Id) -> Option<Id> {
        let mut direct = self.channels.values();
        direct
            .find(|channel| channel.user.as_ref() == Some(user))
            .map(|channel| channel.id.clone())
    }

    pub fn channel(&self, id: &str) -> Option<&Channel> {
        self.channels.get(id)
    }

    pub fn channels(&self) -> impl Iterator<Item = &Channel> {
        self.channels.values().filter(|channel| !channel.is_hidden)
    }

    pub fn members(&self, channel: &str) -> Option<&[Id]> {
        self.members.get(channel).map(Vec::as_slice)
    }

    pub fn timeline(&self, channel: &str) -> Option<&Timeline> {
        self.timelines.get(channel)
    }

    pub fn thread(&self, channel: &Id, root: Ts) -> Option<&Timeline> {
        self.replies.get(&(channel.clone(), root))
    }

    pub fn message(&self, channel: &Id, ts: Ts) -> Option<&Arc<Message>> {
        self.timelines
            .get(channel)
            .and_then(|timeline| timeline.get(ts))
            .or_else(|| {
                self.replies
                    .iter()
                    .filter(|((id, _), _)| id == channel)
                    .find_map(|(_, timeline)| timeline.get(ts))
            })
            .or_else(|| self.found.get(&(channel.clone(), ts)))
            .or_else(|| self.unread_threads.get(channel, ts)?.message.as_ref())
            .or_else(|| self.previews.get(channel).filter(|last| last.ts == ts))
    }

    /// A message that another one links to, or `None` until Slack said what it is.
    pub fn linked(&self, channel: &Id, ts: Ts) -> Option<Linked> {
        // The answer of a search does not say who replied.
        let partial = |message: &Message| message.reply_count > 0 && message.reply_users.is_empty();
        if let Some(message) = self.message(channel, ts).filter(|it| !partial(it)) {
            return Some(Some(message.clone()));
        }
        let place = (channel.clone(), ts);
        if let Some(linked) = self.linked.get(&place) {
            return Some(linked.clone());
        }
        if let hash_map::Entry::Vacant(place) = self.wanted_links.borrow_mut().entry(place) {
            place.insert(false);
            if let Some(wake) = &self.on_want {
                wake();
            }
        }
        None
    }

    /// The linked messages that views needed since the last call and that must be loaded.
    pub fn take_wanted_links(&mut self) -> Vec<(Id, Ts)> {
        let wanted = self.wanted_links.get_mut().iter_mut();
        let new = wanted
            .filter_map(|(place, asked)| (!std::mem::replace(asked, true)).then(|| place.clone()));
        new.collect()
    }

    pub fn keep_linked(&mut self, linked: impl Iterator<Item = ((Id, Ts), Linked)>) {
        for (place, message) in linked {
            self.wanted_links.get_mut().remove(&place);
            self.linked.insert(place, message);
        }
        self.names_version += 1;
    }

    /// Keeps what a search found, in place of what the one before did.
    pub fn keep_found<'a>(&mut self, hits: impl Iterator<Item = &'a SearchHit>) {
        self.found = hits
            .map(|hit| ((hit.channel.clone(), hit.message.ts), hit.message.clone()))
            .collect();
    }

    /// The newest message that is loaded, for a preview.
    pub fn newest(&self, channel: &str) -> Option<&Arc<Message>> {
        let timeline = self
            .timelines
            .get(channel)
            .filter(|timeline| !timeline.detached);
        timeline
            .and_then(|timeline| timeline.messages.last())
            .or_else(|| self.previews.get(channel))
    }

    pub fn is_active(&self, user: &str) -> bool {
        self.active.contains(user)
    }

    /// Whether this is the conversation with an app or with Slackbot. Nobody can call those.
    pub fn is_with_app(&self, channel: &Channel) -> bool {
        let user = channel.user.as_ref();
        let user = user.filter(|_| channel.kind == ChannelKind::Im);
        user.is_some_and(|user| self.users.get(user).is_some_and(|user| user.is_bot))
    }

    pub fn is_muted(&self, channel: &str) -> bool {
        self.muted.contains(channel)
    }

    /// Whether the user hides what this person writes.
    pub fn is_hidden(&self, user: &str) -> bool {
        self.pref_text("hidden_users")
            .split(',')
            .any(|id| id == user)
    }

    /// What a conversation tells the user about.
    pub fn level(&self, channel: &str) -> Level {
        if self.muted.contains(channel) {
            Level::Muted
        } else if self.push_level(channel, "desktop") == "everything" {
            Level::All
        } else {
            Level::Mentions
        }
    }

    /// The user's own setting for one conversation, where it differs from the one for all.
    pub fn channel_pref(&self, channel: &str, name: &str) -> &Value {
        let prefs = self.channel_prefs.get(channel);
        prefs
            .and_then(|prefs| prefs.get(name))
            .unwrap_or(&Value::Null)
    }

    /// What a conversation sends to a `desktop` or `mobile`: `everything`, `mentions_dms` or
    /// `nothing`.
    pub fn push_level(&self, channel: &str, device: &str) -> &str {
        let global = if device == "mobile" {
            "global_mobile"
        } else {
            "global_desktop"
        };
        let own = self.channel_pref(channel, device).as_str();
        match own.unwrap_or_else(|| self.pref_text(global)) {
            "everything" => "everything",
            "nothing" => "nothing",
            _ => "mentions_dms",
        }
    }

    pub fn is_starred(&self, channel: &str) -> bool {
        self.section_of(channel)
            .is_some_and(|section| section.kind == "stars")
    }

    /// The emoji of the user's own section that holds a channel.
    pub fn section_emoji(&self, channel: &str) -> Option<&str> {
        let section = self.section_of(channel)?;
        Some(&*section.emoji).filter(|emoji| section.kind == "standard" && !emoji.is_empty())
    }

    /// The user's own section or the starred one that holds a channel.
    fn section_of(&self, channel: &str) -> Option<&Section> {
        self.sections.iter().find(|section| {
            matches!(section.kind.as_str(), "standard" | "stars")
                && section.channels.iter().any(|id| **id == *channel)
        })
    }

    /// Whether the sidebar shows the conversation in bold.
    pub fn is_unread(&self, channel: &Channel) -> bool {
        channel.mentions > 0 || (channel.has_unreads && !self.muted.contains(&channel.id))
    }

    pub fn total_mentions(&self) -> u32 {
        self.channels
            .values()
            .map(|channel| channel.mentions)
            .sum::<u32>()
            + self.thread_mentions
    }

    pub fn any_unread(&self) -> bool {
        self.threads_unread
            || self
                .channels
                .values()
                .any(|channel| self.is_unread(channel))
    }

    /// The people typing in a conversation or thread now.
    pub fn typing<'a>(
        &'a self,
        channel: &'a str,
        thread: Option<Ts>,
        now: Instant,
    ) -> impl Iterator<Item = &'a Id> {
        self.typing.iter().filter_map(move |typist| {
            (*typist.channel == *channel && typist.thread == thread && typist.until > now)
                .then_some(&typist.user)
        })
    }

    /// Forgets people who stopped typing. Returns when to call it again.
    pub fn expire_typing(&mut self, now: Instant) -> Option<Instant> {
        self.typing.retain(|typist| typist.until > now);
        self.typing.iter().map(|typist| typist.until).min()
    }

    /// Asks for every person who appears in the loaded data, for a snapshot that draws only once.
    pub fn want_everyone(&self) {
        let direct = self.channels.values().filter(|channel| channel.is_dm());
        for user in direct.flat_map(|channel| channel.people.iter().chain(&channel.user)) {
            self.user(user);
        }
        for members in self.members.values() {
            for user in members {
                self.user(user);
            }
        }
        let timelines = self.timelines.values().chain(self.replies.values());
        let messages = timelines.flat_map(|timeline| &timeline.messages);
        for message in messages.chain(self.previews.values()) {
            for user in message.user.iter().chain(&message.reply_users) {
                self.user(user);
            }
        }
    }

    /// Whether a view needs something that nobody asked for yet.
    pub fn is_wanting(&self) -> bool {
        !self.wanted.borrow().is_empty()
    }

    /// The users and channels that views needed since the last call and that must be loaded.
    pub fn take_wanted(&mut self) -> Option<Cmd> {
        let wanted: Vec<Id> = self.wanted.get_mut().drain().collect();
        self.asked.extend(wanted.iter().cloned());
        (!wanted.is_empty()).then_some(Cmd::Find(wanted))
    }

    /// Whether the user is in this user group, so a mention of it pings them.
    pub fn in_group(&self, id: &str) -> bool {
        self.usergroup(id)
            .is_some_and(|group| group.members.contains(&self.me))
    }

    /// Whether a message needs the user's attention.
    pub fn mentions_me(&self, channel: &Id, message: &Message) -> bool {
        if message.user.as_ref() == Some(&self.me) {
            return false;
        }
        let direct = self.channels.get(channel).is_some_and(Channel::is_dm);
        let quiet =
            self.is_muted(channel) || *self.channel_pref(channel, "suppress_at_channel") == true;
        direct
            || message.has(|part| match part {
                Inline::User(user, _) => *user == self.me,
                Inline::Usergroup { id, .. } => self.in_group(id),
                Inline::Broadcast(_) => !quiet,
                _ => false,
            })
    }

    // ---- sidebar ----

    pub fn sidebar(&self) -> Vec<SidebarSection> {
        let mut placed: FxHashSet<&Id> = FxHashSet::default();
        for section in &self.sections {
            if matches!(section.kind.as_str(), "standard" | "stars") {
                placed.extend(&section.channels);
            }
        }
        let visible = |channel: &Channel| {
            !channel.is_archived
                && !channel.is_hidden
                && channel.is_member
                && (!channel.is_dm() || channel.is_open || channel.mentions > 0)
        };
        let connect = self.pref_on("should_show_connect_section", false);
        let rest = |kind: &str| -> Vec<&Channel> {
            let channels = self.channels.values();
            let mine = channels.filter(|channel| {
                let place = match channel.is_external && connect {
                    true => "slack_connect",
                    false if self.is_with_app(channel) => "recent_apps",
                    false if channel.is_dm() => "direct_messages",
                    false => "channels",
                };
                place == kind && visible(channel) && !placed.contains(&channel.id)
            });
            mine.collect()
        };
        let hides_muted = self.hides_muted();
        let mut out = Vec::new();
        let mut add = |id: &str, kind: &str, name: &str, emoji: &str, channels: Vec<&Channel>| {
            let hidden = |channel: &&Channel| hides_muted && self.muted.contains(&channel.id);
            let (mut muted, mut channels): (Vec<_>, Vec<_>) =
                channels.into_iter().partition(hidden);
            self.sort(&mut channels, id, kind);
            self.sort(&mut muted, id, kind);
            let ids = |channels: Vec<&Channel>| channels.iter().map(|c| c.id.clone()).collect();
            out.push(SidebarSection {
                id: id.to_owned(),
                name: name.to_owned(),
                emoji: emoji.to_owned(),
                kind: kind.to_owned(),
                direct: matches!(kind, "direct_messages" | "recent_apps"),
                channels: ids(channels),
                muted: ids(muted),
            });
        };
        const REST: [(&str, &str, &str); 4] = [
            ("apps", "recent_apps", "Apps"),
            ("connect", "slack_connect", "External connections"),
            ("channels", "channels", "Channels"),
            ("direct", "direct_messages", "Direct messages"),
        ];
        let has = |kind: &str| self.sections.iter().any(|section| section.kind == kind);
        for (id, kind, name) in &REST[..2] {
            if !has(kind) && (connect || *kind != "slack_connect") {
                add(id, kind, name, "", rest(kind));
            }
        }
        for section in &self.sections {
            let kind = section.kind.as_str();
            match kind {
                "standard" | "stars" => {
                    let channels = section.channels.iter();
                    let channels = channels.filter_map(|id| self.channels.get(id));
                    let channels: Vec<_> = channels.filter(|channel| visible(channel)).collect();
                    // An empty section of the user's own stays, to drop channels on.
                    if channels.is_empty() && kind == "stars" {
                        continue;
                    }
                    let name = if kind == "stars" {
                        "Starred"
                    } else {
                        &section.name
                    };
                    add(&section.id, kind, name, &section.emoji, channels);
                }
                "slack_connect" if !connect => {}
                _ => {
                    if let Some((_, _, name)) = REST.iter().find(|(_, rest, _)| *rest == kind) {
                        add(&section.id, kind, name, "", rest(kind));
                    }
                }
            }
        }
        for (id, kind, name) in &REST[2..] {
            if !has(kind) {
                add(id, kind, name, "", rest(kind));
            }
        }
        out
    }

    /// Whether muted conversations are only in the menus of their sections. Slack turned the
    /// meaning of this setting around for the accounts in an experiment.
    pub fn hides_muted(&self) -> bool {
        let on = self.pref_on("show_muted_items_outside_sidebar_menus", false);
        on != self.pref_on("improve_mute_pref", false)
    }

    /// What the user picked for one section of the sidebar, by Slack's name for it: `sort` or
    /// `sidebar`, which says what the section shows. Empty where the user picked nothing.
    pub fn section_pref(&self, section: &str, name: &str) -> &str {
        self.pref("channel_sections")[section][name]
            .as_str()
            .unwrap_or_default()
    }

    pub fn set_section_pref(&mut self, section: &str, name: &str, value: &str) -> Vec<Cmd> {
        let mut all = self.pref("channel_sections").clone();
        if !all.is_object() {
            all = json!({});
        }
        let mut out = Vec::new();
        // One section can only differ where each of them has its own filter.
        if name == "sidebar" && self.pref_text("sidebar_behavior") != CUSTOM {
            for one in self.sidebar() {
                all[&one.id]["sidebar"] = self.section_shows(&one).into();
            }
            out.push(self.set_pref("sidebar_behavior", CUSTOM));
        }
        all[section][name] = value.into();
        out.push(self.set_pref("channel_sections", all));
        out
    }

    /// Which conversations a section shows: `all`, `hid` for the unread ones, `mentions`, or
    /// `active` for those with something new in the last 30 days.
    pub fn section_shows(&self, section: &SidebarSection) -> &str {
        let shows = match self.pref_text("sidebar_behavior") {
            "hide_read_channels" => "hid",
            "show_mentions_only" => "mentions",
            CUSTOM => match self.section_pref(&section.id, "sidebar") {
                "" if matches!(section.kind.as_str(), "stars" | "standard") => "all",
                "" => "hid",
                own => own,
            },
            _ => "all",
        };
        // Each direct message mentions the user.
        if shows == "mentions" && section.direct {
            return "hid";
        }
        shows
    }

    /// How a section sorts: `default` for the alphabet, `recent` or `priority`.
    pub fn section_sort(&self, id: &str, kind: &str) -> &str {
        let own = self.section_pref(id, "sort");
        match self.pref_text("channel_sort") {
            _ if !own.is_empty() => own,
            "priority" => "priority",
            "recent" => "recent",
            _ if kind == "direct_messages" => "recent",
            _ => "default",
        }
    }

    fn sort(&self, channels: &mut [&Channel], id: &str, kind: &str) {
        let name = |channel: &Channel| match &channel.user {
            Some(user) => self
                .users
                .get(user)
                .map_or("", |user| user.name())
                .to_owned(),
            None => channel.name.clone(),
        };
        match self.section_sort(id, kind) {
            "recent" => {
                channels.sort_unstable_by(|a, b| b.latest.cmp(&a.latest).then(a.id.cmp(&b.id)));
            }
            "priority" => {
                let all = self.pref("channels_priority");
                let of = |channel: &Channel| all[&*channel.id].as_f64().unwrap_or(0.0);
                channels.sort_by_cached_key(|channel| name(channel));
                channels.sort_by(|a, b| of(b).total_cmp(&of(a)));
            }
            _ if kind == "recent_apps" => {
                channels.sort_by_cached_key(|channel| {
                    let slackbot = channel.user.as_deref() == Some("USLACKBOT");
                    (!slackbot, name(channel).to_lowercase())
                });
            }
            _ if kind == "channels" => channels.sort_by(|a, b| natural(&a.name, &b.name)),
            _ => {
                let mut named: Vec<_> = channels.iter().map(|one| (name(one), *one)).collect();
                named.sort_by(|a, b| natural(&a.0, &b.0));
                for (place, (_, channel)) in channels.iter_mut().zip(named) {
                    *place = channel;
                }
            }
        }
        let private = self.pref_on("separate_private_channels", false);
        let direct = self.pref_on("undo_channel_intermix", true);
        channels.sort_by_key(|channel| match channel.kind {
            ChannelKind::Im | ChannelKind::Mpim if direct => 2,
            ChannelKind::Private if private => 1,
            _ => 0,
        });
    }

    /// Whether a new message can move a conversation.
    fn sorts_by_time(&self) -> bool {
        let own = self.pref("channel_sections").as_object();
        self.pref_text("channel_sort") == "recent"
            || own.is_some_and(|all| all.values().any(|one| one["sort"] == "recent"))
    }

    // ---- what the user does ----

    pub fn set_muted(&mut self, channel: &Id, on: bool) -> Cmd {
        self.chosen.add(channel, "muted", on.into());
        self.keep_muted(channel, on);
        self.order_version += 1;
        self.sidebar_version += 1;
        Cmd::Mute {
            channel: channel.clone(),
            on,
        }
    }

    fn keep_muted(&mut self, channel: &Id, on: bool) {
        if on {
            self.muted.insert(channel.clone());
        } else {
            self.muted.remove(channel);
        }
    }

    /// Hides what a person writes, or shows it again. Their direct messages close and go quiet.
    pub fn set_hidden(&mut self, user: &Id, on: bool) -> Vec<Cmd> {
        let mut out = Vec::new();
        if let Some(direct) = self.dm_with(user) {
            let is_open = self.channel(&direct).is_some_and(|channel| channel.is_open);
            if on && is_open {
                out.push(Cmd::Leave(direct.clone()));
            }
            out.push(self.set_muted(&direct, on));
        }
        let known = self.pref_text("hidden_users").split(',');
        let known = known.filter(|id| !id.is_empty() && *id != user.as_str());
        let people: Vec<&str> = known.chain(on.then_some(user.as_str())).collect();
        let people = people.join(",");
        out.push(self.set_pref("hidden_users", people));
        out
    }

    pub fn set_level(&mut self, channel: &Id, level: Level) -> Vec<Cmd> {
        let mut out = Vec::new();
        if self.is_muted(channel) != (level == Level::Muted) {
            out.push(self.set_muted(channel, level == Level::Muted));
        }
        if level != Level::Muted && self.level(channel) != level {
            let value = match level {
                Level::All => "everything",
                _ => "mentions_dms",
            };
            // The phone does the same as the computer until the user says otherwise.
            self.chosen.add(channel, "mobile", value.into());
            self.keep_channel_pref(channel, "mobile", value.into());
            let mut cmd = self.set_channel_pref(channel, "desktop", value);
            if let Cmd::Act { params, .. } = &mut cmd {
                params.push(("sync", "true".into()));
            }
            out.push(cmd);
        }
        out
    }

    fn keep_channel_pref(&mut self, channel: &Id, name: &str, value: Value) {
        let prefs = self.channel_prefs.entry(channel.clone()).or_default();
        prefs.insert(name.into(), value);
        self.sidebar_version += 1;
    }

    /// Puts the user's newest choices back into the settings that Slack just reported.
    fn keep_chosen(&mut self, now: Instant, reports: impl Fn(&Id, &str) -> bool) {
        let keys = self.chosen.0.keys().cloned().collect::<Vec<_>>();
        for (channel, name) in keys.into_iter().filter(|(id, name)| reports(id, name)) {
            let reported = if name == "muted" {
                self.muted.contains(&channel).into()
            } else if name == SECTION {
                self.section_id(&channel).into()
            } else if channel.is_empty() {
                self.settings[&name].clone()
            } else {
                self.channel_pref(&channel, &name).clone()
            };
            let Some(value) = self.chosen.newer(&channel, &name, &reported, now) else {
                continue;
            };
            if name == "muted" {
                self.keep_muted(&channel, value == true);
            } else if name == SECTION {
                self.put_in_section(&channel, value.as_str());
            } else if channel.is_empty() {
                self.put_pref(name, value);
            } else {
                self.keep_channel_pref(&channel, &name, value);
            }
        }
    }

    /// Changes one of the user's notification settings for one conversation.
    pub fn set_channel_pref(
        &mut self,
        channel: &Id,
        name: &'static str,
        value: impl Into<Value>,
    ) -> Cmd {
        let value = value.into();
        let sent = value
            .as_str()
            .map_or_else(|| value.to_string(), str::to_owned);
        self.chosen.add(channel, name, value.clone());
        self.keep_channel_pref(channel, name, value);
        Cmd::Act {
            what: "change the notifications",
            method: "users.prefs.setNotifications",
            params: vec![
                ("channel_id", channel.to_string()),
                ("name", name.into()),
                ("value", sent),
                ("global", "false".into()),
            ],
            refresh: None,
        }
    }

    /// Moves a channel into the starred section, or out of it. `None` where Slack sent none.
    pub fn set_starred(&mut self, channel: &Id, on: bool) -> Option<Cmd> {
        let stars = self.sections.iter().find(|s| s.kind == "stars")?.id.clone();
        Some(self.set_section(channel, on.then_some(stars)))
    }

    /// Moves a channel to a section of the sidebar. `None` puts it back with the other channels.
    pub fn set_section(&mut self, channel: &Id, to: Option<String>) -> Cmd {
        let from = self.section_of(channel).map(|section| section.id.clone());
        let to = to.filter(|to| {
            let kind = self.sections.iter().find(|section| section.id == *to);
            kind.is_some_and(|section| matches!(section.kind.as_str(), "standard" | "stars"))
        });
        self.chosen.add(channel, SECTION, to.clone().into());
        self.put_in_section(channel, to.as_deref());
        self.order_version += 1;
        self.sidebar_version += 1;
        Cmd::Move {
            channel: channel.clone(),
            from,
            to,
        }
    }

    fn put_in_section(&mut self, channel: &Id, to: Option<&str>) {
        for section in &mut self.sections {
            section.channels.retain(|id| id != channel);
            if to == Some(&section.id) {
                section.channels.push(channel.clone());
            }
        }
    }

    /// The section that the user put a channel in.
    pub fn section_id(&self, channel: &str) -> Option<&str> {
        self.section_of(channel).map(|section| section.id.as_str())
    }

    fn touch(&mut self) -> u64 {
        self.clock += 1;
        self.clock
    }

    /// Call when the user opens a conversation. Returns the request it needs.
    pub fn open(&mut self, channel: &Id) -> Option<Cmd> {
        let used = self.touch();
        let timeline = self.timelines.entry(channel.clone()).or_default();
        timeline.used = used;
        let load = match timeline.load {
            Load::Empty | Load::Failed(_) => {
                timeline.load = Load::Loading;
                true
            }
            Load::Loading => false,
            Load::Ready => timeline.stale || timeline.detached,
        };
        timeline.stale = false;
        if load {
            timeline.ask();
        }
        self.trim(channel);
        load.then(|| Cmd::History {
            channel: channel.clone(),
            before: None,
        })
    }

    /// Call when the user opens a conversation at one message. Returns the request it needs.
    pub fn open_at(&mut self, channel: &Id, ts: Ts) -> Option<Cmd> {
        let used = self.touch();
        let timeline = self.timelines.entry(channel.clone()).or_default();
        timeline.used = used;
        let known = timeline.load == Load::Ready && timeline.get(ts).is_some();
        if !known && timeline.load != Load::Ready {
            timeline.load = Load::Loading;
        }
        if !known {
            // The page may reach the newest message.
            timeline.ask();
        }
        self.trim(channel);
        (!known).then(|| Cmd::HistoryAround {
            channel: channel.clone(),
            ts,
        })
    }

    /// The page that failed may load again.
    pub fn forgive_page(&mut self, channel: &Id, thread: Option<Ts>) {
        let timeline = match thread {
            Some(root) => self.replies.get_mut(&(channel.clone(), root)),
            None => self.timelines.get_mut(channel),
        };
        if let Some(timeline) = timeline
            && timeline.page_error.take().is_some()
        {
            timeline.version += 1;
        }
    }

    /// Call when the user nears the oldest loaded message.
    pub fn load_older(&mut self, channel: &Id) -> Option<Cmd> {
        let timeline = self.timelines.get_mut(channel)?;
        if timeline.loading_older || !timeline.has_more || timeline.load != Load::Ready {
            return None;
        }
        if timeline.page_error.is_some() {
            return None;
        }
        let before = timeline.first_sent()?;
        timeline.loading_older = true;
        Some(Cmd::History {
            channel: channel.clone(),
            before: Some(before),
        })
    }

    /// Call when the user nears the end of a timeline that does not reach the newest message.
    pub fn load_newer(&mut self, channel: &Id) -> Option<Cmd> {
        let timeline = self.timelines.get_mut(channel)?;
        if timeline.loading_newer || !timeline.detached || timeline.load != Load::Ready {
            return None;
        }
        if timeline.page_error.is_some() {
            return None;
        }
        let after = timeline.messages.last()?.ts;
        timeline.loading_newer = true;
        Some(Cmd::HistoryAfter {
            channel: channel.clone(),
            after,
        })
    }

    /// Call when a thread shows, and again after the connection was gone. A thread that is loaded
    /// stays where it is. Returns the request it needs.
    pub fn open_thread(&mut self, channel: &Id, root: Ts) -> Option<Cmd> {
        let part = self.next_part(channel, root);
        let timeline = self.thread_entry(channel, root);
        let stale = std::mem::take(&mut timeline.stale);
        match timeline.load {
            Load::Loading => None,
            Load::Ready if !stale || timeline.detached => None,
            // What came meanwhile is at the end.
            Load::Ready => self.ask_part(channel, root, Part::End),
            Load::Empty | Load::Failed(_) => self.ask_part(channel, root, part),
        }
    }

    /// Loads what a new message belongs to, before the user looks at it. What is loaded or on its
    /// way stays as it is, and so does a conversation in a view, where the reader may have scrolled
    /// back. Returns the requests this needs.
    pub fn preload(&mut self, channel: &Id, message: &Arc<Message>) -> [Option<Cmd>; 2] {
        let held = self.held.iter().any(|(held, _)| held == channel);
        let page = if held || self.shown.contains(channel) {
            None
        } else {
            self.open(channel)
        };
        let Some(root) = message.thread_ts.filter(|_| message.is_reply()) else {
            // Nobody has replied yet, so this is the whole thread. Replies come by the socket.
            if message.reply_count == 0 && self.thread(channel, message.ts).is_none() {
                let thread = self.thread_entry(channel, message.ts);
                thread.put(message.clone());
                thread.load = Load::Ready;
            }
            return [page, None];
        };
        let known = self.thread(channel, root);
        let known = known.is_some_and(|it| matches!(it.load, Load::Loading | Load::Ready));
        let replies = if known {
            self.open_thread(channel, root)
        } else {
            self.open_thread_at(channel, root, Part::Around(message.ts))
        };
        [page, replies]
    }

    /// Loads a part of a thread that is not there yet, for a jump in the thread.
    pub fn open_thread_at(&mut self, channel: &Id, root: Ts, part: Part) -> Option<Cmd> {
        let part = match part {
            Part::Around(ts) if ts <= root => Part::Start,
            part => part,
        };
        let timeline = self.thread_entry(channel, root);
        if timeline.has_part(root, part) {
            return self.open_thread(channel, root);
        }
        self.ask_part(channel, root, part)
    }

    /// Where the user goes on reading a thread.
    pub fn next_part(&self, channel: &Id, root: Ts) -> Part {
        let known = self.message(channel, root);
        match known.and_then(|root| root.last_read.map(|read| (read, root.latest_reply))) {
            Some((read, _)) if read.is_zero() || read == root => Part::Start,
            Some((read, Some(latest))) if read < latest => Part::Around(read),
            Some(_) => Part::End,
            None => Part::Start,
        }
    }

    fn thread_entry(&mut self, channel: &Id, root: Ts) -> &mut Timeline {
        let used = self.touch();
        let known = self.message(channel, root).cloned();
        let timeline = self.replies.entry((channel.clone(), root)).or_default();
        timeline.used = used;
        if timeline.get(root).is_none()
            && let Some(root) = known
        {
            timeline.put(root);
        }
        timeline
    }

    fn ask_part(&mut self, channel: &Id, root: Ts, part: Part) -> Option<Cmd> {
        let timeline = self.replies.get_mut(&(channel.clone(), root))?;
        // The first page has all of a short thread.
        let count = timeline
            .get(root)
            .map_or(0, |root| root.reply_count as usize);
        let short = count > 0 && count < REPLIES - 1 && timeline.load != Load::Ready;
        let part = if short { Part::Start } else { part };
        if timeline.asking && timeline.part == Some(part) {
            return None;
        }
        if timeline.load != Load::Ready {
            timeline.load = Load::Loading;
        }
        timeline.ask();
        timeline.part = Some(part);
        Some(Cmd::Thread {
            channel: channel.clone(),
            root,
            part,
        })
    }

    /// Call when the user nears the first or the last reply that is loaded.
    pub fn load_replies(&mut self, channel: &Id, root: Ts, newer: bool) -> Option<Cmd> {
        let timeline = self.replies.get_mut(&(channel.clone(), root))?;
        if timeline.load != Load::Ready || timeline.page_error.is_some() {
            return None;
        }
        let part = if newer {
            if timeline.loading_newer || !timeline.detached {
                return None;
            }
            let last = timeline.messages.last()?.ts;
            timeline.loading_newer = true;
            Part::After(last)
        } else {
            if timeline.loading_older || !timeline.has_more {
                return None;
            }
            let first = timeline.first_reply(root)?;
            timeline.loading_older = true;
            Part::Before(first)
        };
        Some(Cmd::Thread {
            channel: channel.clone(),
            root,
            part,
        })
    }

    /// The next pages of an open thread at both ends, until it has [`FULL_THREAD`] replies.
    pub fn fill_replies(&mut self, channel: &Id, root: Ts) -> [Option<Cmd>; 2] {
        let timeline = self.replies.get(&(channel.clone(), root));
        // The first message is no reply.
        if timeline.is_none_or(|timeline| timeline.messages.len() > FULL_THREAD) {
            return [None, None];
        }
        [false, true].map(|newer| self.load_replies(channel, root, newer))
    }

    /// Drops what the user has not looked at for longest.
    fn trim(&mut self, keep: &Id) {
        for (id, timeline) in &mut self.timelines {
            let extra = timeline.messages.len().saturating_sub(MAX_IDLE_MESSAGES);
            let held = self.held.iter().any(|(held, _)| held == id);
            if id != keep && !held && !self.shown.contains(id) && extra > 0 {
                timeline.shorten(MAX_IDLE_MESSAGES);
            }
        }
        while self.timelines.len() > MAX_TIMELINES {
            let oldest = self
                .timelines
                .iter()
                .filter(|(_, timeline)| !timeline.has_unsent())
                .min_by_key(|(_, timeline)| timeline.used)
                .map(|(id, _)| id.clone());
            let Some(oldest) = oldest else { break };
            self.timelines.remove(&oldest);
        }
        while self.replies.len() > MAX_TIMELINES {
            let oldest = self
                .replies
                .iter()
                .filter(|(_, timeline)| !timeline.has_unsent())
                .min_by_key(|(_, timeline)| timeline.used)
                .map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            self.replies.remove(&oldest);
        }
    }

    /// Shows a message at once and returns the request that sends it.
    pub fn send(&mut self, mut outgoing: Outgoing) -> Cmd {
        let newest = self
            .timelines
            .get(&outgoing.channel)
            .and_then(|timeline| timeline.messages.last())
            .map_or(Ts::ZERO, |message| message.ts);
        if outgoing.client_msg_id.is_empty() {
            outgoing.client_msg_id = client_msg_id();
        }
        let message = Message {
            // Always last, even where this computer's clock is slow.
            ts: Ts(Ts::now().0.max(newest.0 + 1)),
            thread_ts: outgoing.thread,
            user: Some(self.me.clone()),
            text: outgoing.text.clone(),
            body: outgoing
                .body
                .clone()
                .unwrap_or_else(|| crate::body::mrkdwn(&outgoing.text)),
            client_msg_id: Some(outgoing.client_msg_id.clone()),
            subtype: outgoing
                .broadcast
                .then(|| "thread_broadcast".to_owned())
                .filter(|_| outgoing.thread.is_some()),
            delivery: Delivery::Sending,
            attachments: outgoing
                .attachments
                .iter()
                .map(Attachment::from_json)
                .collect(),
            ..Message::default()
        };
        // Also where the user never opened it, so that a failure has a place.
        self.timelines.entry(outgoing.channel.clone()).or_default();
        if let Some(root) = outgoing.thread {
            let key = (outgoing.channel.clone(), root);
            self.replies.entry(key).or_default();
        }
        if !outgoing.attachments.is_empty() {
            let sent = outgoing.attachments.clone();
            self.unsent.insert(outgoing.client_msg_id.clone(), sent);
        }
        self.place(&outgoing.channel, Arc::new(message), true);
        Cmd::Send(outgoing)
    }

    /// Sends a failed message again.
    pub fn retry(&mut self, channel: &Id, ts: Ts) -> Option<Cmd> {
        let failed = self.message(channel, ts)?.clone();
        let id = failed.client_msg_id.clone()?;
        self.forget_pending(channel, failed.thread_ts, &id);
        Some(self.send(Outgoing {
            channel: channel.clone(),
            thread: failed.thread_ts,
            text: failed.text.clone(),
            body: Some(failed.body.clone()),
            broadcast: failed.is_broadcast(),
            attachments: self.unsent.get(&id).cloned().unwrap_or_default(),
            client_msg_id: id,
            ..Outgoing::default()
        }))
    }

    /// Removes a message that was never sent.
    pub fn discard(&mut self, channel: &Id, ts: Ts) {
        if let Some(message) = self.message(channel, ts).cloned()
            && let Some(id) = &message.client_msg_id
        {
            self.forget_pending(channel, message.thread_ts, id);
        }
    }

    /// Removes a message that this device placed while Slack had not answered yet.
    pub fn forget_pending(&mut self, channel: &Id, thread: Option<Ts>, client_msg_id: &str) {
        if let Some(timeline) = self.timelines.get_mut(channel) {
            timeline.remove_pending(client_msg_id);
        }
        if let Some(root) = thread
            && let Some(timeline) = self.replies.get_mut(&(channel.clone(), root))
        {
            timeline.remove_pending(client_msg_id);
        }
    }

    /// The message that this device sent with this client message ID, before or after Slack's answer.
    pub fn sent_by_id(
        &self,
        channel: &Id,
        thread: Option<Ts>,
        client_msg_id: &str,
    ) -> Option<Arc<Message>> {
        let timeline = match thread {
            Some(root) => self.replies.get(&(channel.clone(), root))?,
            None => self.timelines.get(channel)?,
        };
        timeline
            .messages
            .iter()
            .chain(&timeline.late)
            .rev()
            .find(|message| message.client_msg_id.as_deref() == Some(client_msg_id))
            .cloned()
    }

    /// Shows the new text of a message at once and returns the request that saves it.
    pub fn edit_message(
        &mut self,
        channel: &Id,
        ts: Ts,
        text: String,
        body: Option<Body>,
    ) -> Option<Cmd> {
        let before = self.message(channel, ts)?.clone();
        self.edit(channel, ts, |message| {
            message.text.clone_from(&text);
            message.body = body
                .clone()
                .unwrap_or_else(|| crate::body::mrkdwn(&message.text));
            message.edited = Some(Ts::now());
        });
        Some(Cmd::Edit {
            channel: channel.clone(),
            text,
            body,
            before,
        })
    }

    /// Adds or removes the user's reaction at once and returns the request.
    pub fn toggle_reaction(&mut self, channel: &Id, ts: Ts, name: &str) -> Option<Cmd> {
        let me = self.me.clone();
        let mine = self
            .message(channel, ts)?
            .reactions
            .iter()
            .any(|reaction| reaction.name == name && reaction.users.contains(&me));
        self.react(channel, ts, name, &me, !mine);
        Some(Cmd::React {
            channel: channel.clone(),
            ts,
            name: name.to_owned(),
            add: !mine,
        })
    }

    /// Marks a conversation read up to its newest message.
    pub fn mark_read(&mut self, channel: &Id) -> Option<Cmd> {
        let state = self.channels.get_mut(channel)?;
        let timeline = self.timelines.get(channel);
        if timeline.is_some_and(|timeline| timeline.detached) {
            return None;
        }
        let sent = timeline.and_then(|timeline| {
            let mut newest = timeline.messages.iter().rev();
            newest.find(|message| message.delivery == Delivery::Sent)
        });
        let newest = sent.map_or(state.latest, |message| message.ts);
        if state.last_read >= newest && !state.has_unreads && state.mentions == 0 {
            return None;
        }
        state.last_read = state.last_read.max(newest);
        state.has_unreads = false;
        state.mentions = 0;
        self.sidebar_version += 1;
        self.marking.insert(channel.clone(), newest);
        Some(Cmd::Mark {
            channel: channel.clone(),
            ts: newest,
        })
    }

    /// Marks a conversation read that may not be loaded.
    pub fn mark_channel_read(&mut self, channel: &Id) -> Option<Cmd> {
        if let Some(cmd) = self.mark_read(channel) {
            return Some(cmd);
        }
        let state = self.channels.get_mut(channel)?;
        state.last_read = state.last_read.max(state.latest);
        state.has_unreads = false;
        state.mentions = 0;
        self.sidebar_version += 1;
        let ts = state.last_read;
        (!ts.is_zero()).then(|| {
            self.marking.insert(channel.clone(), ts);
            Cmd::Mark {
                channel: channel.clone(),
                ts,
            }
        })
    }

    /// Whether the user is an admin of the workspace, from either `client.init` or `users.info`.
    pub fn is_admin(&self) -> bool {
        self.workspace_admin || self.user(&self.me).is_some_and(|me| me.is_admin)
    }

    /// One of the user's settings in Slack, by Slack's name.
    pub fn pref(&self, name: &str) -> &Value {
        self.settings.get(name).unwrap_or(&Value::Null)
    }

    /// Whether a setting is on. Slack sends some as text or numbers.
    pub fn pref_on(&self, name: &str, default: bool) -> bool {
        match self.pref(name) {
            Value::Bool(on) => *on,
            Value::Number(number) => number.as_f64() != Some(0.0),
            Value::String(text) => match text.as_str() {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => default,
            },
            _ => default,
        }
    }

    /// A setting that is one of several words.
    pub fn pref_text(&self, name: &str) -> &str {
        self.pref(name).as_str().unwrap_or_default()
    }

    /// Changes one of the user's settings in Slack.
    pub fn set_pref(&mut self, name: &'static str, value: impl Into<Value>) -> Cmd {
        let value = value.into();
        let sent = match &value {
            Value::String(text) => text.clone(),
            value => value.to_string(),
        };
        self.chosen.add(&Id::default(), name, value.clone());
        self.put_pref(name.to_owned(), value);
        Cmd::Pref { name, value: sent }
    }

    fn put_pref(&mut self, name: String, value: Value) {
        self.prefs.set(&name, &value);
        self.settings.insert(name, value);
        // Settings change names, times and the order of the sidebar. They change so rarely that
        // everything can draw again.
        self.names_version += 1;
        self.order_version += 1;
        self.sidebar_version += 1;
    }

    /// The skin tone of the emoji that the user picks, from 2 to 6. 1 has none.
    pub fn set_skin_tone(&mut self, tone: u8) -> Cmd {
        self.skin_tone = tone;
        Cmd::Pref {
            name: "preferred_skin_tone",
            value: if tone > 1 {
                tone.to_string()
            } else {
                String::new()
            },
        }
    }

    /// Marks a conversation unread from one message on.
    pub fn mark_unread(&mut self, channel: &Id, ts: Ts) -> Option<Cmd> {
        let state = self.channels.get_mut(channel)?;
        state.last_read = Ts(ts.0.saturating_sub(1));
        state.has_unreads = true;
        let ts = state.last_read;
        self.sidebar_version += 1;
        self.marking.insert(channel.clone(), ts);
        Some(Cmd::Mark {
            channel: channel.clone(),
            ts,
        })
    }

    /// Marks a thread unread from one reply on.
    pub fn mark_thread_unread(&mut self, channel: &Id, root: Ts, ts: Ts) -> Option<Cmd> {
        self.message(channel, root)?;
        let read = Ts(ts.0.saturating_sub(1));
        self.edit(channel, root, |message| message.last_read = Some(read));
        for thread in &mut self.threads {
            if thread.channel == *channel && thread.root.ts == root {
                let newer = |message: &&Arc<Message>| message.ts > read;
                thread.unread = thread.replies.iter().filter(newer).count() as u32;
            }
        }
        self.threads_unread = true;
        let message = self.message(channel, root).cloned();
        let latest = message.as_ref().and_then(|message| message.latest_reply);
        self.unread_threads.read(channel, root, read);
        self.unread_threads.arrived(
            channel,
            UnreadThread {
                root,
                latest: latest.unwrap_or(ts).max(ts),
                mentions: 0,
                message,
            },
        );
        self.sidebar_version += 1;
        Some(Cmd::MarkThread {
            channel: channel.clone(),
            root,
            ts: read,
            read: false,
        })
    }

    pub fn has_older_threads(&self) -> bool {
        self.threads_more
    }

    /// The next page of the threads that the user follows.
    pub fn load_older_threads(&mut self) -> Option<Cmd> {
        let last = self.threads.last().filter(|_| self.threads_more)?;
        let before = last.root.latest_reply.unwrap_or(last.root.ts);
        self.threads_more = false;
        Some(Cmd::Threads {
            before: Some(before),
        })
    }

    /// Marks a thread read that may not be loaded, from its row in the sidebar.
    pub fn mark_unread_thread_read(&mut self, channel: &Id, root: Ts) -> Option<Cmd> {
        let latest = self.unread_threads.get(channel, root)?.latest;
        self.edit(channel, root, |message| message.last_read = Some(latest));
        for thread in &mut self.threads {
            if thread.channel == *channel && thread.root.ts == root {
                thread.unread = 0;
            }
        }
        self.unread_threads.read(channel, root, latest);
        self.threads_unread = !self.unread_threads.is_empty();
        self.sidebar_version += 1;
        Some(Cmd::MarkThread {
            channel: channel.clone(),
            root,
            ts: latest,
            read: true,
        })
    }

    pub fn mark_thread_read(&mut self, channel: &Id, root: Ts) -> Option<Cmd> {
        let timeline = self.replies.get(&(channel.clone(), root));
        let timeline = timeline.filter(|timeline| timeline.load == Load::Ready);
        let (first, newest) = match timeline {
            Some(timeline) => {
                let (first, last) = (timeline.messages.first()?, timeline.messages.last()?.ts);
                (first, first.latest_reply.map_or(last, |ts| ts.max(last)))
            }
            // The page of all threads has the newest replies of each.
            None => {
                let mut threads = self.threads.iter();
                let thread = threads.find(|t| t.channel == *channel && t.root.ts == root)?;
                (&thread.root, thread.replies.last()?.ts)
            }
        };
        let listed = self.unread_threads.get(channel, root).is_some();
        let new = first.subscribed && first.last_read.is_none_or(|ts| ts < newest);
        if first.ts != root || !new && !listed {
            return None;
        }
        self.edit(channel, root, |message| message.last_read = Some(newest));
        self.unread_threads.read(channel, root, newest);
        for thread in &mut self.threads {
            if thread.channel == *channel && thread.root.ts == root {
                thread.unread = 0;
            }
        }
        self.threads_unread = self.threads.iter().any(|thread| thread.unread > 0);
        self.sidebar_version += 1;
        Some(Cmd::MarkThread {
            channel: channel.clone(),
            root,
            ts: newest,
            read: true,
        })
    }

    /// Pins a message for everyone in the conversation, or takes the pin away.
    pub fn pin(&mut self, channel: &Id, ts: Ts, on: bool) -> Cmd {
        let me = self.me.clone();
        self.edit(channel, ts, |message| {
            message.pinned_by = on.then(|| me.clone());
        });
        Cmd::Pin {
            channel: channel.clone(),
            ts,
            on,
        }
    }

    /// Keeps a message for later, or lets it go.
    pub fn save_for_later(&mut self, channel: &Id, ts: Ts, on: bool) -> Cmd {
        self.edit(channel, ts, |message| {
            message.saved = on;
            message.due = None;
        });
        Cmd::SaveForLater {
            channel: channel.clone(),
            ts,
            on,
        }
    }

    /// Makes a to-do of a message, or ends one.
    pub fn set_todo(&mut self, channel: &Id, ts: Ts, change: Todo) -> Cmd {
        let known = self
            .message(channel, ts)
            .is_some_and(|message| message.saved);
        self.edit(channel, ts, |message| {
            message.saved = matches!(change, Todo::Add(_) | Todo::Keep);
            message.due = change.due();
            if let Some(due) = message.due {
                message.kept_at = Some(due);
            }
        });
        Cmd::Todo {
            channel: channel.clone(),
            ts,
            change,
            known,
        }
    }

    /// Takes over what became of a message that the user keeps, which another place changed.
    pub fn know_saved(&mut self, channel: &Id, ts: Ts, saved: bool, due: Option<i64>, kept: i64) {
        let known = self.message(channel, ts);
        let same = |message: &Arc<Message>| message.saved == saved && message.due == due;
        if known.is_none_or(same) {
            return;
        }
        self.edit(channel, ts, |message| {
            message.saved = saved;
            message.due = due;
            message.kept_at = Some(kept);
        });
    }

    /// Keeps a message for later and reminds the user at a time, in Unix seconds.
    pub fn remind(&mut self, channel: &Id, ts: Ts, at: i64) -> Cmd {
        let known = self
            .message(channel, ts)
            .is_some_and(|message| message.saved);
        self.edit(channel, ts, |message| {
            message.saved = true;
            message.due = Some(at);
        });
        Cmd::Remind {
            channel: channel.clone(),
            ts,
            at,
            known,
        }
    }

    /// Takes the preview of a link away from the user's own message.
    pub fn remove_attachment(&mut self, channel: &Id, ts: Ts, id: u32) -> Cmd {
        self.edit(channel, ts, |message| {
            message.attachments.retain(|attachment| attachment.id != id);
        });
        Cmd::RemoveAttachment {
            channel: channel.clone(),
            ts,
            id,
        }
    }

    /// Says in the messages with a file that somebody deleted it.
    fn lose_file(&mut self, id: &Id) {
        let revision = self.next_revision();
        let timelines = self.timelines.values_mut().chain(self.replies.values_mut());
        for timeline in timelines {
            for message in &mut timeline.messages {
                if message.files.iter().all(|file| file.id != *id) {
                    continue;
                }
                let message = Arc::make_mut(message);
                let gone = message.files.iter_mut().filter(|file| file.id == *id);
                gone.for_each(|file| file.mode = "tombstone".into());
                message.revision = revision;
                timeline.version += 1;
            }
        }
    }

    /// Takes a file out of a message. The file itself stays.
    pub fn remove_file(&mut self, channel: &Id, ts: Ts, id: &Id) {
        self.edit(channel, ts, |message| {
            message.files.retain(|file| file.id != *id)
        });
    }

    /// Follows or leaves a thread.
    pub fn follow(&mut self, channel: &Id, root: Ts, on: bool) -> Cmd {
        self.edit(channel, root, |message| message.subscribed = on);
        if !on {
            self.unread_threads.forget(channel, root);
            self.sidebar_version += 1;
            self.threads
                .retain(|thread| thread.channel != *channel || thread.root.ts != root);
        }
        Cmd::Follow {
            channel: channel.clone(),
            root,
            on,
        }
    }

    // ---- what Slack reports ----

    pub fn apply(&mut self, event: Event, now: Instant) {
        match event {
            Event::Boot(boot) => self.boot(*boot, false),
            Event::BootAgain(boot) => {
                // The first answer may be on its way still.
                if self.booted {
                    self.boot(*boot, true);
                }
            }
            Event::MarkEnded { channel, ts } => {
                if self.marking.get(&channel) == Some(&ts) {
                    self.marking.remove(&channel);
                }
            }
            Event::Connected { first } => {
                self.connected = true;
                trace::measure("socket_open", 1.0);
                // What the socket missed never comes.
                self.chosen.0.clear();
                self.uncounted = Some(FxHashMap::default());
                if !first {
                    self.linked.retain(|_, linked| linked.is_some());
                    for timeline in self.timelines.values_mut().chain(self.replies.values_mut()) {
                        timeline.stale = true;
                        timeline.version += u64::from(timeline.page_error.take().is_some());
                        timeline.asked_before = timeline.loading_older || timeline.loading_newer;
                    }
                }
            }
            Event::Disconnected { .. } => {
                self.connected = false;
                trace::measure("socket_open", 0.0);
            }
            Event::Nobody(ids) => {
                trace::measure("people_not_found", ids.len() as f64);
                self.nobody.extend(ids);
                self.names_version += 1;
            }
            Event::EmojiGone { names, new } => {
                for name in names {
                    self.emoji.remove(&name);
                }
                self.emoji.extend(new);
                self.names_version += 1;
            }
            Event::Emoji(emoji) => {
                for (name, value) in emoji {
                    if self.emoji.get(&name) != Some(&value) {
                        self.emoji.insert(name, value);
                        self.names_version += 1;
                    }
                }
            }
            Event::EmojiPage(next) => {
                // A page that brought nothing new ends the list too.
                let known = matches!(self.emoji_pages, Pages::Loading(before) if before == self.emoji.len());
                self.emoji_pages = match next {
                    Some(next) if !known => Pages::Next(next),
                    _ => Pages::All,
                };
            }
            Event::MemberCount { channel, count } => {
                if let Some(channel) = self.channels.get_mut(&channel)
                    && channel.members != Some(count)
                {
                    channel.members = Some(count);
                    self.detail_version += 1;
                }
            }
            Event::Users(users) => {
                for user in users {
                    self.put_user(user);
                }
            }
            Event::Files(files) => {
                for file in files {
                    self.put_file(file);
                }
            }
            Event::Company(company) => {
                self.companies.insert(company.id.clone(), company);
                self.names_version += 1;
            }
            Event::Channel(channel) => self.put_channel(*channel),
            Event::Channels(channels) => {
                for channel in channels {
                    self.put_channel(channel);
                }
            }
            Event::Sections(sections) => {
                self.sections = sections;
                self.keep_chosen(now, |_, name| name == SECTION);
                self.order_version += 1;
                self.sidebar_version += 1;
            }
            Event::Unmoved(channel) => {
                self.chosen.0.remove(&(channel, SECTION.to_owned()));
            }
            Event::Muted(muted) => {
                self.muted = muted.into_iter().collect();
                self.keep_chosen(now, |_, name| name == "muted");
                self.sidebar_version += 1;
            }
            Event::NotifyPrefs(prefs) => {
                self.muted = prefs.muted.into_iter().collect();
                self.channel_prefs = prefs.channels;
                let global = Vec::from_iter(prefs.global.keys().cloned());
                self.settings.extend(prefs.global);
                self.keep_chosen(now, |channel, name| {
                    (!channel.is_empty() && name != SECTION)
                        || global.iter().any(|known| known == name)
                });
                self.sidebar_version += 1;
            }
            Event::Pref(name, value) => {
                let newer = self.chosen.newer(&Id::default(), &name, &value, now);
                self.put_pref(name, newer.unwrap_or(value));
            }
            Event::ChannelGone(id) => {
                if let Some(channel) = self.channels.get_mut(&id) {
                    if channel.is_dm() {
                        channel.is_open = false;
                    } else {
                        channel.is_member = false;
                    }
                }
                self.order_version += 1;
                self.sidebar_version += 1;
            }
            Event::ChannelNews(id, news) => {
                if let Some(channel) = self.channels.get_mut(&id) {
                    match news {
                        ChannelNews::Renamed(name) => {
                            channel.name = name;
                            channel.is_named = channel.kind == ChannelKind::Mpim;
                        }
                        ChannelNews::Archived => channel.is_archived = true,
                        ChannelNews::Unarchived { by } => {
                            channel.is_archived = false;
                            channel.is_member |= by.as_ref() == Some(&self.me);
                        }
                        ChannelNews::Opened => channel.is_open = true,
                    }
                    self.names_version += 1;
                    self.detail_version += 1;
                    self.order_version += 1;
                    self.sidebar_version += 1;
                }
            }
            Event::ThreadsState(state) => {
                self.count_threads(state);
                self.sidebar_version += 1;
            }
            Event::Counts(counts) => self.count(counts),
            Event::Members { channel, users } => {
                self.members.insert(channel, users);
            }
            Event::History {
                channel,
                messages,
                has_more,
                before,
                after,
                around,
            } => self.history(channel, messages, has_more, before, after, around),
            Event::HistoryFailed { channel, error } => {
                if let Some(timeline) = self.timelines.get_mut(&channel) {
                    let asked_before = std::mem::take(&mut timeline.asked_before);
                    if (timeline.loading_older || timeline.loading_newer) && !asked_before {
                        timeline.page_error = Some(error.clone());
                    }
                    timeline.loading_older = false;
                    timeline.loading_newer = false;
                    timeline.version += 1;
                    // The messages that are here may have a gap after them now.
                    timeline.stale = true;
                    if timeline.load == Load::Loading {
                        timeline.load = Load::Failed(error);
                    }
                }
            }
            Event::Thread {
                channel,
                root,
                part,
                messages,
                older,
                newer,
            } => {
                let messages = self.number(messages);
                let timeline = self.replies.entry((channel, root)).or_default();
                timeline.add_part(root, part, messages, older, newer);
            }
            Event::ThreadFailed {
                channel,
                root,
                part,
                error,
            } => {
                if let Some(timeline) = self.replies.get_mut(&(channel, root)) {
                    match part {
                        Part::Before(_) | Part::After(_) => {
                            timeline.page_error = Some(error);
                            timeline.loading_older = false;
                            timeline.loading_newer = false;
                        }
                        _ if timeline.part != Some(part) => {}
                        _ => {
                            timeline.asking = false;
                            timeline.load = Load::Failed(error);
                        }
                    }
                    timeline.version += 1;
                }
            }
            Event::Threads {
                mut threads,
                first,
                has_more,
            } => {
                for thread in &mut threads {
                    thread.root = self.numbered(thread.root.clone());
                    thread.replies = self.number(std::mem::take(&mut thread.replies));
                }
                if first {
                    self.threads.clear();
                }
                let known = |new: &ThreadPreview| {
                    let same =
                        |t: &ThreadPreview| t.channel == new.channel && t.root.ts == new.root.ts;
                    self.threads.iter().any(same)
                };
                threads.retain(|thread| !known(thread));
                // A page that brings nothing new would come again and again.
                self.threads_more = has_more && !threads.is_empty();
                self.threads.append(&mut threads);
                self.threads_unread = self.threads.iter().any(|thread| thread.unread > 0);
                self.threads_loaded = true;
                self.sidebar_version += 1;
            }
            Event::Previews(previews) => {
                for (channel, message) in previews {
                    let message = self.numbered(message);
                    self.previews.insert(channel, message);
                }
            }
            Event::Message { channel, message } => self.receive(&channel, message),
            Event::Changed { channel, message } => self.change(&channel, message),
            Event::Deleted { channel, ts } => self.delete(&channel, ts),
            Event::Reaction {
                channel,
                ts,
                name,
                user,
                added,
            } => self.react(&channel, ts, &name, &user, added),
            Event::Locked {
                channel,
                ts,
                locked,
            } => {
                self.edit(&channel, ts, |message| message.locked = locked);
            }
            Event::Pinned { channel, ts, by } => {
                self.edit(&channel, ts, |message| message.pinned_by.clone_from(&by));
            }
            Event::Typing {
                channel,
                thread,
                user,
            } => {
                if user == self.me {
                    return;
                }
                self.typing.retain(|typist| {
                    typist.user != user || typist.channel != channel || typist.thread != thread
                });
                self.typing.push(Typist {
                    channel,
                    thread,
                    user,
                    until: now + TYPING_LASTS,
                });
            }
            Event::Presence { users, active } => {
                for user in users {
                    if active {
                        self.active.insert(user);
                    } else {
                        self.active.remove(&user);
                    }
                }
                self.sidebar_version += 1;
            }
            Event::Marked {
                channel,
                ts,
                mentions,
                unread,
            } => {
                if let Some(channel) = self.channels.get_mut(&channel) {
                    channel.last_read = ts;
                    channel.has_unreads = unread || channel.latest > ts;
                    if let Some(mentions) = mentions.or((!channel.has_unreads).then_some(0)) {
                        channel.mentions = mentions;
                    }
                    self.sidebar_version += 1;
                }
            }
            Event::ThreadMarked { channel, root, ts } => {
                self.edit(&channel, root, |message| message.last_read = Some(ts));
                self.unread_threads.read(&channel, root, ts);
                self.sidebar_version += 1;
            }
            Event::ThreadSubscribed {
                channel,
                root,
                on,
                last_read,
            } => {
                self.edit(&channel, root, |message| {
                    message.subscribed = on;
                    message.last_read = message.last_read.max(last_read);
                });
                if !on {
                    self.unread_threads.forget(&channel, root);
                    self.sidebar_version += 1;
                }
            }
            Event::Joined {
                channel,
                user,
                joined,
            } => {
                if let Some(state) = self.channels.get_mut(&channel)
                    && let Some(count) = &mut state.members
                {
                    *count = if joined {
                        *count + 1
                    } else {
                        count.saturating_sub(1)
                    };
                }
                if let Some(members) = self.members.get_mut(&channel) {
                    members.retain(|member| *member != user);
                    if joined {
                        members.push(user);
                    }
                }
            }
            Event::Sent {
                channel,
                thread,
                client_msg_id,
                result,
            } => match result {
                Ok(message) => {
                    self.unsent.remove(&client_msg_id);
                    self.forget_pending(&channel, thread, &client_msg_id);
                    self.place(&channel, message, true);
                }
                Err(_) => {
                    let revision = self.next_revision();
                    let fail = |timeline: &mut Timeline| {
                        let all = timeline.messages.iter_mut().chain(&mut timeline.late);
                        for message in all {
                            if message.delivery == Delivery::Sending
                                && message.client_msg_id.as_deref() == Some(&client_msg_id)
                            {
                                let message = Arc::make_mut(message);
                                message.delivery = Delivery::Failed;
                                message.revision = revision;
                                timeline.version += 1;
                            }
                        }
                    };
                    self.timelines.get_mut(&channel).map(fail);
                    if let Some(root) = thread {
                        self.replies.get_mut(&(channel, root)).map(fail);
                    }
                }
            },
            Event::Usergroups(groups) => {
                for group in groups {
                    let known = self
                        .usergroups
                        .iter_mut()
                        .find(|known| known.id == group.id);
                    match known {
                        Some(known) => {
                            let members = std::mem::take(&mut known.members);
                            *known = group;
                            if known.members.is_empty() {
                                known.members = members;
                            }
                        }
                        None => self.usergroups.push(group),
                    }
                }
                self.names_version += 1;
            }
            Event::Commands(commands, actions) => {
                self.commands = commands;
                self.app_actions = actions;
            }
            Event::SkinTone(tone) => self.skin_tone = tone,
            Event::EmojiUse(used) => self.emoji_use = used,
            Event::Drafts(drafts) => {
                self.drafts = drafts;
                self.drafts.sort_by(|a, b| b.updated.cmp(&a.updated));
            }
            Event::Draft(draft) | Event::DraftBack(draft) => {
                self.drafts.retain(|known| known.id != draft.id);
                self.drafts.insert(0, *draft);
            }
            Event::DraftGone(id) => self.drafts.retain(|draft| draft.id != id),
            Event::Huddles(huddles) => {
                self.huddles = huddles
                    .into_iter()
                    .map(|huddle| (huddle.channel.clone(), huddle))
                    .collect();
                self.sidebar_version += 1;
            }
            Event::Huddle { huddle, .. } => {
                if huddle.is_open() {
                    self.huddles.insert(huddle.channel.clone(), *huddle);
                } else if self
                    .huddle(&huddle.channel)
                    .is_some_and(|open| open.id == huddle.id)
                {
                    self.huddles.remove(&huddle.channel);
                }
                self.sidebar_version += 1;
            }
            Event::SignedOut(_)
            | Event::Session(_)
            | Event::HuddleEntry { .. }
            | Event::HuddleInvite { .. }
            | Event::HuddleInviteGone(_)
            | Event::Upload { .. }
            | Event::Notice(_)
            | Event::Search { .. }
            | Event::View { .. }
            | Event::DmOpened(_)
            | Event::Canvas(_)
            | Event::CanvasFailed { .. }
            | Event::FileChanged(_)
            | Event::Failed { .. }
            | Event::Called { .. }
            | Event::Fetched { .. } => {}
            Event::FileGone(id) => self.lose_file(&id),
            Event::Other { kind, value } => {
                if kind == "manual_presence_change" {
                    self.is_away = value["presence"] == "away";
                }
            }
        }
    }

    fn count_threads(&mut self, threads: ThreadsState) {
        self.threads_unread = threads.unread;
        self.thread_mentions = threads.mentions;
        if let Some(counts) = threads.by_channel {
            self.unread_threads.count(counts);
        }
    }

    /// `counted` where no other counts are on their way.
    fn boot(&mut self, boot: Boot, counted: bool) {
        self.me = boot.me;
        self.team = boot.team;
        self.is_away = boot.is_away;
        self.workspace_admin = boot.workspace_admin;
        if let Some(sections) = boot.sections {
            self.sections = sections;
        }
        self.muted = boot.muted.into_iter().collect();
        self.channel_prefs = boot.channel_prefs;
        self.skin_tone = boot.skin_tone;
        for (name, value) in boot.settings {
            self.put_pref(name, value);
        }
        if let Some(threads) = boot.threads {
            self.count_threads(threads);
        }
        self.booted = true;
        // The list is complete, so a channel from an old snapshot that is not in it was left.
        for channel in self.channels.values_mut() {
            channel.is_member = false;
        }
        for channel in boot.channels {
            self.put_channel(channel);
        }
        for user in boot.users {
            self.put_user(user);
        }
        // The socket can open before the list is here. It asked for counts of its own, which are
        // still on their way.
        let uncounted = self.uncounted.clone().filter(|_| !counted);
        if let Some(counts) = boot.counts {
            self.count(counts);
            self.uncounted = uncounted;
        }
        self.names_version += 1;
        self.order_version += 1;
    }

    fn put_user(&mut self, mut user: User) {
        self.stale_users.remove(&user.id);
        let known = self.users.get(&user.id);
        if let Some(known) = known {
            if user.color.is_empty() {
                user.color.clone_from(&known.color);
            }
            // Slack shows people their own address only in some answers.
            if user.id == self.me && user.email.is_empty() {
                user.email.clone_from(&known.email);
            }
        }
        if known.is_some_and(|known| **known == user) {
            return;
        }
        // The conversation with an app is in another section.
        if user.is_bot && !known.is_some_and(|known| known.is_bot) {
            self.order_version += 1;
        }
        self.list_user(&user);
        self.users.insert(user.id.clone(), Arc::new(user));
        self.names_version += 1;
        self.sidebar_version += 1;
    }

    /// Puts a file's full record in every message that has only a placeholder for it.
    fn put_file(&mut self, file: File) {
        let revision = self.next_revision();
        let changed = |message: &mut Arc<Message>| {
            if !message.files.iter().any(|known| known.id == file.id) {
                return false;
            }
            let message = Arc::make_mut(message);
            for known in &mut message.files {
                if known.id == file.id {
                    known.clone_from(&file);
                }
            }
            message.revision = revision;
            true
        };
        for timeline in self.timelines.values_mut().chain(self.replies.values_mut()) {
            let mut moved = false;
            for message in timeline.messages.iter_mut().chain(timeline.late.iter_mut()) {
                moved |= changed(message);
            }
            timeline.version += u64::from(moved);
        }
        for message in self
            .previews
            .values_mut()
            .chain(self.linked.values_mut().flatten())
            .chain(self.found.values_mut())
            .chain(self.unread_threads.messages_mut())
        {
            changed(message);
        }
        for thread in &mut self.threads {
            changed(&mut thread.root);
            for reply in &mut thread.replies {
                changed(reply);
            }
        }
    }

    /// Grows when anything about a channel changes, except its messages and unread marks.
    pub fn channels_version(&self) -> u64 {
        self.order_version + self.detail_version
    }

    fn put_channel(&mut self, mut channel: Channel) {
        let moves;
        if let Some(known) = self.channels.get(&channel.id) {
            // Lists and join events do not carry the read state.
            channel.last_read = channel.last_read.max(known.last_read);
            channel.latest = channel.latest.max(known.latest);
            channel.has_unreads |= known.has_unreads;
            channel.mentions = channel.mentions.max(known.mentions);
            channel.complete(known);
            // Sorting thousands of channels takes long, and a new topic moves none of them.
            let place = |channel: &Channel| {
                let marks = (channel.latest, channel.has_unreads, channel.mentions);
                let kind = (channel.kind, channel.is_external, channel.is_hidden);
                let mine = (channel.is_member, channel.is_open, channel.is_archived);
                (marks, kind, mine)
            };
            moves = place(known) != place(&channel)
                || known.name != channel.name
                || known.user != channel.user;
        } else {
            // Messages that name it show its ID or nothing until now.
            self.names_version += 1;
            moves = channel.is_member || channel.is_open;
        }
        channel.unsaid = Unsaid::default();
        self.channels.insert(channel.id.clone(), channel);
        self.detail_version += 1;
        self.order_version += u64::from(moves);
        self.sidebar_version += u64::from(moves);
    }

    fn count(&mut self, counts: Vec<crate::model::Count>) {
        let uncounted = self.uncounted.take().unwrap_or_default();
        for mut count in counts {
            if let Some(channel) = self.channels.get_mut(&count.id) {
                if let Some(read) = self.marking.get(&count.id) {
                    count.last_read = *read;
                    count.has_unreads = count.latest > *read;
                    if !count.has_unreads {
                        count.mention_count = 0;
                    }
                }
                // The socket was faster than this answer, which misses the newest messages.
                if let Some(new) = uncounted.get(&count.id)
                    && channel.latest > count.latest
                {
                    if channel.last_read <= count.last_read {
                        let new = new.iter().filter(|ts| **ts > count.latest).count();
                        channel.last_read = count.last_read;
                        channel.mentions = count.mention_count + new as u32;
                        channel.has_unreads |= count.has_unreads;
                    }
                    continue;
                }
                if count.latest > channel.latest {
                    self.counted.insert(count.id, count.latest);
                }
                channel.last_read = count.last_read;
                channel.latest = channel.latest.max(count.latest);
                channel.mentions = count.mention_count;
                channel.has_unreads = count.has_unreads;
            }
        }
        self.order_version += 1;
        self.sidebar_version += 1;
    }

    fn next_revision(&mut self) -> u64 {
        self.revision += 1;
        self.revision
    }

    fn numbered(&mut self, mut message: Arc<Message>) -> Arc<Message> {
        // The engine keeps no copy, so this almost never clones.
        Arc::make_mut(&mut message).revision = self.next_revision();
        message
    }

    fn number(&mut self, messages: Vec<Arc<Message>>) -> Vec<Arc<Message>> {
        messages
            .into_iter()
            .map(|message| self.numbered(message))
            .collect()
    }

    fn history(
        &mut self,
        channel: Id,
        messages: Vec<Arc<Message>>,
        has_more: bool,
        before: Option<Ts>,
        after: Option<Ts>,
        around: Option<Ts>,
    ) {
        let messages = self.number(messages);
        let timeline = self.timelines.entry(channel).or_default();
        // The user may have jumped elsewhere while a page loaded. Then it does not belong here.
        if let Some(before) = before {
            timeline.loading_older = false;
            if timeline.first_sent() == Some(before) {
                timeline.has_more = has_more;
                timeline.messages.splice(..0, messages);
                // A message that Slack never got can be older than all of these.
                timeline.messages.sort_by_key(|message| message.ts);
                timeline.version += 1;
            }
        } else if let Some(after) = after {
            timeline.loading_newer = false;
            if timeline.detached && timeline.messages.last().is_some_and(|m| m.ts == after) {
                timeline.messages.extend(messages);
                timeline.detached = has_more;
                timeline.version += 1;
            }
        } else if around.is_some() {
            timeline.replace(messages, has_more);
        } else {
            timeline.merge_newest(messages, has_more);
            timeline.asking = false;
            timeline.late.clear();
        }
        timeline.load = Load::Ready;
    }

    /// Puts a message into the conversation and thread it belongs to.
    fn place(&mut self, channel: &Id, message: Arc<Message>, always: bool) {
        let message = self.numbered(message);
        let own = (message.delivery == Delivery::Sending).then_some(message.ts);
        if (!message.is_reply() || message.is_broadcast())
            && let Some(timeline) = self.timelines.get_mut(channel)
            && (always || timeline.load != Load::Empty)
        {
            let sent = message.delivery == Delivery::Sent;
            timeline.own = own.or(timeline.own);
            if timeline.asking || (timeline.detached && !sent) {
                timeline.late.push(message.clone());
            }
            if !timeline.detached {
                timeline.put(message.clone());
            }
        }
        let Some(root) = message.thread_ts.filter(|root| *root != message.ts) else {
            return;
        };
        for thread in &mut self.threads {
            if thread.channel == *channel
                && thread.root.ts == root
                && thread
                    .replies
                    .last()
                    .is_none_or(|last| last.ts < message.ts)
            {
                thread.unread += u32::from(message.user.as_ref() != Some(&self.me));
                thread.replies.push(message.clone());
            }
        }
        if let Some(timeline) = self.replies.get_mut(&(channel.clone(), root)) {
            timeline.own = own.or(timeline.own);
            if timeline.asking || timeline.detached {
                timeline.late.push(message.clone());
            }
            if !timeline.detached {
                timeline.put(message);
            }
        }
    }

    fn receive(&mut self, channel: &Id, message: Arc<Message>) {
        self.typing.retain(|typist| {
            message.user.as_ref() != Some(&typist.user) || typist.channel != *channel
        });
        if let Some(id) = &message.client_msg_id {
            self.forget_pending(channel, message.thread_ts, id);
        }
        let by_time = self.sorts_by_time();
        let mine = message.user.as_ref() == Some(&self.me);
        let mentions = !message.ephemeral && self.mentions_me(channel, &message);
        let shows = !message.is_reply() || message.is_broadcast();
        if shows && let Some(state) = self.channels.get_mut(channel) {
            if message.ts > state.latest {
                state.latest = message.ts;
                // The newest conversation goes first.
                self.order_version += u64::from(state.is_dm() || by_time);
            }
            state.is_open = true;
            // Direct messages sort by their newest message.
            self.order_version += u64::from(state.is_dm());
            if mine {
                state.last_read = state.last_read.max(message.ts);
                state.has_unreads = false;
                state.mentions = 0;
            } else if !message.is_system()
                && self.counted.get(channel).is_none_or(|ts| message.ts > *ts)
            {
                state.has_unreads = true;
                state.mentions += u32::from(mentions);
            }
            if let Some(uncounted) = &mut self.uncounted {
                let new = uncounted.entry(channel.clone()).or_default();
                new.extend((mentions && !mine).then_some(message.ts));
            }
            self.sidebar_version += 1;
        } else if !shows && !mine {
            let root = message.thread_ts.unwrap_or_default();
            let followed = self
                .message(channel, root)
                .is_some_and(|root| root.subscribed);
            if followed {
                self.threads_unread = true;
                self.sidebar_version += 1;
            }
        }
        if message.is_reply()
            && let Some(root) = message.thread_ts
        {
            let known = self.message(channel, root).cloned();
            if mine {
                self.unread_threads.read(channel, root, message.ts);
            } else if mentions || known.as_ref().is_some_and(|root| root.subscribed) {
                self.unread_threads.arrived(
                    channel,
                    UnreadThread {
                        root,
                        latest: message.ts,
                        mentions: u32::from(mentions),
                        message: known,
                    },
                );
                self.sidebar_version += 1;
            }
        }
        if shows {
            let message = self.numbered(message.clone());
            self.previews.insert(channel.clone(), message);
        }
        self.place(channel, message, false);
    }

    /// Edits every loaded copy of a message.
    fn edit(&mut self, channel: &Id, ts: Ts, mut change: impl FnMut(&mut Message)) {
        let revision = self.next_revision();
        let mut visit = |timeline: &mut Timeline| {
            if let Ok(at) = timeline.position(ts) {
                let message = Arc::make_mut(&mut timeline.messages[at]);
                change(message);
                message.revision = revision;
                timeline.version += 1;
            }
        };
        if let Some(timeline) = self.timelines.get_mut(channel) {
            visit(timeline);
        }
        for ((id, _), timeline) in &mut self.replies {
            if id == channel {
                visit(timeline);
            }
        }
        let threads = self.threads.iter_mut();
        let copies = threads
            .filter(|thread| thread.channel == *channel)
            .flat_map(|thread| std::iter::once(&mut thread.root).chain(&mut thread.replies))
            .chain(self.found.get_mut(&(channel.clone(), ts)))
            .chain(self.previews.get_mut(channel))
            .chain(
                self.unread_threads
                    .thread_mut(channel, ts)
                    .and_then(|thread| thread.message.as_mut()),
            );
        for message in copies.filter(|message| message.ts == ts) {
            let message = Arc::make_mut(message);
            change(message);
            message.revision = revision;
        }
    }

    fn change(&mut self, channel: &Id, changed: Arc<Message>) {
        self.edit(channel, changed.ts, |message| {
            let mut next = (*changed).clone();
            // A reply can replace full file records with ID-only placeholders.
            for file in &mut next.files {
                if file.file_access == "check_file_info"
                    && !file.id.is_empty()
                    && let Some(known) = message.files.iter().find(|old| old.id == file.id)
                {
                    file.clone_from(known);
                }
            }
            // Slack leaves these out of some change events.
            next.subscribed |= message.subscribed;
            if !next.saved && message.saved {
                next.saved = true;
                next.due = message.due;
                next.kept_at = message.kept_at;
            }
            next.last_read = next.last_read.max(message.last_read);
            next.edited = next.edited.or(message.edited);
            next.pinned_by = next.pinned_by.or_else(|| message.pinned_by.take());
            next.metadata = next.metadata.or_else(|| message.metadata.take());
            if next.reply_users.is_empty() {
                next.reply_users = std::mem::take(&mut message.reply_users);
            }
            // The news about reactions comes apart.
            if next.reactions.is_empty() {
                next.reactions = std::mem::take(&mut message.reactions);
            }
            next.client_msg_id = next.client_msg_id.or_else(|| message.client_msg_id.take());
            *message = next;
        });
    }

    /// Removes a message that only this device sees, as Slack does when its person deletes it.
    pub fn delete_ephemeral(&mut self, channel: &Id, ts: Ts) {
        self.delete(channel, ts);
    }

    fn delete(&mut self, channel: &Id, ts: Ts) {
        if let Some(timeline) = self.timelines.get_mut(channel) {
            timeline.remove(ts);
        }
        for ((id, _), timeline) in &mut self.replies {
            if id == channel {
                timeline.remove(ts);
            }
        }
    }

    fn react(&mut self, channel: &Id, ts: Ts, name: &str, user: &Id, added: bool) {
        self.edit(channel, ts, |message| {
            let at = message.reactions.iter().position(|r| r.name == name);
            match (at, added) {
                (Some(at), true) => {
                    let reaction = &mut message.reactions[at];
                    if !reaction.users.contains(user) {
                        reaction.users.push(user.clone());
                        reaction.count += 1;
                    }
                }
                (None, true) => message.reactions.push(Reaction {
                    name: name.to_owned(),
                    count: 1,
                    users: vec![user.clone()],
                }),
                (Some(at), false) => {
                    let reaction = &mut message.reactions[at];
                    if let Some(known) = reaction.users.iter().position(|u| u == user) {
                        reaction.users.remove(known);
                        reaction.count = reaction.count.saturating_sub(1);
                    }
                    if reaction.count == 0 {
                        message.reactions.remove(at);
                    }
                }
                (None, false) => {}
            }
        });
    }

    // ---- instant start ----

    /// A copy for the disk. Cheap: messages and users are shared, not cloned.
    pub fn snapshot(&self) -> Snapshot {
        let mut recent: Vec<(&Id, &Timeline)> = self
            .timelines
            .iter()
            .filter(|(_, timeline)| timeline.load == Load::Ready && !timeline.detached)
            .collect();
        recent.sort_unstable_by_key(|(_, timeline)| std::cmp::Reverse(timeline.used));
        let messages: Vec<_> = recent
            .into_iter()
            .take(12)
            .map(|(id, timeline)| {
                let from = timeline.messages.len().saturating_sub(60);
                let messages = timeline.messages[from..]
                    .iter()
                    .filter(|message| message.is_sent())
                    .cloned()
                    .collect();
                (id.clone(), messages)
            })
            .collect();
        let channels = self.timelines.iter();
        let threads = self
            .replies
            .iter()
            .map(|((id, _), timeline)| (id, timeline));
        let mut unsent: Vec<(Id, Arc<Message>)> = Vec::new();
        for (id, timeline) in channels.chain(threads) {
            for message in timeline.messages.iter().chain(&timeline.late) {
                // One in a thread can show in the channel, too.
                let is_new =
                    |(_, known): &(Id, Arc<Message>)| known.client_msg_id != message.client_msg_id;
                if !message.is_sent() && unsent.iter().all(is_new) {
                    unsent.push((id.clone(), message.clone()));
                }
            }
        }
        Snapshot {
            version: SNAPSHOT_VERSION,
            me: self.me.clone(),
            team: self.team.clone(),
            users: self.users.values().cloned().collect(),
            // Browsing can load thousands that the user is not in.
            channels: self
                .channels
                .values()
                .filter(|channel| channel.is_member || self.timelines.contains_key(&channel.id))
                .cloned()
                .collect(),
            sections: self.sections.clone(),
            muted: self.muted.iter().cloned().collect(),
            emoji: self.emoji.clone(),
            settings: self.settings.clone(),
            messages,
            unsent,
            unsent_attachments: self.unsent.clone(),
        }
    }

    /// Fills an empty store, so that the window has content before the network answers.
    pub fn restore(&mut self, snapshot: Snapshot) {
        if snapshot.version != SNAPSHOT_VERSION {
            return;
        }
        self.me = snapshot.me;
        self.team = snapshot.team;
        self.sections = snapshot.sections;
        self.muted = snapshot.muted.into_iter().collect();
        self.emoji = snapshot.emoji;
        for (name, value) in snapshot.settings {
            self.put_pref(name, value);
        }
        self.users = snapshot
            .users
            .into_iter()
            .map(|user| (user.id.clone(), user))
            .collect();
        self.stale_users = self.users.keys().cloned().collect();
        for user in self.users.values().cloned().collect::<Vec<_>>() {
            self.list_user(&user);
        }
        self.channels = snapshot
            .channels
            .into_iter()
            .map(|channel| (channel.id.clone(), channel))
            .collect();
        for (id, messages) in snapshot.messages {
            let messages = self.number(messages);
            self.timelines.insert(
                id,
                Timeline {
                    messages,
                    load: Load::Ready,
                    has_more: true,
                    stale: true,
                    ..Timeline::default()
                },
            );
        }
        self.unsent.extend(snapshot.unsent_attachments);
        self.put_unsent(snapshot.unsent);
        self.names_version += 1;
        self.order_version += 1;
        self.sidebar_version += 1;
    }

    /// Brings back only what Slack never got, where the network was faster than the copy.
    pub fn restore_unsent(&mut self, snapshot: Snapshot) {
        if snapshot.me == self.me && snapshot.team.id == self.team.id {
            self.unsent.extend(snapshot.unsent_attachments);
            self.put_unsent(snapshot.unsent);
        }
    }

    fn put_unsent(&mut self, unsent: Vec<(Id, Arc<Message>)>) {
        for (id, mut message) in unsent {
            Arc::make_mut(&mut message).delivery = Delivery::Failed;
            let same = |known: &Arc<Message>| known.client_msg_id == message.client_msg_id;
            let timeline = self.timelines.entry(id.clone()).or_default();
            if timeline.messages.iter().any(same) {
                continue;
            }
            if let Some(root) = message.thread_ts {
                self.replies.entry((id.clone(), root)).or_default();
            }
            self.place(&id, message, true);
        }
    }
}

/// Changes when the saved shape does. An old snapshot is then ignored, and the network fills in.
const SNAPSHOT_VERSION: u32 = 2;

#[derive(Default, Serialize, Deserialize)]
pub struct Snapshot {
    version: u32,
    me: Id,
    team: Team,
    users: Vec<Arc<User>>,
    channels: Vec<Channel>,
    sections: Vec<Section>,
    muted: Vec<Id>,
    emoji: CustomEmoji,
    #[serde(default)]
    settings: Map<String, Value>,
    messages: Vec<(Id, Vec<Arc<Message>>)>,
    /// What the user wrote and Slack never got, or never said that it did.
    #[serde(default)]
    unsent: Vec<(Id, Arc<Message>)>,
    #[serde(default)]
    unsent_attachments: FxHashMap<String, Vec<Value>>,
}

impl Snapshot {
    /// Takes what still fits from a copy that another build of Ruck wrote. The network fills in the
    /// rest, but nobody else has what the user wrote and Slack never got.
    pub fn rescue(mut value: Value) -> Self {
        fn part<T: DeserializeOwned + Default>(value: &mut Value, name: &str) -> T {
            serde_json::from_value(value[name].take()).unwrap_or_default()
        }
        fn each<T: DeserializeOwned>(value: &mut Value, name: &str) -> Vec<T> {
            let all: Vec<Value> = part(value, name);
            let fitting = |one| serde_json::from_value(one).ok();
            all.into_iter().filter_map(fitting).collect()
        }
        let value = &mut value;
        Self {
            version: part(value, "version"),
            me: part(value, "me"),
            team: part(value, "team"),
            users: each(value, "users"),
            channels: each(value, "channels"),
            sections: each(value, "sections"),
            muted: part(value, "muted"),
            emoji: part(value, "emoji"),
            settings: part(value, "settings"),
            messages: each(value, "messages"),
            unsent: each(value, "unsent"),
            unsent_attachments: part(value, "unsent_attachments"),
        }
    }
}

/// How well a query matches names that are in lowercase, one on each line. 0 is best: the whole
/// name, then the start of the first name, then the start of any word.
pub fn rank(names: &str, query: &str) -> Option<u8> {
    find_word(names, query).ok()
}

/// As [`rank`], and 4 when the text is inside a word.
pub fn rank_inside(names: &str, query: &str) -> Option<u8> {
    find_word(names, query)
        .or_else(|inside| inside.then_some(4).ok_or(()))
        .ok()
}

/// The rank of the text at the start of a word, or whether it is inside one.
fn find_word(names: &str, query: &str) -> Result<u8, bool> {
    let Some(&start) = query.as_bytes().first() else {
        return Ok(1);
    };
    let mut inside = false;
    for (at, byte) in names.bytes().enumerate() {
        if byte != start || !names.as_bytes()[at..].starts_with(query.as_bytes()) {
            continue;
        }
        let word = names[..at].chars().next_back();
        if word.is_some_and(char::is_alphanumeric) {
            inside = true;
            continue;
        }
        let end = names[at + query.len()..].chars().next();
        let whole = end.is_none_or(|c| c == '\n') && word.is_none_or(|c| c == '\n');
        return Ok(match (whole, at == 0) {
            (true, true) => 0,
            (_, true) => 1,
            (true, _) => 2,
            _ => 3,
        });
    }
    Err(inside)
}

/// Channel order: without case, and `team-2` before `team-10`.
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let number = |chars: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut value = 0u64;
                    while let Some(digit) = chars.peek().and_then(|c| c.to_digit(10)) {
                        value = value.saturating_mul(10).saturating_add(digit.into());
                        chars.next();
                    }
                    value
                };
                match number(&mut a).cmp(&number(&mut b)) {
                    Ordering::Equal => {}
                    other => return other,
                }
            }
            (Some(x), Some(y)) => {
                // Most names have plain letters, and full case rules are slow.
                let order = if x.is_ascii() && y.is_ascii() {
                    x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase())
                } else {
                    x.to_lowercase().cmp(y.to_lowercase())
                };
                match order {
                    Ordering::Equal => {}
                    other => return other,
                }
                a.next();
                b.next();
            }
        }
    }
}

/// A random UUID, which Slack uses to drop a message that is sent twice.
pub fn client_msg_id() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let random = || RandomState::new().build_hasher().finish();
    let (a, b) = (random(), random());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        (b >> 48) & 0x3fff | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

/// Whether a conversation accepts messages from people who are not in it.
pub fn can_preview(channel: &Channel) -> bool {
    channel.kind == ChannelKind::Public
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;

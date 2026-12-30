//! The background half of the client. It takes [`Cmd`]s, talks to Slack on its own threads and
//! hands decoded [`Event`]s back. The UI thread never waits for it.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, SystemTime};

use futures_util::{SinkExt, StreamExt};
use reqwest::header::HeaderValue;
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value, json};
use tokio::sync::OnceCell;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::time::{Instant, sleep, timeout};
use tokio_tungstenite::tungstenite;

use crate::body::{self, Body};
use crate::canvas::{self, Canvas, Change};
use crate::client::{Client, Error, Fetch, Fetched, FileKind, NewFile, Session};
use crate::emoji;
use crate::huddles::{Entry, Huddle};
use crate::id::{Id, Ts};
use crate::model::{
    AppAction, Boot, Channel, ChannelKind, ChannelPrefs, Command, Count, CustomEmoji, Draft,
    Extras, File, Message, SearchHit, Section, Team, ThreadPreview, ThreadsState, User, Usergroup,
    View, decode_each,
};
use crate::otel::{self, Context, Span};
use crate::{guard, report, trace};

pub const PAGE: usize = 60;
/// How many replies of a thread load at once. Nearly every thread has fewer.
pub const REPLIES: usize = 200;
const USERS_PER_CALL: usize = 100;
/// What Slack's client asks for when the user looks for an emoji.
const EMOJI_PER_CALL: u32 = 250;

/// Text the user is sending.
#[derive(Clone, Debug, Default)]
pub struct Outgoing {
    pub channel: Id,
    pub thread: Option<Ts>,
    /// Slack mrkdwn, already escaped.
    pub text: String,
    /// The same content, where the user wrote it in the message box. It says more than `text`,
    /// because mrkdwn cannot escape a `*`.
    pub body: Option<Body>,
    /// Also show a reply in the channel.
    pub broadcast: bool,
    pub client_msg_id: String,
    /// Links that get no preview, because the user took it away.
    pub without_preview: Vec<String>,
    /// GIFs, as in [`Extras`].
    pub attachments: Vec<Value>,
}

/// Where an upload's bytes come from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    Path(PathBuf),
    /// A picture from the clipboard.
    Bytes(Arc<[u8]>),
    /// Text that the user wrote, and Slack's name for its kind where that is known.
    Snippet {
        text: Arc<str>,
        kind: Option<String>,
    },
    /// A voice message.
    Clip(Arc<[u8]>),
    /// A recording of the user's name.
    Name(Arc<[u8]>),
    /// A video that was recorded here.
    Film(Arc<[u8]>),
}

impl Source {
    async fn read(self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Bytes(bytes) | Self::Clip(bytes) | Self::Name(bytes) | Self::Film(bytes) => {
                Ok(bytes.to_vec())
            }
            Self::Path(path) => tokio::fs::read(path).await,
            Self::Snippet { text, .. } => Ok(text.as_bytes().to_vec()),
        }
    }
}

/// How far an upload got.
#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    /// From 0 to 1.
    Sent(f32),
    /// The files that Slack made.
    Done(Vec<Id>),
    Failed(Error),
}

/// Which replies of a thread to load.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Start,
    Around(Ts),
    /// The newest replies.
    End,
    /// The page before a reply that is loaded.
    Before(Ts),
    /// The page after it.
    After(Ts),
}

#[derive(Debug)]
pub enum Cmd {
    /// Loads the newest page, or the page before a message.
    History {
        channel: Id,
        before: Option<Ts>,
    },
    /// Loads the page after a message, for a timeline that does not reach the newest one.
    HistoryAfter {
        channel: Id,
        after: Ts,
    },
    /// Loads the messages around one message.
    HistoryAround {
        channel: Id,
        ts: Ts,
    },
    /// Loads one part of a thread. A thread can have a million replies, and Slack asks for a pause
    /// after a few thousand, so nobody waits for all of them.
    Thread {
        channel: Id,
        root: Ts,
        part: Part,
    },
    /// Loads users, channels, user groups and companies by their IDs, and custom emoji by their
    /// names with a `:` in front.
    Find(Vec<Id>),
    /// Loads a channel again, with the number of its people.
    ChannelInfo(Id),
    CountMembers(Id),
    Members(Id),
    Threads {
        before: Option<Ts>,
    },
    /// The newest message of each direct message.
    Previews,
    Search {
        query: String,
        /// Starts at 1.
        page: u32,
        /// `score` or `timestamp`.
        sort: &'static str,
        /// `asc` or `desc`.
        direction: &'static str,
        /// Other parameters, such as `search_exclude_bots`.
        only: Vec<(&'static str, String)>,
    },
    /// Loads the people whose names match.
    FindUsers {
        query: String,
    },
    /// Loads the channels whose names match.
    FindChannels {
        query: String,
    },
    /// Loads the user groups whose names match, or the first ones of all.
    FindGroups {
        query: String,
    },
    /// Loads the custom emoji whose names match.
    FindEmoji {
        query: String,
    },
    /// Loads the next custom emoji of all, from the marker of the page before.
    MoreEmoji(Option<String>),
    Mute {
        channel: Id,
        on: bool,
    },
    /// Moves a channel between two sidebar sections.
    Move {
        channel: Id,
        from: Option<String>,
        to: Option<String>,
    },
    Sections,
    Send(Outgoing),
    Edit {
        channel: Id,
        text: String,
        body: Option<Body>,
        /// The message as it was. The store gets it back where the edit fails.
        before: Arc<Message>,
    },
    Delete {
        channel: Id,
        ts: Ts,
    },
    React {
        channel: Id,
        ts: Ts,
        name: String,
        add: bool,
    },
    Mark {
        channel: Id,
        ts: Ts,
    },
    MarkThread {
        channel: Id,
        root: Ts,
        ts: Ts,
        read: bool,
    },
    /// Pins a message to its conversation, or takes the pin away.
    Pin {
        channel: Id,
        ts: Ts,
        on: bool,
    },
    /// Keeps a message for later, or lets it go.
    SaveForLater {
        channel: Id,
        ts: Ts,
        on: bool,
    },
    /// Makes a to-do of a message, or ends one.
    Todo {
        channel: Id,
        ts: Ts,
        change: Todo,
        /// The message was kept before.
        known: bool,
    },
    /// Loads the messages that the user did not send.
    Drafts,
    /// Keeps a draft in Slack, or sends it later.
    SaveDraft(Box<Draft>),
    DropDraft(Box<Draft>),
    /// Keeps a message for later and reminds the user at a time, in Unix seconds.
    Remind {
        channel: Id,
        ts: Ts,
        at: i64,
        /// The message was kept before.
        known: bool,
    },
    /// Takes a link preview away from the user's own message.
    RemoveAttachment {
        channel: Id,
        ts: Ts,
        id: u32,
    },
    /// Follows or leaves a thread.
    Follow {
        channel: Id,
        root: Ts,
        on: bool,
    },
    Typing {
        channel: Id,
        thread: Option<Ts>,
    },
    WatchPresence(Vec<Id>),
    /// Asks for the changes that people make in a list. Slack tells nobody else.
    WatchList(Id),
    Join(Id),
    /// Leaves a channel, or takes a direct message out of the sidebar.
    Leave(Id),
    /// Changes one of the user's own settings in Slack.
    Pref {
        name: &'static str,
        value: String,
    },
    /// Loads the slash commands.
    Commands,
    /// Runs a slash command. `name` has its slash.
    Run {
        channel: Id,
        thread: Option<Ts>,
        name: String,
        /// What follows the command.
        content: Body,
        /// Comes back with the window that the app opens.
        token: String,
    },
    OpenDm(Vec<Id>),
    SetStatus {
        emoji: String,
        text: String,
        /// When Slack clears it, in Unix seconds. 0 keeps it.
        until: i64,
    },
    SetAway(bool),
    /// Sends files as one message, first the new ones. [`Event::Upload`] reports on it.
    Upload {
        id: u64,
        channel: Id,
        thread: Option<Ts>,
        comment: Body,
        /// Also show the reply in the channel.
        broadcast: bool,
        /// The name, description and content of each one.
        files: Vec<(String, String, Source)>,
        extras: Extras,
    },
    /// Any Web API method that changes something. Slack's own events bring the result, so only a
    /// failure is reported.
    Act {
        /// Completes "Could not".
        what: &'static str,
        method: &'static str,
        params: Vec<(&'static str, String)>,
        /// Loads this channel again after it.
        refresh: Option<Id>,
    },
    /// Any Web API method, for plugins and for views.
    Call {
        id: u64,
        /// A plugin chose the name of the method, so it may hold anything.
        plugin: bool,
        method: String,
        params: Vec<(String, String)>,
    },
    /// A method for the user's session, which plugins may not call.
    CallAccount {
        id: u64,
        method: &'static str,
        params: Vec<(&'static str, String)>,
    },
    /// The same as [`Cmd::Call`] with a file in the field with this name.
    CallWithFile {
        id: u64,
        method: &'static str,
        params: Vec<(String, String)>,
        field: &'static str,
        name: String,
        file: Source,
    },
    Fetch {
        id: u64,
        fetch: Fetch,
    },
    /// Loads a canvas.
    Canvas(Id),
    /// Changes a canvas, one change after the other, and loads it again.
    EditCanvas {
        canvas: Id,
        changes: Vec<Change>,
    },
    /// Deletes a file or canvas for everybody.
    DeleteFile(Id),
    /// Asks for the way into a conversation's huddle, which starts where none runs.
    JoinHuddle {
        channel: Id,
        /// The thread that a new huddle belongs to.
        thread: Option<Ts>,
    },
    /// Asks for a meeting of the user alone, for the call test. `Event::Called` has the answer.
    TryHuddles {
        id: u64,
    },
    Reconnect,
}

#[derive(Clone, Debug)]
pub enum Event {
    Boot(Box<Boot>),
    /// The same after a time without a connection.
    BootAgain(Box<Boot>),
    /// The socket is open. After the first time, history may have gaps.
    Connected {
        first: bool,
    },
    Disconnected {
        retry_in: Duration,
    },
    SignedOut(String),
    /// Slack changed what the session needs, so what is saved must follow.
    Session(Box<Session>),
    Emoji(CustomEmoji),
    /// People that Slack does not know, or does not show to this user.
    Nobody(Vec<Id>),
    /// Somebody removed custom emoji, or gave one a new name.
    EmojiGone {
        names: Vec<String>,
        new: CustomEmoji,
    },
    /// A page of all custom emoji came. This is the marker of the next one.
    EmojiPage(Option<String>),
    Users(Vec<User>),
    /// Files that the messages had only as placeholders.
    Files(Vec<File>),
    /// Another company, whose people write here.
    Company(Team),
    Channel(Box<Channel>),
    Channels(Vec<Channel>),
    ChannelGone(Id),
    /// News that names only this about a channel. It says nothing about an unknown one.
    ChannelNews(Id, ChannelNews),
    /// What is unread in all threads together.
    ThreadsState(ThreadsState),
    Sections(Vec<Section>),
    /// Slack did not move this conversation to another section.
    Unmoved(Id),
    Muted(Vec<Id>),
    Counts(Vec<Count>),
    /// Slack knows what the user read, or refused to hear it.
    MarkEnded {
        channel: Id,
        ts: Ts,
    },
    Members {
        channel: Id,
        users: Vec<Id>,
    },
    MemberCount {
        channel: Id,
        count: u32,
    },
    History {
        channel: Id,
        messages: Vec<Arc<Message>>,
        has_more: bool,
        before: Option<Ts>,
        /// Set for the page after a message.
        after: Option<Ts>,
        /// Set where the page does not end at the newest message.
        around: Option<Ts>,
    },
    HistoryFailed {
        channel: Id,
        error: Error,
    },
    Thread {
        channel: Id,
        root: Ts,
        part: Part,
        /// The first message of the thread comes with each part.
        messages: Vec<Arc<Message>>,
        /// Slack has replies between the first message and these.
        older: bool,
        /// Slack has replies after these.
        newer: bool,
    },
    ThreadFailed {
        channel: Id,
        root: Ts,
        part: Part,
        error: Error,
    },
    /// Threads that the user follows, newest first. `first` ones replace what is known.
    Threads {
        threads: Vec<ThreadPreview>,
        first: bool,
        has_more: bool,
    },
    Previews(Vec<(Id, Arc<Message>)>),
    Message {
        channel: Id,
        message: Arc<Message>,
    },
    Changed {
        channel: Id,
        message: Arc<Message>,
    },
    Deleted {
        channel: Id,
        ts: Ts,
    },
    Reaction {
        channel: Id,
        ts: Ts,
        name: String,
        user: Id,
        added: bool,
    },
    Typing {
        channel: Id,
        thread: Option<Ts>,
        user: Id,
    },
    Presence {
        users: Vec<Id>,
        active: bool,
    },
    Marked {
        channel: Id,
        ts: Ts,
        /// `None` where the news does not say.
        mentions: Option<u32>,
        unread: bool,
    },
    ThreadMarked {
        channel: Id,
        root: Ts,
        ts: Ts,
    },
    ThreadSubscribed {
        channel: Id,
        root: Ts,
        on: bool,
        last_read: Option<Ts>,
    },
    Joined {
        channel: Id,
        user: Id,
        joined: bool,
    },
    Sent {
        channel: Id,
        thread: Option<Ts>,
        client_msg_id: String,
        result: Result<Arc<Message>, Error>,
    },
    Search {
        query: String,
        page: u32,
        result: Result<Found, Error>,
    },
    DmOpened(Id),
    Usergroups(Vec<Usergroup>),
    Commands(Vec<Command>, Vec<AppAction>),
    /// An app opened a window or a home, or changed one.
    View {
        /// The token of the user's action that led to it, for a window that opens.
        token: Option<String>,
        /// The window that it lies over.
        over: Option<String>,
        id: String,
        /// Slack leaves large ones out.
        view: Option<Box<View>>,
    },
    SkinTone(u8),
    /// How often the user picked each emoji.
    EmojiUse(FxHashMap<String, u32>),
    Drafts(Vec<Draft>),
    /// Slack keeps this draft now, or keeps this change of it.
    Draft(Box<Draft>),
    /// A draft that the user deleted here stays, because another device changed it.
    DraftBack(Box<Draft>),
    /// A draft was sent or deleted.
    DraftGone(String),
    /// Another client changed one of the user's settings.
    Pref(String, Value),
    /// The settings for all notifications changed.
    NotifyPrefs(NotifyPrefs),
    Upload {
        id: u64,
        progress: Progress,
    },
    /// An answer to a slash command that only the user sees.
    Notice(String),
    /// Moderators stopped the replies to a message, or permit them again.
    Locked {
        channel: Id,
        ts: Ts,
        locked: bool,
    },
    Pinned {
        channel: Id,
        ts: Ts,
        /// `None` where the pin is gone.
        by: Option<Id>,
    },
    /// Every huddle that runs.
    Huddles(Vec<Huddle>),
    /// A huddle started, changed or ended.
    Huddle {
        huddle: Box<Huddle>,
        /// Who changed it.
        by: Option<Id>,
        /// Whether that person came in or went out, if that is what changed.
        joined: Option<bool>,
    },
    /// The answer to `Cmd::JoinHuddle`.
    HuddleEntry {
        channel: Id,
        entry: Result<Box<Entry>, Error>,
    },
    /// Somebody asks the user to come into a huddle.
    HuddleInvite {
        channel: Id,
        from: Id,
    },
    HuddleInviteGone(Id),
    Canvas(Box<Canvas>),
    CanvasFailed {
        canvas: Id,
        error: Error,
    },
    /// Someone changed a file or canvas.
    FileChanged(Id),
    FileGone(Id),
    /// Something the user asked for did not happen.
    Failed {
        what: &'static str,
        error: Error,
    },
    Called {
        id: u64,
        result: Result<Value, Error>,
    },
    Fetched {
        id: u64,
        result: Result<Fetched, Error>,
    },
    /// A socket event for lists, app dialogs, plugins and Activity, as Slack sent it.
    Other {
        kind: String,
        value: Value,
    },
}

/// One page of search results.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub hits: Vec<SearchHit>,
    /// How many there are on all pages.
    pub total: u32,
    /// How many pages there are.
    pub pages: u32,
}

pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Sends events to the UI thread and wakes it.
#[derive(Clone)]
struct Out {
    events: mpsc::Sender<(Event, Context)>,
    waker: Waker,
}

impl Out {
    fn send(&self, event: Event) {
        otel::event("event", |span| {
            span.debug("event", &event);
        });
        let event = (event, otel::current());
        // The receiver is gone only while the engine shuts down.
        if self.events.send(event).is_ok() {
            (self.waker)();
        }
    }
}

pub struct Engine {
    cmds: UnboundedSender<(Cmd, Span)>,
    events: mpsc::Receiver<(Event, Context)>,
    client: Client,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Engine {
    /// Connects in the background. `waker` runs on a network thread each time events are ready.
    pub fn start(
        session: Session,
        waker: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Error> {
        let client = Client::new(session)?;
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ruck-net")
            .enable_all()
            .build()
            .map_err(|error| Error::Network(error.to_string()))?;
        let (cmds, cmd_rx) = unbounded_channel();
        let (events, event_rx) = mpsc::channel();
        let out = Out {
            events,
            waker: Arc::new(waker),
        };
        runtime.spawn(run(client.clone(), cmd_rx, out));
        Ok(Self {
            cmds,
            events: event_rx,
            client,
            runtime: Some(runtime),
        })
    }

    pub fn send(&self, cmd: Cmd) {
        let mut span = otel::span("command");
        span.debug("command", &cmd);
        // The task ends only with the runtime, which this engine owns.
        self.cmds.send((cmd, span)).ok();
    }

    /// The next waiting event. Never blocks.
    pub fn poll(&self) -> Option<Event> {
        self.next().map(|(event, _)| event)
    }

    /// The same with the span that it belongs to.
    pub fn next(&self) -> Option<(Event, Context)> {
        self.events.try_recv().ok()
    }

    /// Waits for an event. For tests and command-line tools.
    pub fn wait(&self, limit: Duration) -> Option<Event> {
        let next = self.events.recv_timeout(limit).ok();
        next.map(|(event, _)| event)
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    /// Runs other network work, such as picture downloads, on the engine's threads.
    pub fn spawner(&self) -> Option<tokio::runtime::Handle> {
        self.runtime
            .as_ref()
            .map(|runtime| runtime.handle().clone())
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}

async fn run(client: Client, mut cmds: UnboundedReceiver<(Cmd, Span)>, out: Out) {
    let (socket_tx, socket_rx) = unbounded_channel();
    let (send_tx, send_rx) = unbounded_channel();
    let (find_tx, find_rx) = unbounded_channel();
    let (canvas_tx, canvas_rx) = unbounded_channel();
    // The socket opens beside the first requests, so nothing is missed between the two.
    otel::spawn(socket(client.clone(), socket_rx, out.clone()));
    otel::spawn(sender(client.clone(), send_rx, out.clone()));
    otel::spawn({
        let (client, out) = (client.clone(), out.clone());
        async move {
            let reason = client.session_ended().await;
            out.send(Event::SignedOut(reason.to_string()));
        }
    });
    otel::spawn({
        let (client, out) = (client.clone(), out.clone());
        async move {
            loop {
                client.changed.notified().await;
                out.send(Event::Session(Box::new(client.current())));
            }
        }
    });
    otel::spawn(finder(
        client.clone(),
        find_rx,
        socket_tx.clone(),
        out.clone(),
    ));
    otel::spawn(canvas_writer(client.clone(), canvas_rx, out.clone()));
    // The newest command for each thing that commands change.
    let mut running: FxHashMap<String, tokio::task::JoinHandle<()>> = FxHashMap::default();
    let hurry = Arc::new(tokio::sync::Notify::new());
    let span = otel::root("start");
    let first = boot(client.clone(), out.clone(), hurry.clone());
    tokio::spawn(otel::within(span.context(), async move {
        first.await;
        drop(span);
    }));
    while let Some((cmd, span)) = cmds.recv().await {
        match cmd {
            Cmd::Send(message) => {
                send_tx.send((message, span)).ok();
            }
            Cmd::Find(ids) => {
                find_tx.send((ids, span)).ok();
            }
            Cmd::Typing { channel, thread } => {
                let mut frame = json!({"type": "user_typing", "channel": channel});
                if let Some(thread) = thread {
                    frame["thread_ts"] = json!(thread);
                }
                if guard::may_type(&channel) {
                    socket_tx.send(Signal::Frame(frame)).ok();
                }
            }
            Cmd::WatchPresence(ids) => {
                socket_tx.send(Signal::Presence(ids)).ok();
            }
            Cmd::WatchList(id) => {
                socket_tx.send(Signal::List(id)).ok();
            }
            Cmd::EditCanvas { canvas, changes } => {
                canvas_tx.send((canvas, changes)).ok();
            }
            Cmd::Reconnect => {
                hurry.notify_waiters();
                socket_tx.send(Signal::Reconnect).ok();
            }
            other => {
                let (target, reads) = (other.target(), other.reads());
                let work = execute(client.clone(), other, out.clone());
                let work = otel::within(span.context(), async move {
                    work.await;
                    drop(span);
                });
                running.retain(|_, task| !task.is_finished());
                let Some(target) = target else {
                    let Some((target, before)) = reads.and_then(|it| running.remove_entry(it))
                    else {
                        otel::spawn(work);
                        continue;
                    };
                    // It waits for the changes only, and not for others that read.
                    let (ready, changed) = tokio::sync::oneshot::channel();
                    let task = otel::spawn(async move {
                        before.await.ok();
                        ready.send(()).ok();
                    });
                    running.insert(target, task);
                    otel::spawn(async move {
                        changed.await.ok();
                        work.await;
                    });
                    continue;
                };
                let before = running.remove(&target);
                let task = otel::spawn(async move {
                    if let Some(before) = before {
                        before.await.ok();
                    }
                    work.await;
                });
                running.insert(target, task);
            }
        }
    }
}

/// What happens to the to-do of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Todo {
    /// Begins one that is due at a time, in Unix seconds.
    Add(i64),
    Complete,
    /// Only keeps the message for later.
    Keep,
    /// Forgets the message.
    Clear,
}

impl Todo {
    pub(crate) fn due(self) -> Option<i64> {
        match self {
            Self::Add(at) => Some(at),
            _ => None,
        }
    }
}

impl Cmd {
    /// What the command changes. Commands for the same thing run one after the other, because the
    /// last choice of the user has to reach Slack last.
    fn target(&self) -> Option<String> {
        Some(match self {
            Self::React { channel, ts, .. }
            | Self::Pin { channel, ts, .. }
            | Self::SaveForLater { channel, ts, .. }
            | Self::Todo { channel, ts, .. }
            | Self::Remind { channel, ts, .. }
            | Self::RemoveAttachment { channel, ts, .. }
            | Self::Delete { channel, ts } => format!("message {channel} {ts}"),
            Self::Edit {
                channel, before, ..
            } => format!("message {channel} {}", before.ts),
            Self::Follow { channel, root, .. } | Self::MarkThread { channel, root, .. } => {
                format!("thread {channel} {root}")
            }
            Self::Mark { channel, .. } => format!("read {channel}"),
            Self::Mute { channel, .. } | Self::Join(channel) | Self::Leave(channel) => {
                format!("channel {channel}")
            }
            Self::Act { params, .. } => format!("channel {}", params.first()?.1),
            Self::Move { .. } => "sections".to_owned(),
            Self::Pref { .. } => "settings".to_owned(),
            Self::SetStatus { .. } | Self::SetAway(_) => "status".to_owned(),
            Self::Call { method, .. }
                if method.starts_with("files.collections.")
                    || method.starts_with("files.favorites.") =>
            {
                "file sections".to_owned()
            }
            Self::Call { method, .. }
                if method.starts_with("activity.")
                    && !["activity.feed", "activity.views"].contains(&&**method) =>
            {
                ACTIVITY.to_owned()
            }
            Self::SaveDraft(draft) | Self::DropDraft(draft) => match draft.thread {
                Some(root) => format!("drafts {} {root}", draft.channel),
                None => format!("drafts {}", draft.channel),
            },
            _ => return None,
        })
    }

    /// The target whose changes this must see. Slack would answer with the state before them.
    fn reads(&self) -> Option<&'static str> {
        matches!(self, Self::Call { method, .. } if method == "activity.feed").then_some(ACTIVITY)
    }
}

const ACTIVITY: &str = "activity";

// ---- startup ----

/// `hurry` ends the wait before the next attempt.
async fn boot(client: Client, out: Out, hurry: Arc<tokio::sync::Notify>) {
    let mut wait = Duration::from_secs(1);
    loop {
        match load_boot(&client).await {
            Ok(boot) => {
                out.send(Event::Boot(Box::new(boot)));
                break;
            }
            Err(error) if error.is_signed_out() => {
                out.send(Event::SignedOut(error.to_string()));
                return;
            }
            Err(error) => {
                out.send(Event::Failed {
                    what: "load the workspace",
                    error,
                });
                timeout(wait, hurry.notified()).await.ok();
                wait = (wait * 2).min(Duration::from_secs(30));
            }
        }
    }
    load_commands(&client, &out).await;
    load_emoji_use(client.clone(), out.clone()).await;
    if let Ok(found) = client.call("experiments.getByUser", &[]).await {
        let on = found["assignments"][MUTE_EXPERIMENT]["group"] == "on";
        out.send(Event::Pref(MUTE_EXPERIMENT.into(), on.into()));
    }
}

/// Loads what the socket missed: channels that the user joined or left, sections and settings.
/// Slack's own client asks for all of it, too.
async fn boot_again(client: Client, out: Out) {
    match load_boot(&client).await {
        Ok(boot) => {
            out.send(Event::BootAgain(Box::new(boot)));
            load_emoji_use(client, out).await;
        }
        Err(_) => refresh_counts(client, out),
    }
}

/// Turns the setting for muted conversations around.
const MUTE_EXPERIMENT: &str = "improve_mute_pref";

/// How often the user picked each emoji, in every client. It is large, so it does not come with the
/// other settings.
async fn load_emoji_use(client: Client, out: Out) {
    let params = [("prefs", "emoji_use,frecency")];
    if let Ok(found) = client.call("users.prefs.get", &params).await {
        out.send(Event::EmojiUse(emoji_use(&found["prefs"])));
    }
}

/// Slack counts everything that the user picks by its ID, and `emoji_use` is older.
fn emoji_use(prefs: &Value) -> FxHashMap<String, u32> {
    let mut out = FxHashMap::default();
    let picked = json_text(&prefs["frecency"]);
    for (id, item) in picked.as_object().into_iter().flatten() {
        // Other entries hold what the user typed before the pick.
        if let Some(name) = emoji::from_id(id).filter(|_| item["id"] == id.as_str()) {
            let count = item["count"].as_u64().unwrap_or(0) as u32;
            let most = out.entry(name).or_default();
            *most = count.max(*most);
        }
    }
    if out.is_empty() {
        let used = json_text(&prefs["emoji_use"]);
        for (name, count) in used.as_object().into_iter().flatten() {
            let name = emoji::split_tone(name).0.to_owned();
            *out.entry(name).or_default() += count.as_u64().unwrap_or(0) as u32;
        }
    }
    out
}

/// The slash commands and the shortcuts of apps.
async fn load_commands(client: &Client, out: &Out) {
    if let Ok(found) = client.call("client.appCommands", &[]).await {
        out.send(Event::Commands(
            commands(&found["commands"]),
            app_actions(&found["app_actions"]),
        ));
    }
}

const COUNT_PARAMS: [(&str, &str); 4] = [
    ("thread_counts_by_channel", "true"),
    ("org_wide_aware", "true"),
    ("include_file_channels", "true"),
    ("include_all_unreads", "true"),
];

async fn load_boot(client: &Client) -> Result<Boot, Error> {
    let (boot, listed, counts) = tokio::join!(
        client.call("client.init", &[]),
        client.call("client.channels", &CHANNEL_PARAMS),
        client.call("client.counts", &COUNT_PARAMS),
    );
    let (boot, listed) = (boot?, listed?);
    let mut channels = Vec::new();
    let open = listed["channels"]["is_open"].as_array();
    let open: Option<FxHashSet<&str>> =
        open.map(|ids| ids.iter().filter_map(Value::as_str).collect());
    // Every conversation in this answer is one that the user is in.
    for kind in ["channels", "ims", "mpims"] {
        channels.extend(
            listed["channels"][kind]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Channel::from_json)
                .map(|mut channel| {
                    channel.is_member = true;
                    channel.unsaid.is_member = false;
                    if let Some(open) = &open {
                        channel.is_open = !channel.is_dm() || open.contains(channel.id.as_str());
                        channel.unsaid.is_open = false;
                    }
                    channel
                }),
        );
    }
    let users = Vec::from_iter(User::from_json(&boot["self"]));
    let prefs = &boot["prefs"];
    let mut muted = muted_list(&prefs["muted_channels"]);
    let mut settings = prefs.as_object().cloned().unwrap_or_default();
    // This is large, and the app has it in a better shape.
    settings.remove("all_notifications_prefs");
    let notify = notify_prefs(&prefs["all_notifications_prefs"]).unwrap_or_default();
    muted.extend(notify.muted);
    settings.extend(notify.global);
    // What Slack sorts by where the user sorts by priority.
    for answer in [&boot, &listed] {
        if answer["channels_priority"].is_object() {
            settings.insert(
                "channels_priority".into(),
                answer["channels_priority"].clone(),
            );
        }
    }
    let mut team = Team::from_json(&boot["team"]);
    if team.id.starts_with('E') {
        // The workspace that the user signed in to, or the first one of the organization.
        let known = client.session().workspace.as_ref().map(|one| &*one.id);
        let first = || boot["workspaces"][0]["id"].as_str();
        team.workspace = known.or_else(first).map(Id::new).unwrap_or_default();
    }
    // Slack keeps whether the user is an admin of a workspace in `team_user`, which
    // `client.init` does not carry for an organization.
    let workspace = if team.workspace.is_empty() {
        &team.id
    } else {
        &team.workspace
    };
    let workspace_admin = client
        .call(
            "users.info",
            &[
                ("reason", "fetch-workspace-account-types"),
                ("self", "true"),
                ("team", workspace.as_str()),
            ],
        )
        .await
        .is_ok_and(|found| {
            let team_user = &found["user"]["team_user"];
            ["is_admin", "is_owner", "is_primary_owner"]
                .iter()
                .any(|flag| team_user[*flag] == true)
        });
    Ok(Boot {
        me: Id::new(boot["self"]["id"].as_str().unwrap_or_default()),
        team,
        is_away: boot["self"]["manual_presence"] == "away",
        workspace_admin,
        channels,
        users,
        sections: self::sections(&listed["sections"]),
        muted,
        channel_prefs: notify.channels,
        skin_tone: skin_tone(&prefs["preferred_skin_tone"]),
        settings,
        // Counts make the sidebar better, but the client works without them.
        threads: counts
            .as_ref()
            .ok()
            .and_then(|counts| ThreadsState::from_json(&counts["threads"])),
        counts: counts.ok().map(self::counts),
    })
}

fn muted_list(value: &Value) -> Vec<Id> {
    let list = value.as_str().unwrap_or_default().split(',');
    list.filter(|id| !id.is_empty()).map(Id::new).collect()
}

/// News about one thing of a channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelNews {
    Renamed(String),
    Archived,
    Unarchived {
        by: Option<Id>,
    },
    /// A direct message is in the sidebar again.
    Opened,
}

/// What `all_notifications_prefs` holds.
#[derive(Clone, Debug, Default)]
pub struct NotifyPrefs {
    pub muted: Vec<Id>,
    pub channels: ChannelPrefs,
    /// The settings for all channels.
    pub global: Map<String, Value>,
}

/// Reads `all_notifications_prefs`, which Slack keeps as JSON inside a string.
fn notify_prefs(value: &Value) -> Option<NotifyPrefs> {
    let mut all: Value = serde_json::from_str(value.as_str()?).ok()?;
    let mut out = NotifyPrefs::default();
    for (id, prefs) in all["channels"].as_object().into_iter().flatten() {
        if prefs["muted"] == true {
            out.muted.push(Id::new(id));
        }
        if let Some(prefs) = prefs.as_object() {
            out.channels.insert(Id::new(id), prefs.clone());
        }
    }
    if let Value::Object(global) = all["global"].take() {
        out.global = global;
    }
    Some(out)
}

/// The settings that Slack keeps in `all_notifications_prefs`.
const NOTIFY_PREFS: [&str; 9] = [
    "desktop_sound",
    "priority_desktop_sound",
    "global_desktop",
    "global_desktop_push_enabled",
    "global_mobile",
    "global_keywords",
    "threads_everything",
    "no_text_in_notifications",
    "push_idle_wait",
];

/// Reads a preference that Slack keeps as JSON inside a string.
fn json_text(value: &Value) -> Value {
    value
        .as_str()
        .and_then(|text| serde_json::from_str(text).ok())
        .unwrap_or_default()
}

fn skin_tone(value: &Value) -> u8 {
    let tone = value.as_u64().or_else(|| value.as_str()?.parse().ok());
    tone.filter(|tone| (2..=6).contains(tone)).unwrap_or(0) as u8
}

fn channels(value: &Value) -> Vec<Channel> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Channel::from_json)
        .collect()
}

/// Reads channels from the directory. It tells apart from them which ones the user is in, and only
/// for public channels, as Slack's client reads it.
fn directory_channels(page: &Value) -> Vec<Channel> {
    let mine = page["member_channels"].as_array();
    let mut found = channels(&page["results"]);
    for channel in &mut found {
        if let Some(mine) = mine
            && channel.kind == ChannelKind::Public
            && channel.unsaid.is_member
        {
            channel.is_member = mine.iter().any(|id| *id == *channel.id);
            channel.unsaid.is_member = false;
        }
    }
    found
}

fn users(value: &Value) -> Vec<User> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(User::from_json)
        .collect()
}

fn usergroups(value: &Value) -> Vec<Usergroup> {
    let groups = value.as_array().into_iter().flatten();
    groups.filter_map(Usergroup::from_json).collect()
}

/// Custom emoji as the edge service sends them: a list of names with their pictures.
fn custom_emoji(value: &Value) -> CustomEmoji {
    let emoji = value.as_array().into_iter().flatten().filter_map(|one| {
        Some((
            one["name"].as_str()?.to_owned(),
            one["value"].as_str()?.to_owned(),
        ))
    });
    emoji.collect()
}

fn counts(mut value: Value) -> Vec<Count> {
    let mut out = Vec::new();
    for kind in ["channels", "mpims", "ims"] {
        out.extend(decode_each::<Count>(value[kind].take()));
    }
    out
}

/// The sections of the sidebar in `client.channels`, in their order.
fn sections(value: &Value) -> Option<Vec<Section>> {
    let mut sections: Vec<Section> = value["channel_sections"]
        .as_array()?
        .iter()
        .filter_map(|section| {
            Some(Section {
                id: section["channel_section_id"].as_str()?.to_owned(),
                kind: section["type"].as_str().unwrap_or_default().to_owned(),
                name: section["name"].as_str().unwrap_or_default().to_owned(),
                emoji: section["emoji"].as_str().unwrap_or_default().to_owned(),
                channels: decode_each(section["channel_ids"].clone()),
            })
        })
        .collect();
    // Slack can also name a starred channel in the section where it was before.
    let stars = sections.iter().find(|section| section.kind == "stars");
    let stars = stars
        .map(|stars| stars.channels.clone())
        .unwrap_or_default();
    for section in sections.iter_mut().filter(|one| one.kind != "stars") {
        section.channels.retain(|id| !stars.contains(id));
    }
    Some(sections)
}

// ---- requests ----

/// Metadata names the person behind a message that an app posted for them.
const WITH_METADATA: (&str, &str) = ("include_all_metadata", "true");
/// The store knows people already.
const NO_PROFILES: (&str, &str) = ("no_user_profile", "true");

/// How long to wait for the news that a new file exists. The socket can be closed just then.
const CREATED_LIMIT: Duration = Duration::from_secs(5);

/// Slack's client shares a file only after the socket says that it exists.
async fn all_created(created: &mut tokio::sync::broadcast::Receiver<Id>, files: &[Id]) {
    let mut missing: FxHashSet<&Id> = files.iter().collect();
    while !missing.is_empty() {
        match created.recv().await {
            Ok(id) => drop(missing.remove(&id)),
            // Some names are lost, so nothing says when the last one is there.
            Err(_) => return,
        }
    }
}

/// Whether Slack refused because nothing had to change.
fn already(error: &Error) -> bool {
    matches!(error, Error::Slack(code) if code.starts_with("already_") || code.starts_with("no_") || code.starts_with("not_"))
}

/// Calls a method that says what the user has read until Slack hears it, so that nothing is unread
/// again after a time without a network. A failure needs no message.
async fn until_heard(client: &Client, method: &str, params: &[(&str, &str)]) {
    for attempt in 0..TRIES {
        match client.call(method, params).await {
            Err(error) if passes(&error) => sleep(pause(attempt)).await,
            _ => return,
        }
    }
}

/// Changes or deletes a draft. Slack refuses that where it knows a change after the time that the
/// request says, which is in milliseconds. `over` is the version that the user decided against.
async fn change_draft(
    client: &Client,
    method: &str,
    params: &[(&str, &str)],
    over: Option<&Draft>,
) -> Result<Value, Error> {
    let known = over.and_then(|over| over.updated.parse::<f64>().ok());
    let known = known.map_or(0.0, |secs| secs * 1000.0 + 1.0);
    let at = (Ts::now().0 as f64 / 1000.0).floor().max(known.ceil());
    let at = at.to_string();
    let mut params = params.to_vec();
    params.push(("client_last_updated_ts", &at));
    client.call(method, &params).await
}

/// Gives Slack a new draft, or a change of one.
async fn put_draft(client: &Client, draft: &Draft) -> Result<Value, Error> {
    let mut to = json!({"channel_id": draft.channel});
    if let Some(root) = draft.thread {
        to["thread_ts"] = json!(root.to_string());
        to["broadcast"] = json!(draft.broadcast);
    }
    let to = json!([to]).to_string();
    let blocks = body::to_blocks(&draft.body).to_string();
    let extras = &draft.extras;
    let attachments = Value::from(extras.attachments.clone()).to_string();
    let files = Value::from_iter(extras.files.iter().map(|(id, _)| id.as_str()));
    let (files, grants) = (files.to_string(), extras.grants());
    let (at, request) = (draft.at.to_string(), crate::store::client_msg_id());
    let loose = draft.loose || draft.at > 0;
    let stashed = if loose { Ts::now().0 / 1000 } else { 0 }.to_string();
    let mut params = vec![
        ("blocks", blocks.as_str()),
        ("destinations", &to),
        ("attachments", &attachments),
        ("file_ids", &files),
        ("is_from_composer", if loose { "true" } else { "false" }),
    ];
    if grants != "[]" {
        params.push(("file_permissions", &grants));
    }
    if draft.at > 0 {
        params.push(("date_scheduled", &at));
    } else {
        params.push(("date_stashed", &stashed));
    }
    if draft.id.is_empty() {
        params.push(("client_msg_id", &request));
        return client.call("drafts.create", &params).await;
    }
    params.push(("draft_id", &draft.id));
    // The user writes in it now, so it is newer than what Slack has.
    match change_draft(client, "drafts.update", &params, None).await {
        Err(error) if is(&error, "draft_has_conflict") => match newest(client, &draft.id).await {
            Ok(Some(newest)) => change_draft(client, "drafts.update", &params, Some(&newest)).await,
            _ => Err(error),
        },
        saved => saved,
    }
}

/// Whether Slack refused with this code.
fn is(error: &Error, refusal: &str) -> bool {
    matches!(error, Error::Slack(code) if code == refusal)
}

async fn drafts(client: &Client) -> Result<Vec<Draft>, Error> {
    let params = [("is_active", "true"), ("limit", "100")];
    let found = client.call("drafts.list", &params).await?;
    let drafts = found["drafts"].as_array().into_iter().flatten();
    Ok(drafts.filter_map(Draft::from_json).collect())
}

/// A draft as Slack has it now.
async fn newest(client: &Client, id: &str) -> Result<Option<Draft>, Error> {
    let mut drafts = drafts(client).await?.into_iter();
    Ok(drafts.find(|draft| draft.id == id))
}

async fn execute(client: Client, cmd: Cmd, out: Out) {
    let failed = |what: &'static str, error: Error| Event::Failed { what, error };
    match cmd {
        Cmd::History { channel, before } => {
            let limit = PAGE.to_string();
            let latest = before.map(|ts| ts.to_string());
            let mut params = vec![
                ("channel", channel.as_str()),
                ("limit", limit.as_str()),
                WITH_METADATA,
                NO_PROFILES,
            ];
            if let Some(latest) = &latest {
                params.push(("latest", latest));
            }
            out.send(match client.call("conversations.history", &params).await {
                Ok(page) => {
                    let mut messages = Message::list_from_json(&page["messages"]);
                    messages.reverse();
                    Event::History {
                        channel,
                        messages,
                        has_more: page["has_more"] == true,
                        before,
                        after: None,
                        around: None,
                    }
                }
                Err(error) => Event::HistoryFailed { channel, error },
            });
        }
        Cmd::HistoryAfter { channel, after } => {
            let (limit, oldest) = (PAGE.to_string(), after.to_string());
            let params = [
                ("channel", channel.as_str()),
                ("limit", &limit),
                ("oldest", &oldest),
                WITH_METADATA,
                NO_PROFILES,
            ];
            out.send(match client.call("conversations.history", &params).await {
                Ok(page) => {
                    let mut messages = Message::list_from_json(&page["messages"]);
                    messages.sort_by_key(|message| message.ts);
                    Event::History {
                        channel,
                        messages,
                        has_more: page["has_more"] == true,
                        before: None,
                        after: Some(after),
                        around: None,
                    }
                }
                Err(error) => Event::HistoryFailed { channel, error },
            });
        }
        Cmd::HistoryAround { channel, ts } => {
            let limit = (PAGE / 2).to_string();
            let at = ts.to_string();
            let older = [
                ("channel", channel.as_str()),
                ("limit", &limit),
                ("latest", &at),
                ("inclusive", "true"),
                WITH_METADATA,
                NO_PROFILES,
            ];
            let newer = [
                ("channel", channel.as_str()),
                ("limit", &limit),
                ("oldest", &at),
                WITH_METADATA,
                NO_PROFILES,
            ];
            let (older, newer) = tokio::join!(
                client.call("conversations.history", &older),
                client.call("conversations.history", &newer),
            );
            out.send(match (older, newer) {
                (Ok(older), Ok(newer)) => {
                    let mut messages = Message::list_from_json(&newer["messages"]);
                    messages.extend(Message::list_from_json(&older["messages"]));
                    messages.sort_by_key(|message| message.ts);
                    messages.dedup_by_key(|message| message.ts);
                    Event::History {
                        channel,
                        messages,
                        has_more: older["has_more"] == true,
                        before: None,
                        after: None,
                        around: (newer["has_more"] == true).then_some(ts),
                    }
                }
                (Err(error), _) | (_, Err(error)) => Event::HistoryFailed { channel, error },
            });
        }
        Cmd::Thread {
            channel,
            root,
            part,
        } => {
            out.send(match replies(&client, &channel, root, part).await {
                Ok((messages, older, newer)) => Event::Thread {
                    channel,
                    root,
                    part,
                    messages,
                    older,
                    newer,
                },
                Err(error) => Event::ThreadFailed {
                    channel,
                    root,
                    part,
                    error,
                },
            });
        }
        Cmd::ChannelInfo(channel) => {
            channel_info(client.clone(), channel.clone(), out.clone()).await;
            count_members(&client, channel, &out).await;
        }
        Cmd::CountMembers(channel) => count_members(&client, channel, &out).await,
        Cmd::Members(channel) => {
            // The lists of people in the app do not need more. A search finds the others.
            const PAGES: usize = 2;
            let (mut ids, mut marker) = (Vec::new(), Value::Null);
            for _ in 0..PAGES {
                let mut args = json!({
                    "channels": [channel], "count": USERS_PER_CALL, "filter": "everyone",
                    "present_first": true,
                });
                if !marker.is_null() {
                    args["marker"] = marker.take();
                }
                let Ok(mut page) = client.edge("users/list", args).await else {
                    break;
                };
                let found = users(&page["results"]);
                ids.extend(found.iter().map(|user| user.id.clone()));
                out.send(Event::Users(found));
                marker = page["next_marker"].take();
                if marker.as_str().is_none_or(str::is_empty) {
                    break;
                }
            }
            if !ids.is_empty() {
                out.send(Event::Members {
                    channel,
                    users: ids,
                });
            }
        }
        Cmd::Threads { before } => {
            let before = before.map(|ts| ts.to_string());
            let mut params = vec![("limit", "10")];
            params.extend(before.as_deref().map(|ts| ("current_ts", ts)));
            match client.call("subscriptions.thread.getView", &params).await {
                Ok(view) => {
                    let threads = view["threads"].as_array();
                    let threads = threads.into_iter().flatten().filter_map(|thread| {
                        let unread = &thread["unread_replies"];
                        let unread_count = unread
                            .as_array()
                            .map_or_else(|| unread.as_u64().unwrap_or(0), |list| list.len() as u64);
                        let mut replies = Message::list_from_json(&thread["latest_replies"]);
                        replies.extend(Message::list_from_json(unread));
                        replies.sort_by_key(|message| message.ts);
                        replies.dedup_by_key(|message| message.ts);
                        Some(ThreadPreview {
                            channel: Id::new(thread["root_msg"]["channel"].as_str()?),
                            root: Arc::new(Message::from_json(&thread["root_msg"])?),
                            replies,
                            unread: unread_count as u32,
                        })
                    });
                    out.send(Event::Threads {
                        threads: threads.collect(),
                        first: before.is_none(),
                        has_more: view["has_more"] == true,
                    });
                }
                Err(error) => out.send(failed("load your threads", error)),
            }
        }
        Cmd::Canvas(id) => load_canvas(&client, id, &out).await,
        Cmd::DeleteFile(id) => {
            if let Err(error) = client.call("files.delete", &[("file", &id)]).await {
                out.send(failed("delete the file", error));
            }
        }
        Cmd::Previews => {
            let mut marker = String::new();
            // Slack sends 50 at a time. More than a few pages of old conversations help nobody.
            for _ in 0..5 {
                let params = [
                    ("count", "250"),
                    ("include_closed", "true"),
                    ("include_channel", "true"),
                    ("exclude_bots", "false"),
                    ("priority_mode", "priority"),
                    ("cursor", marker.as_str()),
                ];
                let last = params.len() - usize::from(marker.is_empty());
                // The list is useful without the texts, so a failure needs no message.
                let Ok(found) = client.call("client.dms", &params[..last]).await else {
                    return;
                };
                let (mut channels, mut previews) = (Vec::new(), Vec::new());
                for dm in found["dms"].as_array().into_iter().flatten() {
                    if let Some(mut channel) = Channel::from_json(&dm["channel"]) {
                        channel.is_member = true;
                        channel.unsaid.is_member = false;
                        let latest = dm["latest"].as_str().and_then(Ts::parse);
                        channel.latest = latest.unwrap_or(channel.latest);
                        channels.push(channel);
                    }
                    if let (Some(id), Some(message)) =
                        (dm["id"].as_str(), Message::from_json(&dm["message"]))
                    {
                        previews.push((Id::new(id), Arc::new(message)));
                    }
                }
                out.send(Event::Channels(channels));
                out.send(Event::Previews(previews));
                let next = found["response_metadata"]["next_cursor"].as_str();
                match next.filter(|next| !next.is_empty()) {
                    Some(next) => marker = next.to_owned(),
                    None => return,
                }
            }
        }
        Cmd::FindUsers { query } => {
            // The people who are already here still match, so a failure needs no message.
            if let Ok(found) = client.find("users", &query).await {
                out.send(Event::Users(users(&found["results"])));
            }
        }
        Cmd::FindChannels { query } => {
            if let Ok(found) = client.find("channels", &query).await {
                out.send(Event::Channels(directory_channels(&found)));
            }
        }
        Cmd::FindGroups { query } => {
            let found = if query.is_empty() {
                let query = json!({"type": "and", "clauses": [
                    {"type": "is", "value": "group"}, {"type": "external", "value": false},
                ]});
                let query = query.to_string();
                let params = [
                    ("query", query.as_str()),
                    ("count", "100"),
                    ("sort", "real_name"),
                    ("sort_dir", "asc"),
                    ("include_users", "false"),
                ];
                let found = client.call("search.team", &params).await;
                found.map(|found| usergroups(&found["items"]))
            } else {
                let args = json!({"query": query, "count": 25, "org_wide": true});
                let found = client.edge("usergroups/search", args).await;
                found.map(|found| usergroups(&found["results"]))
            };
            if let Ok(found) = found {
                out.send(Event::Usergroups(found));
            }
        }
        Cmd::FindEmoji { query } => {
            let args = json!({"query": query, "count": EMOJI_PER_CALL});
            if let Ok(found) = client.edge("emojis/search", args).await {
                out.send(Event::Emoji(custom_emoji(&found["results"])));
            }
        }
        Cmd::MoreEmoji(marker) => {
            let mut args = json!({"count": EMOJI_PER_CALL});
            if let Some(marker) = marker {
                args["marker"] = marker.into();
            }
            // A failure ends the list. The search still finds the others.
            let page = client.edge("emojis/list", args).await.unwrap_or_default();
            out.send(Event::Emoji(custom_emoji(&page["results"])));
            let next = page["next_marker"].as_str();
            let next = next.filter(|next| !next.is_empty()).map(str::to_owned);
            out.send(Event::EmojiPage(next));
        }
        Cmd::Sections => refresh_sections(client, out).await,
        Cmd::Mute { channel, on } => {
            let params = [
                ("channel_id", channel.as_str()),
                ("name", "muted"),
                ("value", if on { "true" } else { "false" }),
                ("global", "false"),
            ];
            if let Err(error) = client.call("users.prefs.setNotifications", &params).await {
                out.send(failed("change the notifications", error));
            }
        }
        Cmd::Move { channel, from, to } => {
            let change = |section: Option<String>| {
                let list =
                    section.map(|id| json!({"channel_section_id": id, "channel_ids": [channel]}));
                Value::Array(list.into_iter().collect()).to_string()
            };
            let (remove, insert) = (change(from), change(to));
            let params = [("remove", remove.as_str()), ("insert", insert.as_str())];
            let method = "users.channelSections.channels.bulkUpdate";
            if let Err(error) = client.call(method, &params).await {
                out.send(failed("move the channel", error));
                out.send(Event::Unmoved(channel));
                refresh_sections(client, out).await;
            }
        }
        Cmd::Search {
            query,
            page,
            sort,
            direction,
            only,
        } => {
            let number = page.to_string();
            let mut params = vec![
                ("module", "messages"),
                ("query", query.as_str()),
                ("count", "40"),
                ("page", number.as_str()),
                ("sort", sort),
                ("sort_dir", direction),
                ("extra_message_data", "1"),
                ("no_user_profile", "1"),
                ("search_context", "desktop_messages_tab"),
            ];
            params.extend(only.iter().map(|(name, value)| (*name, value.as_str())));
            let found = client.call("search.modules.messages", &params).await;
            let result = found.map(|found| {
                let pagination = &found["pagination"];
                let total = pagination["total_count"].as_u64().unwrap_or(0) as u32;
                let pages = pagination["page_count"]
                    .as_u64()
                    .map_or_else(|| total.div_ceil(40), |pages| pages as u32);
                let hits = found["items"].as_array().into_iter().flatten();
                let hits = hits.filter_map(|hit| {
                    let channel = &hit["channel"];
                    Some(SearchHit {
                        channel: Id::new(channel["id"].as_str()?),
                        channel_name: channel["name"].as_str().unwrap_or_default().to_owned(),
                        message: Arc::new(Message::from_json(&hit["messages"][0])?),
                    })
                });
                Found {
                    hits: hits.collect(),
                    total,
                    pages,
                }
            });
            out.send(Event::Search {
                query,
                page,
                result,
            });
        }
        Cmd::Edit {
            channel,
            text,
            body,
            before,
        } => {
            let ts = before.ts.to_string();
            let blocks = body.map(|body| body::to_blocks(&body).to_string());
            let mut params = vec![("channel", channel.as_str()), ("ts", &ts)];
            // Slack makes the text of the blocks.
            params.push(match &blocks {
                Some(blocks) => ("blocks", blocks),
                None => ("text", &text),
            });
            if let Err(error) = client.call("chat.update", &params).await {
                out.send(Event::Changed {
                    channel,
                    message: before,
                });
                out.send(failed("edit the message", error));
            }
        }
        Cmd::Delete { channel, ts } => {
            let ts = ts.to_string();
            let params = [("channel", channel.as_str()), ("ts", &ts)];
            if let Err(error) = client.call("chat.delete", &params).await {
                out.send(failed("delete the message", error));
            }
        }
        Cmd::React {
            channel,
            ts,
            name,
            add,
        } => {
            let ts = ts.to_string();
            let method = if add {
                "reactions.add"
            } else {
                "reactions.remove"
            };
            let params = [
                ("channel", channel.as_str()),
                ("timestamp", &ts),
                ("name", &name),
            ];
            match client.call(method, &params).await {
                Ok(_) => {}
                // Another of the user's clients already did it.
                Err(Error::Slack(code)) if matches!(&*code, "already_reacted" | "no_reaction") => {}
                Err(error) => out.send(failed("change the reaction", error)),
            }
        }
        Cmd::Mark { channel, ts: at } => {
            let ts = at.to_string();
            let params = [
                ("channel", channel.as_str()),
                ("ts", &ts),
                ("reason", "viewed"),
            ];
            until_heard(&client, "conversations.mark", &params).await;
            out.send(Event::MarkEnded { channel, ts: at });
        }
        Cmd::MarkThread {
            channel,
            root,
            ts,
            read,
        } => {
            let (root, ts) = (root.to_string(), ts.to_string());
            let params = [
                ("channel", channel.as_str()),
                ("thread_ts", &root),
                ("ts", &ts),
                ("read", if read { "true" } else { "false" }),
            ];
            until_heard(&client, "subscriptions.thread.mark", &params).await;
        }
        Cmd::Follow { channel, root, on } => {
            let (root, now) = (root.to_string(), Ts::now().to_string());
            let params = [
                ("channel", channel.as_str()),
                ("thread_ts", &root),
                ("last_read", &now),
            ];
            let method = if on {
                "subscriptions.thread.add"
            } else {
                "subscriptions.thread.remove"
            };
            if let Err(error) = client.call(method, &params).await {
                out.send(failed("change whether you follow the thread", error));
            }
        }
        Cmd::Pin { channel, ts, on } => {
            let method = if on { "pins.add" } else { "pins.remove" };
            let ts = ts.to_string();
            let params = [("channel", channel.as_str()), ("timestamp", &ts)];
            match client.call(method, &params).await {
                Err(error) if !already(&error) => {
                    out.send(failed("change the pin", error));
                }
                _ => {}
            }
        }
        Cmd::SaveForLater { channel, ts, on } => {
            let method = if on { "saved.add" } else { "saved.delete" };
            let ts = ts.to_string();
            let params = [
                ("item_type", "message"),
                ("item_id", channel.as_str()),
                ("ts", &ts),
            ];
            match client.call(method, &params).await {
                Err(error) if !already(&error) => {
                    out.send(failed("change what is saved for later", error));
                }
                _ => {}
            }
        }
        Cmd::Todo {
            channel,
            ts,
            change,
            known,
        } => {
            let (ts, due) = (ts.to_string(), change.due().unwrap_or(0).to_string());
            let mut params = vec![
                ("item_type", "message"),
                ("item_id", channel.as_str()),
                ("ts", &ts),
            ];
            let method = match change {
                Todo::Add(_) => {
                    params.extend([("date_due", &*due), ("todo_state", "to_do")]);
                    if known { "saved.update" } else { "saved.add" }
                }
                Todo::Complete => {
                    params.extend([
                        ("date_due", "0"),
                        ("mark", "completed"),
                        ("todo_state", "completed"),
                    ]);
                    "saved.update"
                }
                Todo::Keep => {
                    params.extend([("date_due", "0"), ("todo_state", "saved")]);
                    "saved.update"
                }
                Todo::Clear => "saved.delete",
            };
            match client.call(method, &params).await {
                Err(error) if !already(&error) => {
                    out.send(failed("change the to-do", error));
                }
                _ => {}
            }
        }
        Cmd::Drafts => {
            if let Ok(drafts) = drafts(&client).await {
                out.send(Event::Drafts(drafts));
            }
        }
        Cmd::SaveDraft(draft) => {
            let mut saved = put_draft(&client, &draft).await;
            if saved
                .as_ref()
                .is_err_and(|error| is(error, "attached_draft_exists"))
            {
                // Another device has one in the box, so that one goes beside it.
                for other in drafts(&client).await.unwrap_or_default() {
                    let same = other.channel == draft.channel && other.thread == draft.thread;
                    if same && !other.loose && other.id != draft.id {
                        let other = Draft {
                            loose: true,
                            ..other
                        };
                        if put_draft(&client, &other).await.is_ok() {
                            out.send(Event::Draft(Box::new(other)));
                        }
                    }
                }
                saved = put_draft(&client, &draft).await;
            }
            match saved {
                Ok(saved) => {
                    if let Some(draft) = Draft::from_json(&saved["draft"]) {
                        out.send(Event::Draft(Box::new(draft)));
                    }
                }
                Err(error) if draft.at > 0 => {
                    out.send(Event::Draft(draft));
                    out.send(failed("schedule the message", error));
                }
                // The text is still in the box, so there is nothing to say.
                Err(_) => {}
            }
        }
        Cmd::DropDraft(draft) => {
            let params = [("draft_id", draft.id.as_str())];
            let mut done = change_draft(&client, "drafts.delete", &params, None).await;
            if done
                .as_ref()
                .is_err_and(|error| is(error, "draft_has_conflict"))
            {
                done = match newest(&client, &draft.id).await {
                    Ok(None) => return,
                    // Another device wrote something else in it, which nobody sent.
                    Ok(Some(newest)) if !newest.says(&draft) => {
                        return out.send(Event::DraftBack(Box::new(newest)));
                    }
                    Ok(Some(newest)) => {
                        change_draft(&client, "drafts.delete", &params, Some(&newest)).await
                    }
                    Err(error) => Err(error),
                };
            }
            if let Err(error) = done
                && !is(&error, "draft_not_found")
            {
                out.send(Event::Draft(draft));
                out.send(failed("delete the draft", error));
            }
        }
        Cmd::Remind {
            channel,
            ts,
            at,
            known,
        } => {
            let method = if known { "saved.update" } else { "saved.add" };
            let (ts, at) = (ts.to_string(), at.to_string());
            let params = [
                ("item_type", "message"),
                ("item_id", channel.as_str()),
                ("ts", &ts),
                ("date_due", &at),
            ];
            if let Err(error) = client.call(method, &params).await {
                out.send(failed("set the reminder", error));
            }
        }
        Cmd::RemoveAttachment { channel, ts, id } => {
            let (ts, id) = (ts.to_string(), id.to_string());
            let params = [
                ("channel", channel.as_str()),
                ("ts", &ts),
                ("attachment", &id),
            ];
            if let Err(error) = client.call("chat.deleteAttachment", &params).await {
                out.send(failed("remove the preview", error));
            }
        }
        Cmd::Join(channel) => {
            match client
                .call("conversations.join", &[("channel", &channel)])
                .await
            {
                Ok(joined) => {
                    if let Some(mut channel) = Channel::from_json(&joined["channel"]) {
                        channel.is_member = true;
                        out.send(Event::Channel(Box::new(channel)));
                    }
                }
                Err(error) => out.send(failed("join the channel", error)),
            }
        }
        Cmd::Pref { name, value } => {
            let params = [
                ("name", name),
                ("value", value.as_str()),
                ("global", "true"),
                ("sync", "false"),
            ];
            let call = if NOTIFY_PREFS.contains(&name) {
                client.call("users.prefs.setNotifications", &params).await
            } else {
                client.call("users.prefs.set", &params[..2]).await
            };
            if let Err(error) = call {
                out.send(failed("save a setting", error));
            }
        }
        Cmd::Commands => load_commands(&client, &out).await,
        Cmd::Run {
            channel,
            thread,
            name,
            content,
            token,
        } => {
            let thread = thread.map(|ts| ts.to_string());
            let blocks = body::to_blocks(&content).to_string();
            let mut params = vec![
                ("channel", channel.as_str()),
                ("command", &name),
                ("disp", &name),
                ("client_token", &token),
            ];
            if !content.is_empty() {
                params.push(("blocks", &blocks));
            }
            if let Some(thread) = &thread {
                params.push(("thread_ts", thread));
            }
            match client.call("chat.command", &params).await {
                Ok(answer) => {
                    if let Some(text) = answer["response"].as_str().filter(|text| !text.is_empty())
                    {
                        let text = body::plain_text(&body::mrkdwn(text), |_| String::new());
                        out.send(Event::Notice(text));
                    }
                }
                Err(error) => out.send(failed("run the command", error)),
            }
        }
        Cmd::Leave(channel) => {
            let method = if channel.starts_with('D') {
                "conversations.close"
            } else {
                "conversations.leave"
            };
            match client.call(method, &[("channel", &channel)]).await {
                Ok(_) => out.send(Event::ChannelGone(channel)),
                Err(error) => out.send(failed("leave the channel", error)),
            }
        }
        Cmd::OpenDm(people) => {
            let ids: Vec<&str> = people.iter().map(Id::as_str).collect();
            let ids = ids.join(",");
            let params = [("users", ids.as_str()), ("return_im", "true")];
            match client.call("conversations.open", &params).await {
                Ok(opened) => {
                    if let Some(mut channel) = Channel::from_json(&opened["channel"]) {
                        channel.is_member = true;
                        channel.is_open = true;
                        let id = channel.id.clone();
                        out.send(Event::Channel(Box::new(channel)));
                        out.send(Event::DmOpened(id));
                    }
                }
                Err(error) => out.send(failed("open the conversation", error)),
            }
        }
        Cmd::SetStatus { emoji, text, until } => {
            let emoji = if emoji.is_empty() {
                String::new()
            } else {
                format!(":{emoji}:")
            };
            let profile = json!({"status_emoji": emoji, "status_text": body::escape(&text), "status_expiration": until});
            let profile = profile.to_string();
            if let Err(error) = client
                .call("users.profile.set", &[("profile", &profile)])
                .await
            {
                out.send(failed("set your status", error));
            }
        }
        Cmd::SetAway(away) => {
            let presence = if away { "away" } else { "active" };
            if let Err(error) = client.call("presence.set", &[("presence", presence)]).await {
                out.send(failed("change your presence", error));
            }
        }
        Cmd::Upload {
            id,
            channel,
            thread,
            comment,
            broadcast,
            files,
            extras,
        } => {
            let mut read = Vec::with_capacity(files.len());
            for (name, description, source) in files {
                let kind = match &source {
                    Source::Snippet { kind, .. } => kind.clone().map(FileKind::Snippet),
                    Source::Clip(_) => Some(FileKind::Audio),
                    Source::Name(_) => Some(FileKind::Name),
                    Source::Film(_) => Some(FileKind::Video),
                    _ => None,
                };
                match source.read().await {
                    Ok(bytes) => read.push(NewFile {
                        name,
                        description,
                        bytes,
                        kind,
                    }),
                    Err(error) => {
                        let progress = Progress::Failed(Error::File(format!("{name}: {error}")));
                        return out.send(Event::Upload { id, progress });
                    }
                }
            }
            let thread = thread.map(|ts| ts.to_string());
            let report = {
                let out = out.clone();
                move |sent| {
                    let progress = Progress::Sent(sent);
                    out.send(Event::Upload { id, progress });
                }
            };
            let mut created = client.created.subscribe();
            let mut share = async |files: &[Id]| {
                // Without a conversation, only the user sees the files.
                if channel.is_empty() {
                    return Ok(());
                }
                timeout(CREATED_LIMIT, all_created(&mut created, files))
                    .await
                    .ok();
                let known = extras.files.iter().map(|(id, _)| id);
                let files: Vec<&str> = files.iter().chain(known).map(Id::as_str).collect();
                let (files, request) = (files.join(","), crate::store::client_msg_id());
                let blocks = body::to_blocks(&comment).to_string();
                let mut params = vec![
                    ("files", files.as_str()),
                    ("channel", channel.as_str()),
                    ("client_msg_id", &request),
                    ("resharing_aware", "true"),
                ];
                let grants = extras.grants();
                if grants != "[]" {
                    params.push(("permissions", &grants));
                }
                let attachments = Value::from(extras.attachments.clone()).to_string();
                if attachments != "[]" {
                    params.push(("attachments", &attachments));
                }
                if !comment.is_empty() {
                    params.push(("blocks", &blocks));
                }
                if let Some(thread) = &thread {
                    params.push(("thread_ts", thread));
                    params.push(("broadcast", if broadcast { "true" } else { "false" }));
                }
                client.call("files.share", &params).await.map(drop)
            };
            let made = if read.is_empty() {
                Ok(Vec::new())
            } else {
                client.upload(read, report).await
            };
            let progress = match made {
                Ok(files) => match share(&files).await {
                    Ok(()) => Progress::Done(files),
                    Err(error) => Progress::Failed(error),
                },
                Err(error) => Progress::Failed(error),
            };
            out.send(Event::Upload { id, progress });
        }
        Cmd::Act {
            what,
            method,
            params,
            refresh,
        } => {
            let params: Vec<_> = params
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect();
            match client.call(method, &params).await {
                Ok(_) => {
                    if let Some(channel) = refresh {
                        Box::pin(execute(client, Cmd::ChannelInfo(channel), out)).await;
                    }
                }
                Err(error) => out.send(failed(what, error)),
            }
        }
        Cmd::Call {
            id,
            plugin,
            method,
            params,
        } => {
            let params: Vec<_> = params
                .iter()
                .map(|(key, value)| (key.as_str(), value.as_str()))
                .collect();
            let result = client.call_for_plugin(&method, &params, plugin).await;
            out.send(Event::Called { id, result });
        }
        Cmd::CallAccount { id, method, params } => {
            let params: Vec<_> = params
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect();
            let result = client.call(method, &params).await;
            out.send(Event::Called { id, result });
        }
        Cmd::CallWithFile {
            id,
            method,
            params,
            field,
            name,
            file,
        } => {
            let result = match file.read().await {
                Ok(bytes) => {
                    client
                        .call_with_file(method, &params, field.to_owned(), name, bytes)
                        .await
                }
                Err(error) => Err(Error::File(format!("{name}: {error}"))),
            };
            out.send(Event::Called { id, result });
        }
        Cmd::Fetch { id, fetch } => {
            let result = client.fetch(fetch).await;
            out.send(Event::Fetched { id, result });
        }
        Cmd::JoinHuddle { channel, thread } => {
            let region = nearest_region(&client).await;
            let thread = thread.map(|root| root.to_string());
            let mut params = vec![
                ("channel_id", &*channel),
                ("regions", region.as_str()),
                ("multidevice", "true"),
            ];
            params.extend(thread.as_deref().map(|root| ("thread_ts", root)));
            let entry = client.call("rooms.join", &params).await.and_then(|answer| {
                let entry = Entry::from_json(&channel, &answer);
                let entry = entry.ok_or_else(|| Error::Slack("no_media_server".into()));
                entry.map(Box::new)
            });
            out.send(Event::HuddleEntry { channel, entry });
        }
        Cmd::TryHuddles { id } => {
            let region = nearest_region(&client).await;
            let params = [
                ("reason", "create-readiness-session"),
                ("regions", region.as_str()),
            ];
            let result = client.call("huddles.readiness", &params).await;
            out.send(Event::Called { id, result });
        }
        // `run` handles these before it calls this function.
        Cmd::Send(_)
        | Cmd::Find(_)
        | Cmd::Typing { .. }
        | Cmd::WatchPresence(_)
        | Cmd::WatchList(_)
        | Cmd::EditCanvas { .. }
        | Cmd::Reconnect => {}
    }
}

/// The shortcuts of the apps, each with its app.
fn app_actions(value: &Value) -> Vec<AppAction> {
    let mut out = Vec::new();
    for app in value.as_array().into_iter().flatten() {
        for action in app["actions"].as_array().into_iter().flatten() {
            let text =
                |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
            let on_message = action["type"] == "message_action";
            if on_message || action["type"] == "global_action" {
                out.push(AppAction {
                    id: text(action, "action_id"),
                    app_id: text(app, "app_id"),
                    app_name: text(app, "app_name"),
                    name: emoji::replace_shortcodes(&text(action, "name")),
                    description: text(action, "description"),
                    icon: text(&app["icons"], "image_72"),
                    on_message,
                });
            }
        }
    }
    out.sort_by_key(|action| action.name.to_lowercase());
    out
}

/// Slack sends the commands as a map by name. A list works too.
fn commands(value: &Value) -> Vec<Command> {
    let by_name = value.as_object().into_iter().flatten().map(|(_, one)| one);
    let mut out: Vec<Command> = value
        .as_array()
        .into_iter()
        .flatten()
        .chain(by_name)
        .filter_map(|one| {
            let text = |key: &str| one[key].as_str().unwrap_or_default().to_owned();
            let name = one["name"].as_str()?.trim_start_matches('/');
            Some(Command {
                name: format!("/{name}"),
                description: body::unescape(&text("desc")),
                usage: body::unescape(&text("usage")),
                app: text("app_name"),
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Sends the messages of each conversation one after the other, in the order the user wrote them.
async fn sender(client: Client, mut queue: UnboundedReceiver<(Outgoing, Span)>, out: Out) {
    let mut lanes: FxHashMap<Id, UnboundedSender<(Outgoing, Span)>> = FxHashMap::default();
    while let Some((message, span)) = queue.recv().await {
        let lane = lanes.entry(message.channel.clone()).or_insert_with(|| {
            let (lane, queue) = unbounded_channel();
            otel::spawn(send_in_order(client.clone(), queue, out.clone()));
            lane
        });
        lane.send((message, span)).ok();
    }
}

async fn send_in_order(client: Client, mut queue: UnboundedReceiver<(Outgoing, Span)>, out: Out) {
    while let Some((message, span)) = queue.recv().await {
        let thread = message.thread.map(|ts| ts.to_string());
        let blocks = message
            .body
            .as_ref()
            .map(|body| body::to_blocks(body).to_string());
        let mut params = vec![
            ("channel", message.channel.as_str()),
            ("client_msg_id", message.client_msg_id.as_str()),
        ];
        // Slack makes the text of the blocks.
        params.push(match &blocks {
            Some(blocks) => ("blocks", blocks),
            None => ("text", &message.text),
        });
        let parsed;
        let content = match &message.body {
            Some(body) => body,
            None => {
                parsed = body::mrkdwn(&message.text);
                &parsed
            }
        };
        // Slack makes previews for the links in this list only.
        let links = body::links(content).into_iter();
        let links = links.filter(|url| !message.without_preview.iter().any(|not| not == url));
        let links: Vec<Value> = links.map(|url| json!({"url": url})).collect();
        let links = Value::Array(links).to_string();
        params.push(("unfurl", &links));
        let attachments = Value::from(message.attachments.clone()).to_string();
        if attachments != "[]" {
            params.push(("attachments", &attachments));
        }
        if let Some(thread) = &thread {
            params.push(("thread_ts", thread));
            if message.broadcast {
                params.push(("reply_broadcast", "true"));
            }
        }
        let result = otel::within(span.context(), client.call("chat.postMessage", &params))
            .await
            .and_then(|sent| {
                let mut body = sent["message"].clone();
                body["ts"] = sent["ts"].clone();
                Message::from_json(&body)
                    .map(Arc::new)
                    .ok_or_else(|| Error::Slack("no_message_returned".into()))
            });
        let ended = |message: Outgoing, span: Span, result| {
            let sent = Event::Sent {
                channel: message.channel,
                thread: message.thread,
                client_msg_id: message.client_msg_id,
                result,
            };
            span.run(|| out.send(sent));
        };
        let lost = match &result {
            Err(error @ Error::Network(_)) => Some(error.clone()),
            _ => None,
        };
        ended(message, span, result);
        // What the user wrote after a message that got lost must not arrive before it.
        while let Some(error) = &lost
            && let Ok((message, span)) = queue.try_recv()
        {
            ended(message, span, Err(error.clone()));
        }
    }
}

/// Looks something up until Slack answers. Nobody asks a second time for the name of a person, so
/// a lost question would leave the name out until the next start.
async fn found(client: &Client, what: &str, args: Value) -> Value {
    for attempt in 0..TRIES {
        match client.edge(what, args.clone()).await {
            Ok(page) => return page,
            Err(error) if passes(&error) => sleep(pause(attempt)).await,
            Err(_) => break,
        }
    }
    Value::Null
}

/// How often the engine repeats what the user does not see fail. That is an hour without a network.
const TRIES: u32 = 120;

fn pause(attempt: u32) -> Duration {
    Duration::from_secs(1 << attempt.min(5)).min(Duration::from_secs(30))
}

/// Whether the same call can work later.
fn passes(error: &Error) -> bool {
    match error {
        Error::Network(_) => true,
        Error::Slack(code) => code == "ratelimited",
        Error::File(_) => false,
    }
}

/// Gathers the users, channels and companies that one frame asks for and loads them in as few calls as possible.
async fn finder(
    client: Client,
    mut queue: UnboundedReceiver<(Vec<Id>, Span)>,
    socket: UnboundedSender<Signal>,
    out: Out,
) {
    let mut seen: FxHashSet<Id> = FxHashSet::default();
    while let Some((mut wanted, span)) = queue.recv().await {
        sleep(Duration::from_millis(8)).await;
        while let Ok((more, mut joins)) = queue.try_recv() {
            wanted.extend(more);
            joins.set("joins", span.context());
        }
        wanted.retain(|id| seen.insert(id.clone()));
        span.run(|| find(&client, wanted, &socket, &out));
    }
}

fn find(client: &Client, mut wanted: Vec<Id>, socket: &UnboundedSender<Signal>, out: &Out) {
    let mut take =
        |first: &[char]| -> Vec<Id> { wanted.extract_if(.., |id| id.starts_with(first)).collect() };
    let (companies, groups, emoji, files) =
        (take(&['T', 'E']), take(&['S']), take(&[':']), take(&['F']));
    for id in files {
        let (client, out) = (client.clone(), out.clone());
        otel::spawn(async move {
            if let Ok(info) = client.call("files.info", &[("file", id.as_str())]).await
                && let Some(file) = serde_json::from_value::<File>(info["file"].clone()).ok()
            {
                out.send(Event::Files(vec![file]));
            }
        });
    }
    for ids in companies.chunks(USERS_PER_CALL) {
        let (client, out, ids) = (client.clone(), out.clone(), ids.join(","));
        otel::spawn(async move {
            let params = [
                ("teams", ids.as_str()),
                ("include_unlisted_if_admin", "false"),
            ];
            if let Ok(found) = client.call("team.info", &params).await {
                for company in found["teams"].as_array().into_iter().flatten() {
                    out.send(Event::Company(Team::from_json(company)));
                }
            }
        });
    }
    for ids in groups.chunks(USERS_PER_CALL) {
        let (client, out, args) = (
            client.clone(),
            out.clone(),
            json!({"ids": ids, "include_users": true}),
        );
        otel::spawn(async move {
            let found = found(&client, "usergroups/info", args).await;
            out.send(Event::Usergroups(usergroups(&found["results"])));
        });
    }
    for names in emoji.chunks(USERS_PER_CALL) {
        let names: Value = names
            .iter()
            .map(|name| (name.trim_start_matches(':').to_owned(), json!(0)))
            .collect();
        let (client, out) = (client.clone(), out.clone());
        otel::spawn(async move {
            let args = json!({"updated_ids": names});
            let found = found(&client, "emojis/info", args).await;
            out.send(Event::Emoji(custom_emoji(&found["results"])));
        });
    }
    let is_channel = |id: &Id| id.starts_with(['C', 'G']);
    wanted.sort_by_key(is_channel);
    let (people, channels) = wanted.split_at(wanted.partition_point(|id| !is_channel(id)));
    let direct: Vec<Id> = wanted
        .iter()
        .filter(|id| id.starts_with('D'))
        .cloned()
        .collect();
    for id in direct {
        otel::spawn(channel_info(client.clone(), id, out.clone()));
    }
    // Records of lists have IDs too, and nobody can look them up here.
    let is_person = |id: &&Id| id.starts_with(['U', 'W']);
    let people: Vec<Id> = people.iter().filter(is_person).cloned().collect();
    if !people.is_empty() {
        socket.send(Signal::People(people.clone())).ok();
    }
    let chunks = people.chunks(USERS_PER_CALL);
    for chunk in chunks.chain(channels.chunks(USERS_PER_CALL)) {
        let client = client.clone();
        let out = out.clone();
        let chunk = chunk.to_vec();
        let channels = is_channel(&chunk[0]);
        otel::spawn(async move {
            // Zero asks for each person even where Slack has not changed them.
            let ids: Value = chunk.iter().map(|id| (id.to_string(), json!(0))).collect();
            if channels {
                // Slack leaves out the ones that the user may not see.
                let args = json!({"check_membership": true, "updated_ids": ids});
                let page = found(&client, "channels/info", args).await;
                out.send(Event::Channels(directory_channels(&page)));
                return;
            }
            let args = json!({"check_interaction": true, "include_profile_only_users": true, "updated_ids": ids});
            let page = found(&client, "users/info", args).await;
            let answer = &page["results"];
            let found = users(answer);
            let mut nobody = chunk;
            nobody.retain(|id| answer.is_array() && !found.iter().any(|user| user.id == *id));
            if !nobody.is_empty() {
                out.send(Event::Nobody(nobody));
            }
            if !found.is_empty() {
                out.send(Event::Users(found));
            }
        });
    }
}

// ---- canvases ----

async fn load_canvas(client: &Client, id: Id, out: &Out) {
    const MAX_CANVAS: usize = 16 << 20;
    let load = async {
        let info = client.call("files.info", &[("file", &id)]).await?;
        let file = &info["file"];
        let url = file["url_private_download"]
            .as_str()
            .or_else(|| file["url_private"].as_str())
            .unwrap_or_default();
        let html = client.download(url, MAX_CANVAS).await?;
        let blocks = canvas::parse(&String::from_utf8_lossy(&html));
        let files = blocks.iter().filter_map(|block| match &block.kind {
            canvas::Kind::File(id) => Some(async {
                let info = client.call("files.info", &[("file", id)]).await.ok()?;
                serde_json::from_value(info["file"].clone()).ok()
            }),
            _ => None,
        });
        let files = futures_util::future::join_all(files).await;
        Ok::<_, Error>(Canvas {
            id: id.clone(),
            title: file["title"].as_str().unwrap_or_default().to_owned(),
            editable: file["access"] != "read" && file["editable"] != false,
            blocks,
            files: files.into_iter().flatten().collect(),
            info: file.clone(),
        })
    };
    match load.await {
        Ok(canvas) => out.send(Event::Canvas(Box::new(canvas))),
        Err(error) => out.send(Event::CanvasFailed { canvas: id, error }),
    }
}

/// Sends changes in their order. Slack locks a canvas while it changes it, so this waits its turn.
async fn canvas_writer(client: Client, mut queue: UnboundedReceiver<(Id, Vec<Change>)>, out: Out) {
    while let Some((id, mut changes)) = queue.recv().await {
        let mut also = Vec::new();
        while let Ok((next, more)) = queue.try_recv() {
            if next == id {
                changes.extend(more);
            } else {
                also.push((next, more));
            }
        }
        for (id, changes) in std::iter::once((id, changes)).chain(also) {
            for change in changes {
                let change = json!([change.to_json()]).to_string();
                let params = [("canvas_id", id.as_str()), ("changes", &change)];
                let mut wait = Duration::from_millis(250);
                let result = loop {
                    match client.call("canvases.edit", &params).await {
                        Err(Error::Slack(code))
                            if code == "canvas_editing_locked"
                                && wait < Duration::from_secs(10) =>
                        {
                            sleep(wait).await;
                            wait *= 2;
                        }
                        result => break result,
                    }
                };
                if let Err(error) = result {
                    out.send(Event::Failed {
                        what: "change the canvas",
                        error,
                    });
                    break;
                }
            }
            // The answer has no IDs for new sections, and the next change needs them.
            load_canvas(&client, id, &out).await;
        }
    }
}

// ---- live events ----

/// What the socket task takes from the rest of the engine.
enum Signal {
    Frame(Value),
    Presence(Vec<Id>),
    /// People whose names and statuses the user can see.
    People(Vec<Id>),
    List(Id),
    Reconnect,
}

/// What Slack tells about only while a client asks for it. Each new socket asks again.
#[derive(Default)]
struct Watched {
    presence: Vec<Id>,
    /// The people that the app met last, the newest at the end.
    people: VecDeque<Id>,
    /// The same people.
    known: FxHashSet<Id>,
    /// Those of them that Slack does not know about yet.
    asks: Vec<Id>,
    /// People that Slack still tells about, but that left the list.
    drops: Vec<Id>,
    lists: Vec<Id>,
}

/// Slack refuses to tell about more people than this, with "Too many event subscriptions".
const MOST_PEOPLE: usize = 900;
/// It also refuses more than a few of these requests in a short time.
const ASK_FOR_PEOPLE_EVERY: Duration = Duration::from_secs(2);

impl Watched {
    /// Keeps what the next socket must ask for. Gives the frame that asks on this one.
    fn add(&mut self, signal: Signal) -> Option<Value> {
        match signal {
            Signal::Presence(ids) if ids != self.presence => {
                self.presence = ids;
                Some(presence_frame(&self.presence))
            }
            Signal::People(mut ids) => {
                ids.retain(|id| self.known.insert(id.clone()));
                self.asks.extend(ids.iter().cloned());
                self.people.extend(ids);
                let old = self.people.len().saturating_sub(MOST_PEOPLE);
                for id in self.people.drain(..old) {
                    self.known.remove(&id);
                    match self.asks.iter().position(|ask| *ask == id) {
                        Some(at) => drop(self.asks.remove(at)),
                        None => self.drops.push(id),
                    }
                }
                None
            }
            Signal::List(id) if !self.lists.contains(&id) => {
                self.lists.push(id.clone());
                Some(list_frame(&id))
            }
            _ => None,
        }
    }

    /// What a new socket asks for at once. The people follow with [`Self::next_people`].
    fn renew(&mut self) -> Vec<Value> {
        self.drops.clear();
        self.asks = self.people.iter().cloned().collect();
        let presence = (!self.presence.is_empty()).then(|| presence_frame(&self.presence));
        let lists = self.lists.iter().map(list_frame);
        presence.into_iter().chain(lists).collect()
    }

    fn has_people(&self) -> bool {
        !self.asks.is_empty() || !self.drops.is_empty()
    }

    /// The next request about people. Those who left the list make room first.
    fn next_people(&mut self) -> Value {
        let (from, kind) = if self.drops.is_empty() {
            (&mut self.asks, "user_change_subscribe_request")
        } else {
            (&mut self.drops, "user_change_unsubscribe_request")
        };
        let ids = from.split_off(from.len().saturating_sub(USERS_PER_CALL));
        json!({"type": "subscription_update", "subtype": kind, "ids": ids})
    }
}

fn presence_frame(ids: &[Id]) -> Value {
    json!({"type": "presence_sub", "ids": ids})
}

fn list_frame(id: &Id) -> Value {
    json!({"type": "temp_channel_sub", "channel_id": id})
}

const PING_EVERY: Duration = Duration::from_secs(15);
/// A clock that jumps this far means that the computer slept.
const SLEPT: Duration = Duration::from_secs(5);
/// How long the socket waits where Slack limits it without a time.
const LIMITED_FOR: Duration = Duration::from_secs(30);
/// A socket this quiet is dead, even where the system still calls it open.
const SILENCE_LIMIT: Duration = Duration::from_secs(40);

/// Ends when the computer comes back from sleep, or when its clock jumps for another reason. The
/// clock that the timers use stands still during a sleep, so no timeout ever sees one.
async fn woken() {
    const LOOK_EVERY: Duration = Duration::from_secs(2);
    let mut before = (SystemTime::now(), Instant::now());
    loop {
        sleep(LOOK_EVERY).await;
        let now = (SystemTime::now(), Instant::now());
        let real = now.0.duration_since(before.0).unwrap_or_default();
        if real > (now.1 - before.1) + SLEPT {
            return;
        }
        before = now;
    }
}

/// The longest wait before the next socket. A lost network comes back without a word.
const LONGEST_WAIT: Duration = Duration::from_secs(15);

async fn socket(client: Client, mut frames: UnboundedReceiver<Signal>, out: Out) {
    let mut first = true;
    let mut wait = Duration::from_millis(500);
    let mut watched = Watched::default();
    loop {
        let opened = Instant::now();
        // It ends with the connection. The messages of the socket are traces of their own.
        let mut span = otel::root("connection");
        let result = otel::within(
            span.context(),
            listen(&client, &mut frames, &mut watched, &out, &mut first),
        )
        .await;
        match &result {
            Ok(end) => span.debug("end", end),
            Err(error) => span.fail(error),
        };
        span.set("tries_again_ms", wait.as_millis() as u64);
        drop(span);
        if let Err(error) = &result
            && error.is_signed_out()
        {
            out.send(Event::SignedOut(error.to_string()));
            return;
        }
        // A socket that closes soon after it opened must not open again and again.
        if opened.elapsed() > Duration::from_secs(60) {
            wait = Duration::from_millis(500);
        }
        if let Ok(End::Limited(pause)) = result {
            wait = wait.max(pause);
        }
        if matches!(result, Ok(End::Woken) | Err(Error::Network(_))) {
            client.renew();
        }
        if matches!(result, Ok(End::Woken)) {
            wait = Duration::from_millis(500);
        }
        out.send(Event::Disconnected { retry_in: wait });
        let deadline = tokio::time::sleep(wait);
        let woken = woken();
        tokio::pin!(deadline, woken);
        // A reconnect request ends the wait.
        loop {
            tokio::select! {
                () = &mut deadline => break,
                () = &mut woken => {
                    client.renew();
                    wait = Duration::from_millis(250);
                    break;
                }
                frame = frames.recv() => match frame {
                    Some(Signal::Reconnect) => break,
                    Some(signal) => drop(watched.add(signal)),
                    None => return,
                },
            }
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// The closest place where Slack can hold a call. Without one, Slack picks a place itself.
async fn nearest_region(client: &Client) -> String {
    static KNOWN: OnceCell<String> = OnceCell::const_new();
    if !client.session().base_url.ends_with(".slack.com") {
        return String::new();
    }
    let ask = async || {
        let fetch = Fetch {
            url: "https://nearest-media-region.l.chime.aws".into(),
            method: "GET".into(),
            headers: Vec::new(),
            body: None,
            hosts: vec!["nearest-media-region.l.chime.aws".into()],
        };
        let answer = timeout(Duration::from_secs(2), client.fetch(fetch)).await;
        let answer: Value = serde_json::from_str(&answer.ok()?.ok()?.body).ok()?;
        Some(answer["region"].as_str()?.to_owned())
    };
    let region = KNOWN.get_or_try_init(async || ask().await.ok_or(())).await;
    region.cloned().unwrap_or_default()
}

async fn refresh_huddles(client: Client, out: Out) {
    // Without an answer the socket's events still tell about each change.
    if let Ok(answer) = client.edge("huddles/list", json!({})).await {
        let huddles = answer["huddles"].as_array().into_iter().flatten();
        out.send(Event::Huddles(
            huddles.filter_map(Huddle::from_json).collect(),
        ));
    }
}

/// Why a socket ended without an error.
#[derive(Debug)]
enum End {
    /// Slack or the app closed it.
    Closed,
    /// The computer slept.
    Woken,
    /// Slack wants no new socket for this long.
    Limited(Duration),
}

async fn listen(
    client: &Client,
    frames: &mut UnboundedReceiver<Signal>,
    watched: &mut Watched,
    out: &Out,
    first: &mut bool,
) -> Result<End, Error> {
    let network = |error: tungstenite::Error| Error::Network(error.to_string());
    let address = client.call("client.getWebSocketURL", &[]).await?;
    let start = "?agent=client&org_wide_aware=true&eac_cache_ts=true&cache_ts=0&name_tagging=true\
                 &only_self_subteams=true&connect_only=true&ms_latest=true";
    let mut url = reqwest::Url::parse(
        address["primary_websocket_url"]
            .as_str()
            .unwrap_or_default(),
    )
    .map_err(|error| Error::Network(error.to_string()))?;
    url.query_pairs_mut()
        .append_pair("token", &client.session().token)
        .append_pair("sync_desync", "1")
        .append_pair("slack_client", "desktop")
        .append_pair("start_args", start)
        .append_pair("no_query_on_subscribe", "1")
        .append_pair("flannel", "3")
        .append_pair("lazy_channels", "1")
        .append_pair("batch_presence_aware", "1");
    if let Some(context) = address["routing_context"].as_str() {
        url.query_pairs_mut().append_pair("gateway_server", context);
    }
    if let Some(enterprise) = &client.session().enterprise {
        url.query_pairs_mut()
            .append_pair("enterprise_id", enterprise);
    }
    let mut request = tungstenite::client::IntoClientRequest::into_client_request(url.as_str())
        .map_err(|error| Error::Network(error.to_string()))?;
    let head = request.headers_mut();
    head.insert(
        "User-Agent",
        HeaderValue::from_static(crate::client::USER_AGENT),
    );
    client.stamp("GET", &url, true, head).await?;
    let (mut stream, response) = timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async(request),
    )
    .await
    .map_err(|_| Error::Network("the socket timed out".into()))?
    .map_err(|error| {
        if let tungstenite::Error::Http(refused) = &error {
            report::note("socket", &format!("http_{}", refused.status().as_u16()));
            client.learn(refused.headers());
        }
        network(error)
    })?;
    client.learn(response.headers());
    otel::event("socket opened", |_| {});
    let text = |frame: Value| {
        otel::event("to the socket", |span| {
            span.set("message", &frame);
        });
        tungstenite::Message::text(frame.to_string())
    };
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut people = tokio::time::interval(ASK_FOR_PEOPLE_EVERY);
    people.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut greeted = false;
    let mut heard = Instant::now();
    let mut ping_id = 0u64;
    let woken = woken();
    tokio::pin!(woken);
    loop {
        tokio::select! {
            () = &mut woken => return Ok(End::Woken),
            incoming = stream.next() => {
                heard = Instant::now();
                let frame = match incoming {
                    Some(Ok(frame)) => frame,
                    Some(Err(error)) => return Err(network(error)),
                    None => return Err(Error::Network("Slack closed the socket".into())),
                };
                let tungstenite::Message::Text(frame) = frame else { continue };
                let Ok(value) = serde_json::from_str::<Value>(&frame) else {
                    report::note("socket", "cannot_be_read");
                    continue;
                };
                let kind = value["type"].as_str().unwrap_or_default();
                greeted |= kind == "hello";
                // Many of them come, and they say nothing.
                let mut span = match kind {
                    "pong" => Span::none(),
                    _ => otel::root("socket"),
                };
                span.set("type", kind).json("message", frame.as_bytes(), true);
                let handled = otel::within(span.context(), async {
                match kind {
                    "error" => {
                        let error = &value["error"];
                        let code = error["code"].as_i64().unwrap_or(0);
                        report::note("socket", &format!("error_{code}"));
                        let limits = ["rate_limited", "ratelimited", "Ratelimited", "backend_overloaded"];
                        if error["msg"].as_str().is_some_and(|msg| limits.contains(&msg)) {
                            let pause = error["retry_after"].as_u64().map(Duration::from_secs);
                            return Ok::<_, Error>(Some(End::Limited(pause.unwrap_or(LIMITED_FOR))));
                        }
                    }
                    "hello" => {
                        let first = std::mem::take(first);
                        out.send(Event::Connected { first });
                        if first {
                            refresh_counts(client.clone(), out.clone());
                        } else {
                            otel::spawn(boot_again(client.clone(), out.clone()));
                        }
                        for frame in watched.renew() {
                            stream.send(text(frame)).await.map_err(network)?;
                        }
                        otel::spawn(refresh_huddles(client.clone(), out.clone()));
                    }
                    "goodbye" => return Ok(Some(End::Closed)),
                    "file_created" => {
                        if let Some(id) = value["file_id"].as_str() {
                            // Nobody listens while no upload runs.
                            client.created.send(Id::new(id)).ok();
                        }
                    }
                    // These events say too little, so the list loads again.
                    kind if kind.starts_with("channel_section") => {
                        otel::spawn(refresh_sections(client.clone(), out.clone()));
                    }
                    // Another client counted something that the user picked.
                    "search_frecency" => {
                        if value["value"] == "updated" {
                            otel::spawn(load_emoji_use(client.clone(), out.clone()));
                        }
                    }
                    // The event names only the person.
                    "user_change" | "user_profile_changed" | "user_status_changed"
                        if !value["user"]["profile"].is_object() =>
                    {
                        let user = &value["user"];
                        if let Some(id) = user["id"].as_str().or(user.as_str()) {
                            otel::spawn(user_info(client.clone(), Id::new(id), out.clone()));
                        }
                    }
                    // The event names only a part of what changed.
                    "channel_updated" => {
                        let one = value["channel"].as_str().into_iter();
                        let more = value["channels"].as_array().into_iter().flatten();
                        for id in one.chain(more.filter_map(Value::as_str)) {
                            otel::spawn(channel_info(client.clone(), Id::new(id), out.clone()));
                        }
                    }
                    _ => {
                        // Slack tells about these only with the line in the channel.
                        let line = value["subtype"].as_str().unwrap_or_default();
                        if matches!(line, "channel_topic" | "channel_purpose" | "channel_name")
                            && let Some(id) = value["channel"].as_str()
                        {
                            otel::spawn(channel_info(client.clone(), Id::new(id), out.clone()));
                        }
                        if let Some(event) = live_event(&value) {
                            out.send(event);
                        }
                    }
                }
                Ok(None)
                });
                if let Some(end) = handled.await? {
                    return Ok(end);
                }
            }
            frame = frames.recv() => match frame {
                Some(Signal::Frame(frame)) => stream.send(text(frame)).await.map_err(network)?,
                Some(Signal::Reconnect) | None => return Ok(End::Closed),
                Some(signal) => {
                    if let Some(frame) = watched.add(signal) {
                        stream.send(text(frame)).await.map_err(network)?;
                    }
                }
            },
            _ = people.tick(), if greeted && watched.has_people() => {
                stream.send(text(watched.next_people())).await.map_err(network)?;
            }
            _ = ping.tick() => {
                if heard.elapsed() > SILENCE_LIMIT {
                    return Err(Error::Network("Slack stopped answering".into()));
                }
                ping_id += 1;
                stream.send(text(json!({"type": "ping", "id": ping_id}))).await.map_err(network)?;
            }
        }
    }
}

async fn channel_info(client: Client, channel: Id, out: Out) {
    // Zero asks for the channel even where Slack has not changed it.
    let wanted = json!({channel.as_str(): 0}).to_string();
    let params = [("updated_channels", wanted.as_str())];
    if let Ok(found) = client.call("conversations.genericInfo", &params).await {
        for channel in channels(&found["channels"]) {
            out.send(Event::Channel(Box::new(channel)));
        }
    }
}

async fn user_info(client: Client, user: Id, out: Out) {
    let args = json!({"include_profile_only_users": true, "updated_ids": {user.as_str(): 0}});
    let found = users(&found(&client, "users/info", args).await["results"]);
    if !found.is_empty() {
        out.send(Event::Users(found));
    }
}

/// A part of a thread, and whether Slack has replies before and after it.
async fn replies(
    client: &Client,
    channel: &Id,
    root: Ts,
    part: Part,
) -> Result<(Vec<Arc<Message>>, bool, bool), Error> {
    let thread = root.to_string();
    // Slack gives the replies next to a bound, and the newest ones where there is none.
    let page = async |bound: Option<(&'static str, Ts)>, limit: usize| {
        let limit = limit.to_string();
        let at = bound.map(|(name, ts)| (name, ts.to_string()));
        let mut params = vec![
            ("channel", channel.as_str()),
            ("ts", &thread),
            ("limit", &limit),
            ("inclusive", "true"),
            // The first message can be gone while its answers stay.
            ("include_tombstones", "true"),
            WITH_METADATA,
        ];
        params.extend(at.as_ref().map(|(name, ts)| (*name, ts.as_str())));
        let page = client.call("conversations.replies", &params).await?;
        let messages = Message::list_from_json(&page["messages"]);
        Ok::<_, Error>((messages, page["has_more"] == true))
    };
    let (mut messages, older, newer) = match part {
        Part::Start => {
            // Without a bound Slack gives the newest replies of a long thread, so ask from the root.
            let (messages, more) = page(Some(("oldest", root)), REPLIES).await?;
            if !more {
                let said = messages.first().map_or(0, |root| root.reply_count);
                let missing = i64::from(said) - (messages.len() as i64 - 1);
                trace::measure("thread_replies_missing", missing as f64);
            }
            (messages, false, more)
        }
        Part::End => {
            let (messages, more) = page(Some(("latest", Ts::now())), REPLIES).await?;
            (messages, more, false)
        }
        Part::Before(ts) => {
            let (messages, more) = page(Some(("latest", ts)), REPLIES).await?;
            (messages, more, false)
        }
        Part::After(ts) => {
            let (messages, more) = page(Some(("oldest", ts)), REPLIES).await?;
            (messages, false, more)
        }
        Part::Around(ts) => {
            let (before, after) = tokio::join!(
                page(Some(("latest", ts)), REPLIES / 2),
                page(Some(("oldest", ts)), REPLIES / 2),
            );
            let ((mut messages, older), (after, newer)) = (before?, after?);
            messages.extend(after);
            (messages, older, newer)
        }
    };
    messages.sort_by_key(|message| message.ts);
    messages.dedup_by_key(|message| message.ts);
    // A page with nothing new must not make the app ask for it again.
    let any = |fits: &dyn Fn(Ts) -> bool| messages.iter().any(|m| m.ts != root && fits(m.ts));
    let (older, newer) = match part {
        Part::Before(ts) => (older && any(&|at| at < ts), newer),
        Part::After(ts) => (older, newer && any(&|at| at > ts)),
        Part::Around(ts) => (older && any(&|at| at <= ts), newer && any(&|at| at > ts)),
        Part::Start | Part::End => (older, newer),
    };
    Ok((messages, older, newer))
}

async fn count_members(client: &Client, channel: Id, out: &Out) {
    let args = json!({"channel": channel, "as_admin": false});
    if let Ok(found) = client.edge("users/counts", args).await
        && let Some(people) = found["counts"]["people"].as_u64()
    {
        // `members` leaves out the people of other workspaces.
        let apps = found["counts"]["apps"].as_u64().unwrap_or(0);
        out.send(Event::MemberCount {
            channel,
            count: (people + apps) as u32,
        });
    }
}

/// For `client.channels`.
const CHANNEL_PARAMS: [(&str, &str); 1] = [("return_all_relevant_mpdms", "true")];

async fn refresh_sections(client: Client, out: Out) {
    // `users.channelSections.list` always says that no channel has a star.
    if let Ok(value) = client.call("client.channels", &CHANNEL_PARAMS).await
        && let Some(sections) = sections(&value["sections"])
    {
        out.send(Event::Sections(sections));
    }
}

fn refresh_counts(client: Client, out: Out) {
    otel::spawn(async move {
        if let Ok(value) = client.call("client.counts", &COUNT_PARAMS).await {
            out.send(Event::Counts(counts(value)));
        }
    });
}

/// Decodes a socket event. `None` means that Ruck has no use for it.
pub fn live_event(value: &Value) -> Option<Event> {
    let id = |key: &str| value[key].as_str().map(Id::new);
    let ts = |value: &Value| value.as_str().and_then(Ts::parse);
    let kind = value["type"].as_str()?;
    Some(match kind {
        "message" => {
            let channel = id("channel")?;
            match value["subtype"].as_str() {
                Some("message_changed" | "message_replied") => Event::Changed {
                    channel,
                    message: Arc::new(Message::from_json(&value["message"])?),
                },
                Some("message_locked") => Event::Locked {
                    channel,
                    ts: ts(&value["thread_ts"])?,
                    locked: value["is_locked"] == true,
                },
                Some("message_deleted") => Event::Deleted {
                    channel,
                    ts: ts(&value["deleted_ts"])?,
                },
                _ => Event::Message {
                    channel,
                    message: Arc::new(Message::from_json(value)?),
                },
            }
        }
        "reaction_added" | "reaction_removed" => Event::Reaction {
            channel: Id::new(value["item"]["channel"].as_str()?),
            ts: ts(&value["item"]["ts"])?,
            name: value["reaction"].as_str()?.to_owned(),
            user: id("user")?,
            added: kind == "reaction_added",
        },
        "pin_added" | "pin_removed" => {
            let item = &value["item"];
            Event::Pinned {
                channel: id("channel_id").or_else(|| item["channel"].as_str().map(Id::new))?,
                ts: ts(&item["message"]["ts"]).or_else(|| ts(&item["ts"]))?,
                by: (kind == "pin_added").then(|| id("user").unwrap_or_default()),
            }
        }
        "user_typing" => Event::Typing {
            channel: id("channel")?,
            thread: ts(&value["thread_ts"]),
            user: id("user")?,
        },
        "presence_change" => {
            let mut users: Vec<Id> = decode_each(value["users"].clone());
            users.extend(id("user"));
            Event::Presence {
                users,
                active: value["presence"] == "active",
            }
        }
        "channel_marked" | "group_marked" | "im_marked" | "mpim_marked" => Event::Marked {
            channel: id("channel")?,
            ts: ts(&value["ts"])?,
            mentions: value["mention_count_display"]
                .as_u64()
                .or_else(|| value["mention_count"].as_u64())
                .map(|count| count as u32),
            unread: value["unread_count_display"].as_u64().unwrap_or(0) > 0,
        },
        "thread_marked" => Event::ThreadMarked {
            channel: Id::new(value["subscription"]["channel"].as_str()?),
            root: ts(&value["subscription"]["thread_ts"])?,
            ts: ts(&value["subscription"]["last_read"])?,
        },
        "thread_subscribed" | "thread_unsubscribed" => Event::ThreadSubscribed {
            channel: Id::new(value["subscription"]["channel"].as_str()?),
            root: ts(&value["subscription"]["thread_ts"])?,
            on: kind == "thread_subscribed",
            last_read: ts(&value["subscription"]["last_read"]),
        },
        "update_global_thread_state" => Event::ThreadsState(ThreadsState::from_json(value)?),
        // Without a profile there is nothing to show yet.
        "user_change" | "team_join" | "user_profile_changed" | "user_status_changed"
            if value["user"]["profile"].is_object() =>
        {
            Event::Users(vec![User::from_json(&value["user"])?])
        }
        "channel_created" | "channel_joined" | "group_joined" | "im_created" | "mpim_joined" => {
            let mut channel = Channel::from_json(&value["channel"])?;
            channel.is_member = kind != "channel_created" || channel.is_member;
            Event::Channel(Box::new(channel))
        }
        "channel_left" | "group_left" | "channel_deleted" | "group_deleted" | "im_close"
        | "mpim_close" => Event::ChannelGone(id("channel")?),
        "channel_archive" | "group_archive" => {
            Event::ChannelNews(id("channel")?, ChannelNews::Archived)
        }
        "channel_unarchive" | "group_unarchive" => {
            Event::ChannelNews(id("channel")?, ChannelNews::Unarchived { by: id("user") })
        }
        "im_open" => {
            let channel = id("channel")?;
            match id("user") {
                Some(user) if channel.starts_with('D') => {
                    let channel = Channel::from_json(&json!({
                        "id": channel.as_str(),
                        "user": user.as_str(),
                        "is_im": true,
                        "is_open": true,
                    }))?;
                    Event::Channel(Box::new(channel))
                }
                _ => Event::ChannelNews(channel, ChannelNews::Opened),
            }
        }
        "mpim_open" => Event::ChannelNews(id("channel")?, ChannelNews::Opened),
        "channel_rename" | "group_rename" => {
            let channel = &value["channel"];
            let name = channel["name"].as_str()?.to_owned();
            Event::ChannelNews(Id::new(channel["id"].as_str()?), ChannelNews::Renamed(name))
        }
        "member_joined_channel" | "member_left_channel" => Event::Joined {
            channel: id("channel")?,
            user: id("user")?,
            joined: kind == "member_joined_channel",
        },
        "draft_create" | "draft_update" => {
            let draft = &value["draft"];
            match Draft::from_json(draft) {
                Some(draft) => Event::Draft(Box::new(draft)),
                None => Event::DraftGone(draft["id"].as_str()?.to_owned()),
            }
        }
        "draft_delete" | "draft_send" => {
            let id = value["draft_id"].as_str().or(value["draft"]["id"].as_str());
            Event::DraftGone(id?.to_owned())
        }
        "view_opened" | "view_updated" => {
            let text = |key: &str| value[key].as_str().map(str::to_owned);
            let view = View::from_json(&value["view"]);
            Event::View {
                token: (value["type"] == "view_opened")
                    .then(|| text("client_token").unwrap_or_default()),
                over: text("previous_view_id"),
                id: text("view_id").or_else(|| Some(view.as_ref()?.id.clone()))?,
                view: view.map(Box::new),
            }
        }
        "pref_change" => match value["name"].as_str()? {
            "muted_channels" => Event::Muted(muted_list(&value["value"])),
            "all_notifications_prefs" => Event::NotifyPrefs(notify_prefs(&value["value"])?),
            "preferred_skin_tone" => Event::SkinTone(skin_tone(&value["value"])),
            "emoji_use" | "frecency" => return None,
            name => Event::Pref(name.to_owned(), value["value"].clone()),
        },
        "file_change" | "file_public" => Event::FileChanged(id("file_id")?),
        "file_deleted" => Event::FileGone(id("file_id")?),
        "emoji_changed" if value["subtype"] == "add" => Event::Emoji(
            std::iter::once((
                value["name"].as_str()?.to_owned(),
                value["value"].as_str()?.to_owned(),
            ))
            .collect(),
        ),
        "emoji_changed" if value["subtype"] == "remove" => {
            let names = value["names"].as_array()?.iter();
            Event::EmojiGone {
                names: names.filter_map(|n| Some(n.as_str()?.to_owned())).collect(),
                new: CustomEmoji::default(),
            }
        }
        "emoji_changed" if value["subtype"] == "rename" => {
            let name = value["new_name"].as_str()?.to_owned();
            let picture = value["value"].as_str().map(str::to_owned);
            Event::EmojiGone {
                names: vec![value["old_name"].as_str()?.to_owned()],
                new: picture.map(|picture| (name, picture)).into_iter().collect(),
            }
        }
        "subteam_created" | "subteam_updated" => Event::Usergroups(
            Usergroup::from_json(&value["subteam"])
                .into_iter()
                .collect(),
        ),
        "sh_room_join" | "sh_room_leave" | "sh_room_update" => {
            let mut huddle = Huddle::from_json(&value["room"])?;
            if let Some(channel) = value["huddle"]["channel_id"].as_str() {
                huddle.channel = Id::new(channel);
            }
            Event::Huddle {
                huddle: Box::new(huddle),
                by: id("user"),
                joined: match kind {
                    "sh_room_join" => Some(true),
                    "sh_room_leave" => Some(false),
                    _ => None,
                },
            }
        }
        "huddle_invite" => Event::HuddleInvite {
            channel: id("channel_id")?,
            from: id("sender_user_id")?,
        },
        "huddle_invite_cancel" => Event::HuddleInviteGone(id("channel_id")?),
        // Only these. Others, such as `reconnect_url`, carry credentials.
        "manual_presence_change"
        | "view_closed"
        | "list_record_created"
        | "list_record_updated"
        | "list_record_removed"
        | "list_records_archived"
        | "list_cells_updated"
        | "list_contents_merged"
        | "activity"
        | "activity_clear_all_completed"
        | "activity_views_updated"
        | "saved_added"
        | "saved_updated"
        | "saved_due"
        | "saved_deleted"
        | "saved_clear"
        | "saved_bulk_updated" => Event::Other {
            kind: kind.to_owned(),
            value: value.clone(),
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_starred_channel_is_in_one_section() {
        let value = json!({"channel_sections": [
            {"channel_section_id": "A", "name": "a", "type": "standard", "channel_ids": ["C1", "C2"]},
            {"channel_section_id": "B", "name": "", "type": "stars", "channel_ids": ["C2", "C3"]},
        ]});
        let sections = sections(&value).unwrap();
        let channels = sections.iter().map(|section| &*section.channels);
        let ids = |ids: &[&str]| Vec::from_iter(ids.iter().copied().map(Id::new));
        assert_eq!(Vec::from_iter(channels), [ids(&["C1"]), ids(&["C2", "C3"])]);
    }

    #[test]
    fn slack_tells_about_the_people_that_the_app_met_last() {
        let person = |at: usize| Id::new(&format!("U{at}"));
        let mut watched = Watched::default();
        let mut told = FxHashSet::default();
        // The user goes through many channels, and then back to the first.
        for start in (0..2_500).step_by(50).chain([0]) {
            watched.add(Signal::People((start..start + 50).map(person).collect()));
            // Slack takes less than what comes.
            for _ in 0..usize::from(start % 100 == 0) {
                ask(&mut watched, &mut told);
            }
        }
        while watched.has_people() {
            ask(&mut watched, &mut told);
        }
        let last = (0..50).chain(2_500 - (MOST_PEOPLE - 50)..2_500);
        assert_eq!(told, last.map(person).collect());

        // A new socket knows nobody.
        watched.renew();
        let mut again = FxHashSet::default();
        while watched.has_people() {
            ask(&mut watched, &mut again);
        }
        assert_eq!(again, told);
    }

    fn ask(watched: &mut Watched, told: &mut FxHashSet<Id>) {
        let frame = watched.next_people();
        let ids = frame["ids"].as_array().unwrap();
        assert!(!ids.is_empty() && ids.len() <= USERS_PER_CALL);
        for id in ids.iter().filter_map(Value::as_str).map(Id::new) {
            if frame["subtype"] == "user_change_subscribe_request" {
                told.insert(id);
            } else {
                assert!(told.remove(&id), "Slack never told about {id:?}");
            }
        }
        assert!(told.len() <= MOST_PEOPLE);
    }
}

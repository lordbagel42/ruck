//! Desktop notifications for direct messages, mentions and followed threads.

use std::sync::{Mutex, mpsc};

use rune::Tx;
use rune_notify::{Click, Identity, Notification};
use rustc_hash::FxHashSet;
use taut_slack::engine::Event;
use taut_slack::model::Message;
use taut_slack::store::Level;
use taut_slack::{Id, Ts};

use crate::messages::body;
use crate::state::{Page, State};
use crate::ui;

/// Longer texts do not fit in a notification.
const MAX_TEXT: usize = 280;

#[derive(Default)]
pub struct Notifier {
    clicks: Option<mpsc::Receiver<Click>>,
    /// Conversations with a notification on the screen.
    shown: FxHashSet<Id>,
}

/// Tells the system who posts. Call it before the window opens.
pub fn register() {
    if let Err(error) = rune_notify::register(&Identity::new("app.taut.native", "Taut")) {
        eprintln!("taut: no notifications: {error}");
    }
}

/// Listens for clicks on notifications.
pub fn start(s: &mut State) {
    if rune::is_headless() {
        return;
    }
    let (send, receive) = mpsc::channel();
    let (send, waker) = (Mutex::new(send), s.waker.clone());
    rune_notify::on_click(move |click| {
        let sent = send.lock().is_ok_and(|send| send.send(click).is_ok());
        if let Some(waker) = waker.as_ref().filter(|_| sent) {
            waker();
        }
    });
    s.notifier.clicks = Some(receive);
}

/// Opens the message whose notification the user clicked.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let clicks = s.notifier.clicks.as_ref();
    let Some(click) = clicks.and_then(|clicks| clicks.try_iter().last()) else {
        return false;
    };
    let get = |key: &str| {
        let found = click.info.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| value.as_str())
    };
    tx.focus_window("main");
    let (Some(channel), Some(ts)) = (get("channel"), get("ts").and_then(Ts::parse)) else {
        return true;
    };
    // The user can have changed to another workspace since.
    if s.store().channel(channel).is_some() {
        let channel = Id::new(channel);
        match get("thread").and_then(Ts::parse) {
            Some(root) => {
                s.open_channel(&channel, tx);
                s.open_thread(&channel, root, tx);
            }
            None => s.open_message(&channel, ts, tx),
        }
    }
    true
}

/// Whether a message deserves a notification.
fn wanted(s: &State, channel: &Id, message: &Message) -> bool {
    let store = s.store();
    if !s.prefs.notifications || message.is_system() || message.ephemeral || message.is_deleted() {
        return false;
    }
    if message.user.as_ref() == Some(&store.me) || store.is_muted(channel) {
        return false;
    }
    let thread = message.thread_ts.filter(|_| message.is_reply());
    let open = s.shared.open.borrow();
    let on_screen = s.window_focused
        && match thread {
            Some(root) => open.thread == Some(root),
            None => s.page == Page::Channel(channel.clone()),
        };
    let followed = thread.is_some_and(|root| {
        store
            .message(channel, root)
            .is_some_and(|root| root.subscribed)
    });
    !on_screen
        && (followed || store.level(channel) == Level::All || store.mentions_me(channel, message))
}

/// A message arrived and is in the store.
pub fn landed(s: &mut State, event: &Event) {
    let Event::Message { channel, message } = event else {
        return;
    };
    if !wanted(s, channel, message) {
        return;
    }
    let Some(notification) = compose(s, channel, message) else {
        return;
    };
    s.notifier.shown.insert(channel.clone());
    if !rune::is_headless() {
        // The system's notification service can be slow to answer.
        std::thread::spawn(move || rune_notify::post(&notification));
    }
}

fn compose(s: &State, channel: &Id, message: &Message) -> Option<Notification> {
    let author = ui::author(s, message);
    let direct = s.store().channel(channel)?.user.is_some();
    let title = match (direct, message.is_reply()) {
        (true, false) => author,
        (true, true) => format!("{author} in a thread"),
        (false, false) => format!("{author} in {}", place(s, channel)),
        (false, true) => format!("{author} in a thread in {}", place(s, channel)),
    };
    let mut text = body::plain(s, &message.body);
    if text.trim().is_empty() {
        let file = message.files.first().map(|file| file.label());
        let attached = message.attachments.first();
        let attached = attached.and_then(|attachment| attachment.title.as_deref());
        text = file.or(attached).unwrap_or("Sent a message").to_owned();
    }
    if let Some((end, _)) = text.char_indices().nth(MAX_TEXT) {
        text.truncate(end);
        text.push('…');
    }
    let mut notification = Notification::new(format!("{channel}-{}", message.ts), title)
        .body(text)
        .group(channel.as_str())
        .sound(s.prefs.notification_sound)
        .info("channel", channel.as_str())
        .info("ts", message.ts.to_string());
    if let Some(root) = message.thread_ts.filter(|_| message.is_reply()) {
        notification = notification.info("thread", root.to_string());
    }
    Some(notification)
}

fn place(s: &State, channel: &Id) -> String {
    let name = s.channel_name(channel);
    let direct = s.store().channel(channel).is_some_and(|c| c.is_dm());
    if direct {
        name.to_string()
    } else {
        format!("#{name}")
    }
}

/// The user reads a conversation, so its notifications have done their work.
pub fn clear(s: &mut State, channel: &Id) {
    if s.notifier.shown.remove(channel) && !rune::is_headless() {
        let group = channel.to_string();
        std::thread::spawn(move || rune_notify::remove_group(&group));
    }
}

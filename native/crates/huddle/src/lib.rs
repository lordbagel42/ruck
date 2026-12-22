//! Calls over Amazon Chime, the service behind Slack huddles.
//!
//! This crate knows nothing about Slack and shows nothing. Give [`join`] the credentials of one
//! attendee: a thread then holds the connection and the sound, answers through events, and takes
//! commands until the call ends.

pub mod audio;
mod call;
mod playout;
pub mod signal;

pub use audio::{Device, Devices, Fake, Voice};
use tokio::sync::mpsc;

/// What a meeting gives to one attendee. The token is a secret.
#[derive(Clone)]
pub struct Credentials {
    pub attendee: String,
    pub token: String,
    pub signaling_url: String,
    pub audio_host: String,
}

/// Someone in the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub attendee: String,
    /// The name that the meeting's owner gave them. Slack puts the team, room and user in it.
    pub user: String,
    pub muted: bool,
}

/// A message from another attendee, as [`Command::Send`] sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub topic: String,
    pub data: Vec<u8>,
    pub attendee: String,
    pub user: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Sound flows now.
    Connected,
    /// The connection broke, and the call tries to make a new one.
    Reconnecting,
    /// Everyone in the call, after each change.
    People(Vec<Person>),
    /// How loud each attendee speaks, from 0 to 1. The others are silent.
    Levels(Vec<(String, f32)>),
    Message(Message),
    /// Whether there is a microphone to speak into.
    Microphone(bool),
    /// The last event.
    Ended(End),
}

/// Why a call ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Left,
    /// The meeting is over for everyone.
    Over,
    /// Someone removed us.
    Removed,
    /// The same person joined on another device.
    Elsewhere,
    Failed(String),
}

pub enum Command {
    Mute(bool),
    Devices(Devices),
    Send {
        topic: String,
        data: Vec<u8>,
        /// How long someone who joins later still gets it.
        lifetime_ms: u32,
    },
    Leave,
}

/// A running call. The call ends when this is dropped.
pub struct Call {
    commands: mpsc::UnboundedSender<Command>,
}

impl Call {
    pub fn send(&self, command: Command) {
        // After the end nobody listens, and there is nothing left to command.
        let _ = self.commands.send(command);
    }
}

/// Joins a call. `event` runs on the thread of the call, so it must return quickly.
pub fn join(
    credentials: Credentials,
    devices: Devices,
    muted: bool,
    event: impl FnMut(Event) + Send + 'static,
) -> std::io::Result<Call> {
    let (commands, inbox) = mpsc::unbounded_channel();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("huddle".into())
        .spawn(move || {
            runtime.block_on(call::run(
                credentials,
                devices,
                muted,
                inbox,
                Box::new(event),
            ));
        })?;
    Ok(Call { commands })
}

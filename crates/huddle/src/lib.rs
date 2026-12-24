//! Calls over Amazon Chime, the service behind Slack huddles.
//!
//! This crate knows nothing about Slack and shows nothing. Give [`join`] the credentials of one
//! attendee: a thread then holds the connection and the sound, answers through events, and takes
//! commands until the call ends. Videos have threads of their own: one decodes the videos of the
//! others, and each video that we send has one to take pictures and one to encode them.

mod allow;
pub mod audio;
mod call;
pub mod check;
pub mod clip;
mod codec;
#[cfg(not(target_os = "linux"))]
mod desktop;
mod effect;
mod fake;
mod film;
#[cfg(target_os = "linux")]
mod linux;
pub mod listen;
mod mix;
mod mp4;
mod picture;
mod pixels;
mod playout;
mod sdp;
pub mod signal;
#[cfg(test)]
mod speed;
mod steps;
pub mod turn;
mod view;

pub use allow::renew_access;
pub use audio::{Device, Devices, Fake, Voice};
pub use effect::{Backdrop, Scenery};
pub use fake::Scene;
pub use film::{Film, Input, cameras, screens};
pub use mix::Mixer;
pub use picture::{Picture, Pool, Show};
use std::time::Duration;
pub use steps::{Step, Way, observe};
use tokio::sync::mpsc;
pub use view::Watch;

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

/// A camera or a shared screen of somebody else.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Video {
    pub stream: u32,
    pub attendee: String,
    /// The same name as the one of the [`Person`].
    pub user: String,
    pub screen: bool,
    /// What its owner said about the size. It can be 0.
    pub size: (u32, u32),
}

/// What our own camera or screen does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filming {
    /// Pictures of this size come.
    Runs(usize, usize),
    /// They ended by themselves, for example because the user stopped the share on the desktop.
    Ended,
    /// There is no camera.
    Missing,
    /// The system does not let Ruck use the camera.
    Forbidden,
    Failed(String),
}

impl From<codec::Error> for Filming {
    fn from(error: codec::Error) -> Self {
        if error.is::<film::Missing>() {
            Self::Missing
        } else if error.is::<film::Forbidden>() {
            Self::Forbidden
        } else {
            Self::Failed(error.to_string())
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// Sound flows now.
    Connected,
    /// The connection broke for this reason, and the call tries to make a new one.
    Reconnecting(String),
    /// Everyone in the call, after each change.
    People(Vec<Person>),
    /// How loud each attendee speaks, from 0 to 1. The others are silent.
    Levels(Vec<(String, f32)>),
    Message(Message),
    /// Whether there is a microphone to speak into.
    Microphone(bool),
    /// The system does not let Ruck use the microphone.
    Unheard,
    /// Every video of the others, after each change.
    Videos(Vec<Video>),
    Film(Filming),
    /// How well the connection works, once a second.
    Health(Health),
    /// How loud the microphone is, from 0 to 1, also while muted. It comes after
    /// [`Command::Listen`], ten times a second.
    Heard(f32),
    /// The last event.
    Ended(End),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Health {
    /// The time to the server and back.
    pub latency: Option<Duration>,
    /// How unevenly the sound arrives.
    pub jitter: Duration,
    /// The part of the sound that got lost in either direction, from 0 to 1.
    pub lost: f32,
    /// The time from the arrival of a sound until the speaker plays it.
    pub delay: Duration,
    /// Whether our own video reaches the server.
    pub seen: bool,
    /// Whether the packets go through a relay.
    pub relayed: bool,
    /// How many packets came from the server.
    pub packets: u32,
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
    /// The videos to receive from now on. The others cost nothing.
    Watch(Vec<Watch>),
    /// Turns our own video on or off.
    Film(Option<Film>),
    /// Starts or stops [`Event::Heard`].
    Listen(bool),
    /// Plays a short sound that only the user hears.
    TestSpeaker,
    Leave,
}

impl std::fmt::Display for Command {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mute(on) => write!(f, "mute {on}"),
            Self::Devices(it) => write!(f, "devices {:?} and {:?}", it.input, it.output),
            // The frame that carries it is a step of its own.
            Self::Send { topic, data, .. } => write!(f, "send {} bytes to {topic}", data.len()),
            Self::Watch(watches) => {
                let streams = watches.iter().map(|watch| watch.stream);
                write!(f, "watch {:?}", streams.collect::<Vec<_>>())
            }
            Self::Film(None) => f.write_str("stop own video"),
            Self::Film(Some(film)) => {
                let (width, height) = film.most;
                let (fps, kbps) = (film.fps, film.kbps);
                write!(
                    f,
                    "send {:?} with up to {width}x{height}, {fps} a second, {kbps} kbit/s",
                    film.input
                )
            }
            Self::Listen(on) => write!(f, "listen {on}"),
            Self::TestSpeaker => f.write_str("test speaker"),
            Self::Leave => f.write_str("leave"),
        }
    }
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

/// A film that nobody but its user sees.
pub struct Preview(#[expect(dead_code, reason = "it runs until it is dropped")] film::Studio);

/// Shows a film in its own place, without a call.
pub fn preview(film: Film, news: impl Fn(Filming) + Send + 'static) -> std::io::Result<Preview> {
    let studio = film::Studio::new(film, move |told| match told {
        film::News::Runs(width, height) => news(Filming::Runs(width, height)),
        film::News::Ended(Ok(())) => news(Filming::Ended),
        film::News::Ended(Err(error)) => news(error.into()),
        film::News::Frame(_) => {}
    });
    studio.map(Preview)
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

/// Shares a screen in a call that `credentials` belong to. Chime takes a share as one more
/// attendee, so this is a call of its own, without sound. It ends when its film ends.
pub fn share(
    credentials: &Credentials,
    film: Film,
    event: impl FnMut(Event) + Send + 'static,
) -> std::io::Result<Call> {
    let mark = |text: &str| format!("{text}{}", signal::CONTENT);
    let credentials = Credentials {
        attendee: mark(&credentials.attendee),
        token: mark(&credentials.token),
        ..credentials.clone()
    };
    let devices = Devices {
        silent: true,
        ..Devices::default()
    };
    let call = join(credentials, devices, true, event)?;
    call.send(Command::Film(Some(film)));
    Ok(call)
}

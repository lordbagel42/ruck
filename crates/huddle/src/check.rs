//! The microphone and the speaker without a call, and a test of everything that a huddle needs.

use std::{
    net::{TcpStream, ToSocketAddrs},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel},
    time::{Duration, Instant},
};

use crate::{
    Call, Command, Credentials, Devices, End, Event, Film, Filming, Input,
    audio::Audio,
    film::{News as Shot, Studio},
};

/// The steps of the sound.
const STEP: Duration = Duration::from_millis(10);
/// How long one part may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// How long the user may think, for example about which screen to share.
const THINKING: Duration = Duration::from_secs(90);

/// The sound of this machine for its user alone. It stops when this is dropped.
pub struct Trial(Sender<Command>);

impl Trial {
    /// Takes [`Command::Devices`] and [`Command::TestSpeaker`].
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
    }
}

/// Listens to the microphone. `event` gets [`Event::Microphone`] and [`Event::Heard`].
pub fn listen(
    devices: Devices,
    mut event: impl FnMut(Event) + Send + 'static,
) -> std::io::Result<Trial> {
    let (sender, inbox) = channel();
    let listen = move || {
        let Ok(mut audio) = Audio::new(devices, true) else {
            return;
        };
        let mut microphone = None;
        for step in 0_u32.. {
            loop {
                match inbox.try_recv() {
                    Ok(Command::Devices(devices)) => audio.set_devices(devices),
                    Ok(Command::TestSpeaker) => audio.test_speaker(),
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return,
                }
            }
            audio.tick(Instant::now(), |_| {});
            if microphone.replace(audio.has_mic()) != Some(audio.has_mic()) {
                event(Event::Microphone(audio.has_mic()));
            }
            if step.is_multiple_of(10) {
                event(Event::Heard(audio.level));
            }
            std::thread::sleep(STEP);
        }
    };
    std::thread::Builder::new()
        .name("huddle-trial".into())
        .spawn(listen)?;
    Ok(Trial(sender))
}

/// What the test tries, in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Microphone,
    /// The user says whether they hear the sound.
    Speaker,
    Camera,
    Sizes,
    Sound,
    Video,
    Screen,
    Udp,
    Tcp,
}

impl Part {
    pub const ALL: [Self; 9] = [
        Self::Microphone,
        Self::Speaker,
        Self::Camera,
        Self::Sizes,
        Self::Sound,
        Self::Video,
        Self::Screen,
        Self::Udp,
        Self::Tcp,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Good,
    Failed,
    /// There is no such device, or the user may not use it.
    Denied,
    /// The call did not come to life.
    Unconnected,
    /// The pictures did not reach the server.
    Unsent,
    /// No way to the server exists for the sound.
    NoWay,
    Late,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    Began(Part),
    /// The largest picture that the camera gives.
    Size(usize, usize),
    Ended(Part, Outcome),
}

/// What the test uses.
pub struct Kit {
    pub devices: Devices,
    pub camera: Input,
    pub screen: Input,
    /// A meeting that nobody else is in.
    pub credentials: Credentials,
}

/// A running test. It stops when this is dropped.
pub struct Check(Sender<bool>);

impl Check {
    /// Whether the user hears the sound of [`Part::Speaker`].
    pub fn hears(&self, yes: bool) {
        let _ = self.0.send(yes);
    }
}

pub fn run(kit: Kit, news: impl Fn(News) + Send + 'static) -> std::io::Result<Check> {
    let (sender, answers) = channel();
    std::thread::Builder::new()
        .name("huddle-check".into())
        .spawn(move || {
            let mut test = Test {
                kit,
                answers,
                size: None,
                call: None,
                connected: false,
            };
            for part in Part::ALL {
                news(News::Began(part));
                let Some(outcome) = test.part(part) else {
                    return;
                };
                if part == Part::Camera
                    && let Some((width, height)) = test.size
                {
                    news(News::Size(width, height));
                }
                news(News::Ended(part, outcome));
            }
        })?;
    Ok(Check(sender))
}

struct Test {
    kit: Kit,
    answers: Receiver<bool>,
    size: Option<(usize, usize)>,
    call: Option<(Call, Receiver<Event>)>,
    connected: bool,
}

impl Test {
    /// Nobody waits for the result any more.
    fn is_over(&self) -> bool {
        self.answers.try_recv() == Err(TryRecvError::Disconnected)
    }

    /// Follows events until one of them decides. There is none when the test is over.
    fn wait<T>(
        &self,
        events: &Receiver<T>,
        most: Duration,
        decide: impl Fn(T) -> Option<Outcome>,
    ) -> Option<Outcome> {
        let begun = Instant::now();
        while begun.elapsed() < most {
            if self.is_over() {
                return None;
            }
            match events.recv_timeout(STEP * 10) {
                Ok(event) => {
                    if let Some(outcome) = decide(event) {
                        return Some(outcome);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Some(Outcome::Failed),
            }
        }
        Some(Outcome::Late)
    }

    fn part(&mut self, part: Part) -> Option<Outcome> {
        Some(match part {
            Part::Microphone => {
                let devices = Devices {
                    only_records: true,
                    ..self.kit.devices.clone()
                };
                match Audio::new(devices, true) {
                    Ok(audio) if audio.has_mic() => Outcome::Good,
                    Ok(_) => Outcome::Denied,
                    Err(_) => Outcome::Failed,
                }
            }
            Part::Speaker => return self.speaker(),
            Part::Camera => return self.camera(),
            Part::Sizes => match self.size {
                Some(_) => Outcome::Good,
                None => Outcome::Denied,
            },
            Part::Sound => return self.sound(),
            Part::Video => return self.video(),
            Part::Screen => {
                let outcome = self.screen();
                if let Some((call, events)) = self.call.take() {
                    call.send(Command::Leave);
                    // The server hears it before the next huddle starts.
                    let _ = events.iter().find(|event| matches!(event, Event::Ended(_)));
                }
                return outcome;
            }
            // The sound and the videos only take this way.
            Part::Udp if self.connected => Outcome::Good,
            Part::Udp => Outcome::NoWay,
            Part::Tcp if self.reaches_server() => Outcome::Good,
            Part::Tcp => Outcome::Unconnected,
        })
    }

    /// Repeats a sound until the user says whether they hear it.
    fn speaker(&self) -> Option<Outcome> {
        let Ok(mut audio) = Audio::new(self.kit.devices.clone(), true) else {
            return Some(Outcome::Failed);
        };
        if !audio.has_speaker() {
            return Some(Outcome::Failed);
        }
        loop {
            match self.answers.try_recv() {
                Ok(true) => return Some(Outcome::Good),
                Ok(false) => return Some(Outcome::Failed),
                Err(TryRecvError::Disconnected) => return None,
                Err(TryRecvError::Empty) => {}
            }
            if !audio.tests_speaker() {
                audio.test_speaker();
            }
            audio.tick(Instant::now(), |_| {});
            std::thread::sleep(STEP);
        }
    }

    fn camera(&mut self) -> Option<Outcome> {
        let (sender, shots) = channel();
        let film = Film {
            // The camera then gives its largest pictures.
            most: (3840, 2160),
            ..Film::new(self.kit.camera.clone(), None)
        };
        let studio = Studio::new(film, move |shot| {
            let _ = sender.send(match shot {
                Shot::Runs(width, height) => Filming::Runs(width, height),
                Shot::Frame(_) => return,
                Shot::Ended(Ok(())) => Filming::Ended,
                Shot::Ended(Err(error)) => error.into(),
            });
        });
        let Ok(_studio) = studio else {
            return Some(Outcome::Failed);
        };
        let size = std::cell::Cell::new(None);
        let outcome = self.wait(&shots, PATIENCE, |film| match film {
            Filming::Runs(width, height) => {
                size.set(Some((width, height)));
                Some(Outcome::Good)
            }
            other => stopped(&other),
        });
        self.size = size.get();
        outcome
    }

    fn sound(&mut self) -> Option<Outcome> {
        let (sender, events) = channel();
        let (credentials, devices) = (self.kit.credentials.clone(), self.kit.devices.clone());
        let call = crate::join(credentials, devices, true, move |event| {
            let _ = sender.send(event);
        });
        let Ok(call) = call else {
            return Some(Outcome::Failed);
        };
        let outcome = self.wait(&events, PATIENCE, |event| match event {
            // It comes once the connection carried sound for a while.
            Event::Health(_) => Some(Outcome::Good),
            Event::Ended(End::Left) => Some(Outcome::Failed),
            Event::Ended(_) => Some(Outcome::Unconnected),
            _ => None,
        });
        self.connected = outcome == Some(Outcome::Good);
        self.call = self.connected.then_some((call, events));
        outcome
    }

    fn video(&self) -> Option<Outcome> {
        let Some((call, events)) = &self.call else {
            return Some(Outcome::Unconnected);
        };
        if self.size.is_none() {
            return Some(Outcome::Denied);
        }
        call.send(Command::Film(Some(Film::new(
            self.kit.camera.clone(),
            None,
        ))));
        let outcome = self.wait(events, PATIENCE, arrived);
        call.send(Command::Film(None));
        outcome.map(|outcome| match outcome {
            Outcome::Late => Outcome::Unsent,
            other => other,
        })
    }

    fn screen(&self) -> Option<Outcome> {
        if self.call.is_none() {
            return Some(Outcome::Unconnected);
        }
        let (sender, events) = channel();
        let film = Film::new(self.kit.screen.clone(), None);
        let share = crate::share(&self.kit.credentials, film, move |event| {
            let _ = sender.send(event);
        });
        let Ok(share) = share else {
            return Some(Outcome::Failed);
        };
        let outcome = self.wait(&events, THINKING, arrived);
        share.send(Command::Leave);
        outcome
    }

    fn reaches_server(&self) -> bool {
        let url = &self.kit.credentials.signaling_url;
        let (scheme, rest) = url.split_once("://").unwrap_or(("wss", url));
        let host = rest.split(['/', '?']).next().unwrap_or_default();
        let port = if scheme == "ws" { 80 } else { 443 };
        let found = if host.contains(':') {
            host.to_socket_addrs()
        } else {
            (host, port).to_socket_addrs()
        };
        let mut found = found.into_iter().flatten();
        found.any(|address| TcpStream::connect_timeout(&address, PATIENCE / 2).is_ok())
    }
}

/// Whether the pictures of a video end here.
fn stopped(film: &Filming) -> Option<Outcome> {
    match film {
        Filming::Runs(..) => None,
        Filming::Missing | Filming::Forbidden => Some(Outcome::Denied),
        Filming::Ended | Filming::Failed(_) => Some(Outcome::Failed),
    }
}

/// Whether our own video reached the server.
fn arrived(event: Event) -> Option<Outcome> {
    match event {
        Event::Health(health) if health.seen => Some(Outcome::Good),
        Event::Film(film) => stopped(&film),
        Event::Ended(_) => Some(Outcome::Unconnected),
        _ => None,
    }
}

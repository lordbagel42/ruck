//! The media server of a huddle, with the socket protocol and the WebRTC side of Amazon Chime.
//!
//! Every attendee has a task with its own WebRTC connection. A task passes packets on to the
//! others and never decodes them: you hear whoever is loudest, where Chime mixes everyone. The
//! oddities of Chime's answers are copied on purpose, so a client that trips over them fails here.

use std::{
    collections::{BTreeMap, HashMap},
    net::SocketAddr,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use axum::{
    extract::{
        Path, State as Shared,
        ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use str0m::{
    Candidate, Event, Input, Output, Rtc, RtcError,
    change::SdpOffer,
    media::{Frequency, KeyframeRequestKind, MediaData, MediaTime, Mid},
    net::{Protocol, Receive},
};
use taut_huddle::signal::{self, Duplex, Frame, Kind, Media, PingKind};
use taut_huddle::{Command, Credentials, Devices, Fake, Film, Scene, Voice};
use tokio::{
    net::UdpSocket,
    sync::mpsc,
    time::{interval, sleep_until},
};

use crate::server::State;

/// How long a dropped attendee keeps its place, and an empty huddle stays open.
const GRACE: Duration = Duration::from_secs(4);
/// How long a server that hangs keeps its sockets open.
const HANG: Duration = Duration::from_secs(12);
/// Someone louder takes over after this much silence of the one who speaks.
const HOLD: Duration = Duration::from_millis(200);

/// What one attendee's task tells another's.
#[derive(Clone)]
enum Cast {
    Frame(Arc<Frame>),
    Sound(Arc<MediaData>, String),
    Picture(Arc<MediaData>, u32),
    /// Somebody who watches this stream needs a whole picture.
    Refresh(u32),
    /// Ends the call with this audio status, or drops the socket without a word.
    Stop(Option<u32>),
    /// The server hangs: no answer and no packet, until it drops the socket.
    Hang,
}

struct Peer {
    attendee: String,
    user: String,
    muted: bool,
    /// The last loudness in dB, and when it arrived.
    level: (i8, Instant),
    streams: Vec<signal::Stream>,
    inbox: mpsc::UnboundedSender<Cast>,
}

#[derive(Default)]
struct Meeting {
    /// Attendees by the number of their sound stream.
    peers: BTreeMap<u32, Peer>,
    next: u32,
}

#[derive(Clone, Default)]
pub struct Meetings(Arc<Mutex<HashMap<String, Meeting>>>);

impl Meetings {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, Meeting>> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Lets the server of a meeting hang for everyone in it.
    pub fn hang(&self, meeting: &str) {
        if let Some(meeting) = self.lock().get(meeting) {
            meeting.cast(None, &Cast::Hang);
        }
    }

    /// Stops everyone in a meeting, or one user.
    pub fn stop(&self, meeting: &str, user: Option<&str>, status: Option<u32>) {
        if let Some(meeting) = self.lock().get(meeting) {
            for peer in meeting.peers.values() {
                if user.is_none_or(|user| peer.user.ends_with(user)) {
                    let _ = peer.inbox.send(Cast::Stop(status));
                }
            }
        }
    }
}

impl Meeting {
    fn cast(&self, from: Option<u32>, cast: &Cast) {
        for (id, peer) in &self.peers {
            if Some(*id) != from {
                let _ = peer.inbox.send(cast.clone());
            }
        }
    }

    fn frame(&self, from: Option<u32>, frame: Frame) {
        self.cast(from, &Cast::Frame(Arc::new(frame)));
    }

    /// Every stream that an attendee can watch.
    fn index(&self, me: u32) -> Frame {
        let others = self.peers.iter().filter(|(id, _)| **id != me);
        Frame {
            index: Some(signal::Index {
                at_capacity: Some(false),
                sources: others.flat_map(|(_, peer)| peer.streams.clone()).collect(),
                participants: Some(self.peers.len() as u32),
                codecs: vec![3],
                ..Default::default()
            }),
            ..Frame::new(Kind::Index)
        }
    }

    fn send_index(&self) {
        for (id, peer) in &self.peers {
            let _ = peer.inbox.send(Cast::Frame(Arc::new(self.index(*id))));
        }
    }
}

fn person(id: u32, peer: &Peer) -> signal::AudioStream {
    signal::AudioStream {
        stream_id: Some(id),
        attendee_id: Some(peer.attendee.clone()),
        external_user_id: Some(peer.user.clone()),
        muted: Some(peer.muted),
        ..Default::default()
    }
}

fn people(streams: Vec<signal::AudioStream>) -> Frame {
    Frame {
        audio_streams: Some(signal::AudioStreams { streams }),
        ..Frame::new(Kind::AudioStreamIdInfo)
    }
}

/// A made-up person in a huddle, who uses the real client with a made-up voice.
pub struct Guest {
    meeting: String,
    user: String,
    credentials: Credentials,
    call: taut_huddle::Call,
    screen: Option<taut_huddle::Call>,
}

impl State {
    /// Lets another user come into a channel's huddle, which starts when there is none.
    pub(crate) fn join_as(
        &self,
        user: &str,
        channel: &str,
        thread: Option<&str>,
        voice: Voice,
        muted: bool,
    ) -> Result<(), &'static str> {
        let answer = self.change(|world| world.join_huddle(user, channel, thread, &self.base))?;
        let text = |path: &str| {
            answer
                .pointer(path)
                .and_then(|value| value.as_str())
                .unwrap_or_default()
                .to_owned()
        };
        let place = "/call/free_willy/meeting/MediaPlacement";
        let credentials = Credentials {
            attendee: text("/call/free_willy/attendee/AttendeeId"),
            token: text("/call/free_willy/attendee/JoinToken"),
            signaling_url: text(&format!("{place}/SignalingUrl")),
            audio_host: text(&format!("{place}/AudioHostUrl")),
        };
        let devices = Devices {
            fake: Some(Fake {
                voice,
                ..Fake::default()
            }),
            ..Devices::default()
        };
        let call = taut_huddle::join(credentials.clone(), devices, muted, |_| {})
            .map_err(|_| "no_thread")?;
        self.guests
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push(Guest {
                meeting: text("/call/call_id"),
                user: user.into(),
                credentials,
                call,
                screen: None,
            });
        Ok(())
    }

    /// Turns the camera or the shared screen of a guest on or off.
    pub(crate) fn film(&self, user: &str, screen: bool, on: bool) {
        let scene = if screen {
            Scene::Screen
        } else {
            // Each person has a wall of another colour.
            let walls = [
                [96, 125, 139],
                [141, 110, 99],
                [92, 107, 192],
                [102, 140, 90],
            ];
            Scene::Person(walls[user.bytes().map(usize::from).sum::<usize>() % walls.len()])
        };
        let film = on.then(|| Film::new(taut_huddle::Input::Fake(scene), None));
        let mut guests = self.guests.lock().unwrap_or_else(|p| p.into_inner());
        for guest in guests.iter_mut().filter(|guest| guest.user == user) {
            if !screen {
                guest.call.send(Command::Film(film.clone()));
                continue;
            }
            if let Some(old) = guest.screen.take() {
                old.send(Command::Leave);
            }
            let film = film.clone();
            guest.screen =
                film.and_then(|film| taut_huddle::share(&guest.credentials, film, |_| {}).ok());
            if guest.screen.is_some() {
                // The same as from Slack's desktop app: what the guest shares, and that the others
                // can draw on it.
                let text =
                    |tag: u8, text: &str| [&[tag, text.len() as u8], text.as_bytes()].concat();
                let own = &guest.credentials.attendee;
                let shared = [text(0x0a, "desktop:screen"), text(0x12, own)].concat();
                for data in [
                    [&[0x7a, shared.len() as u8], &shared[..]].concat(),
                    vec![0x2a, 2, 0x08, 1],
                ] {
                    guest.call.send(Command::Send {
                        topic: "data-channel".into(),
                        data,
                        lifetime_ms: 0,
                    });
                }
            }
        }
    }

    /// Lets two people wait in a huddle with somebody who has no account. Returns its place.
    pub(crate) fn open_outside(&self) -> &'static str {
        let (channel, guest) = self.change(|world| world.open_outside(&self.base));
        for user in ["UADA", guest] {
            let _ = self.join_as(user, channel, None, Voice::Mumble(170.0), false);
        }
        channel
    }

    /// Lets a guest send bytes to the others in the call.
    pub(crate) fn tell(&self, user: &str, topic: &str, data: &[u8]) {
        let guests = self.guests.lock().unwrap_or_else(|p| p.into_inner());
        for guest in guests.iter().filter(|guest| guest.user == user) {
            guest.call.send(Command::Send {
                topic: topic.into(),
                data: data.to_vec(),
                lifetime_ms: 0,
            });
        }
    }

    /// Lets a person ask the user into the channel's huddle.
    pub(crate) fn ask_in(&self, from: &str, channel: &str) {
        let me = self.lock().me.clone();
        let params = std::collections::HashMap::from([
            ("channel_id".to_owned(), channel.to_owned()),
            ("user_id".to_owned(), me),
        ]);
        let _ =
            self.change(|world| world.huddle_call(from, "rooms.notifyMember", &params, &self.base));
    }

    /// Sends one guest away, or all of them.
    pub(crate) fn dismiss(&self, meeting: &str, user: Option<&str>) {
        let mut guests = self.guests.lock().unwrap_or_else(|p| p.into_inner());
        guests.retain(|guest| {
            guest.meeting != meeting || user.is_some_and(|user| user != guest.user)
        });
    }
}

/// Lets a few people come into the huddles that the user starts, and go after the user left.
pub async fn company(state: State) {
    let mut met = std::collections::HashSet::new();
    loop {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let open: Vec<_> = {
            let world = state.lock();
            let rooms = world.huddles.rooms.iter().filter(|(_, room)| room.open());
            rooms
                .map(|(id, room)| {
                    let members = world.channels[&room.channel].members.iter();
                    let others: Vec<String> = members
                        .filter(|user| **user != world.me && world.users[*user]["is_bot"] != true)
                        .cloned()
                        .collect();
                    (
                        id.clone(),
                        room.channel.clone(),
                        room.has(&world.me),
                        others,
                    )
                })
                .collect()
        };
        for (id, channel, here, others) in open {
            if !here {
                if met.contains(&id) {
                    state.dismiss(&id, None);
                }
                continue;
            }
            if !met.insert(id) {
                continue;
            }
            let state = state.clone();
            tokio::spawn(async move {
                for (user, (wait, voice)) in others.iter().zip([(2500, 150.0), (4000, 210.0)]) {
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                    // The channel's huddle can be over by now.
                    if state.lock().huddle_in(&channel).is_some() {
                        let _ = state.join_as(user, &channel, None, Voice::Mumble(voice), false);
                    }
                }
            });
        }
    }
}

pub async fn socket(
    Shared(state): Shared<State>,
    Path(meeting): Path<String>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let protocols = headers
        .get("sec-websocket-protocol")
        .and_then(|value| value.to_str().ok());
    let mut protocols = protocols.unwrap_or_default().split(", ");
    let known = protocols.next() == Some(signal::SUBPROTOCOL);
    let token = protocols.next().unwrap_or_default();
    let attendee = {
        let world = state.lock();
        // A screen share is an attendee of its own, with a mark on the token of its owner.
        let (own, mark) = match token.strip_suffix(signal::CONTENT) {
            Some(own) => (own, signal::CONTENT),
            None => (token, ""),
        };
        world.holder(&meeting, own).map(|(attendee, user)| {
            let team = world.team["id"].as_str().unwrap_or_default();
            (
                format!("{attendee}{mark}"),
                user.clone(),
                format!("{team}-{meeting}-{user}"),
            )
        })
    };
    let Some((attendee, user, external)) = attendee.filter(|_| known) else {
        return StatusCode::FORBIDDEN.into_response();
    };
    upgrade
        .protocols([signal::SUBPROTOCOL])
        .on_upgrade(async move |socket| {
            let Ok(udp) = UdpSocket::bind("127.0.0.1:0").await else {
                return;
            };
            let (outbox, inbox) = mpsc::unbounded_channel();
            let (id, meeting) = {
                let mut meetings = state.meetings.lock();
                let open = meetings.entry(meeting.clone()).or_default();
                open.next += 1;
                (open.next, meeting)
            };
            let mut line = Line {
                state,
                meeting,
                id,
                attendee,
                user,
                external,
                socket,
                udp,
                relay: crate::relay::Relay::start().await.ok(),
                rtc: None,
                wake: Instant::now(),
                audio: Mid::from("0"),
                here: false,
                muted: false,
                started: Instant::now(),
                sent: 0,
                speaker: None,
                watching: Vec::new(),
                sending: Vec::new(),
                outbox,
                inbox,
            };
            let dropped = line.run().await;
            line.gone(dropped);
        })
}

/// One attendee's connection.
struct Line {
    state: State,
    meeting: String,
    id: u32,
    attendee: String,
    /// The Slack user.
    user: String,
    external: String,
    socket: WebSocket,
    udp: UdpSocket,
    relay: Option<crate::relay::Relay>,
    rtc: Option<Rtc>,
    wake: Instant,
    audio: Mid,
    /// The others know about this attendee.
    here: bool,
    muted: bool,
    started: Instant,
    /// The time of the last sound that went out, at 48 kHz.
    sent: u64,
    /// Whose sound goes out now.
    speaker: Option<(String, i8, Instant)>,
    /// The stream that each video line receives.
    watching: Vec<(Mid, u32)>,
    /// The stream that each video line sends.
    sending: Vec<(Mid, u32)>,
    outbox: mpsc::UnboundedSender<Cast>,
    inbox: mpsc::UnboundedReceiver<Cast>,
}

/// The connection ends. The flag says whether that was a surprise.
struct Gone(bool);

impl From<axum::Error> for Gone {
    fn from(_: axum::Error) -> Self {
        Self(true)
    }
}

impl From<RtcError> for Gone {
    fn from(error: RtcError) -> Self {
        eprintln!("taut-mock: huddle: {error}");
        Self(true)
    }
}

impl Line {
    async fn run(&mut self) -> bool {
        let mut buffer = vec![0; 2048];
        let mut levels = interval(Duration::from_millis(250));
        loop {
            let wake = tokio::time::Instant::from_std(self.wake);
            let step = tokio::select! {
                message = self.socket.recv() => match message {
                    Some(Ok(Message::Binary(bytes))) => match Frame::decode_frame(&bytes) {
                        Some(frame) => self.frame(frame).await,
                        None => Ok(()),
                    },
                    Some(Ok(Message::Close(_))) | None => Err(Gone(true)),
                    Some(Ok(_)) => Ok(()),
                    Some(Err(error)) => Err(error.into()),
                },
                received = self.udp.recv_from(&mut buffer) => match received {
                    Ok((count, source)) => self.receive(&buffer[..count], source),
                    Err(_) => Ok(()),
                },
                Some(cast) = self.inbox.recv() => self.cast(cast).await,
                _ = levels.tick() => self.levels().await,
                () = sleep_until(wake), if self.rtc.is_some() => {
                    let rtc = self.rtc.as_mut().map(|rtc| rtc.handle_input(Input::Timeout(Instant::now())));
                    match rtc {
                        Some(Err(error)) => Err(error.into()),
                        _ => self.poll(),
                    }
                }
            };
            if let Err(Gone(dropped)) = step {
                return dropped;
            }
        }
    }

    async fn send(&mut self, frame: &Frame) -> Result<(), Gone> {
        self.socket
            .send(Message::Binary(frame.encode_frame().into()))
            .await?;
        Ok(())
    }

    async fn frame(&mut self, frame: Frame) -> Result<(), Gone> {
        if let Some(ping) = frame.ping_pong
            && ping.kind == PingKind::Ping as i32
        {
            self.send(&Frame::ping(PingKind::Pong, ping.id)).await?;
        }
        if frame.join.is_some() {
            let ack = Frame {
                join_ack: Some(signal::JoinAck {
                    turn: self.relay.as_ref().map(|relay| relay.turn.clone()),
                    video_subscription_limit: Some(25),
                }),
                ..Frame::new(Kind::JoinAck)
            };
            self.send(&ack).await?;
            let index = self
                .state
                .meetings
                .lock()
                .get(&self.meeting)
                .map(|meeting| meeting.index(self.id));
            if let Some(index) = index {
                self.send(&index).await?;
            }
        }
        if let Some(subscribe) = frame.subscribe {
            if self.rtc.is_some() && is_strange(&subscribe) {
                eprintln!("taut-mock: huddle: the server hangs after a strange offer");
                let _ = self.outbox.send(Cast::Hang);
                if let Some(meeting) = self.state.meetings.lock().get(&self.meeting) {
                    meeting.cast(Some(self.id), &Cast::Hang);
                }
                return Ok(());
            }
            let ack = self.subscribe(subscribe)?;
            self.send(&ack).await?;
            self.poll()?;
        }
        if let Some(control) = frame.audio_control {
            self.muted = control.muted.unwrap_or_default();
            let mut meetings = self.state.meetings.lock();
            if let Some(meeting) = meetings.get_mut(&self.meeting)
                && let Some(peer) = meeting.peers.get_mut(&self.id)
            {
                peer.muted = self.muted;
                // Chime leaves out who it is when only the mute changes.
                let change = signal::AudioStream {
                    stream_id: Some(self.id),
                    muted: Some(self.muted),
                    ..Default::default()
                };
                meeting.frame(None, people(vec![change]));
            }
        }
        if let Some(mut data) = frame.data {
            for message in &mut data.messages {
                message.sender = Some(self.attendee.clone());
                message.sender_user = Some(self.external.clone());
            }
            let frame = Frame {
                data: Some(data),
                ..Frame::new(Kind::DataMessage)
            };
            if let Some(meeting) = self.state.meetings.lock().get(&self.meeting) {
                meeting.frame(Some(self.id), frame);
            }
        }
        if let Some(update) = frame.video_update {
            for change in update.changed {
                let mid = Mid::from(change.mid.as_str());
                if let Some(line) = self.watching.iter_mut().find(|line| line.0 == mid) {
                    let stream = change.stream_id.unwrap_or_default();
                    line.1 = stream;
                    self.refresh(stream);
                }
            }
        }
        if frame.leave.is_some() {
            let ack = Frame {
                leave_ack: Some(signal::Empty {}),
                ..Frame::new(Kind::LeaveAck)
            };
            self.send(&ack).await?;
            return Err(Gone(false));
        }
        Ok(())
    }

    /// Asks whoever sends a stream for a whole picture.
    fn refresh(&self, stream: u32) {
        if let Some(meeting) = self.state.meetings.lock().get(&self.meeting) {
            meeting.cast(Some(self.id), &Cast::Refresh(stream));
        }
    }

    fn subscribe(&mut self, subscribe: signal::Subscribe) -> Result<Frame, Gone> {
        self.muted = subscribe.audio_muted.unwrap_or_default();
        let offer = subscribe.offer.unwrap_or_default();
        let rtc = match &mut self.rtc {
            Some(rtc) => rtc,
            none => {
                let mut rtc = Rtc::builder().set_ice_lite(true).build(Instant::now());
                let local = self.udp.local_addr().map_err(|_| Gone(true))?;
                rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|_| Gone(true))?);
                none.insert(rtc)
            }
        };
        let videos = lines(&offer, "video");
        if let Some(audio) = lines(&offer, "audio").first() {
            self.audio = *audio;
        }
        let parsed = SdpOffer::from_sdp_string(&offer).map_err(|_| Gone(true))?;
        let answer = rtc.sdp_api().accept_offer(parsed)?.to_sdp_string();

        // The first video line is the camera when the client sends one.
        let cameras = subscribe
            .send
            .iter()
            .filter(|s| s.media == Some(Media::Video as i32));
        let mut allocations = vec![signal::Allocation {
            track_label: Some("AmazonChimeExpressAudio".into()),
            stream_id: Some(self.id),
            group_id: Some(self.id),
        }];
        self.sending.clear();
        let mut streams = Vec::new();
        for (camera, mid) in cameras.zip(&videos) {
            // One number for every attendee and line is enough here.
            let stream = self.id * 100 + self.sending.len() as u32 + 1;
            self.sending.push((*mid, stream));
            allocations.push(signal::Allocation {
                track_label: camera.track_label.clone(),
                stream_id: Some(stream),
                group_id: Some(stream),
            });
            streams.push(signal::Stream {
                stream_id: Some(stream),
                group_id: Some(stream),
                attendee_id: Some(self.attendee.clone()),
                external_user_id: Some(self.external.clone()),
                ..camera.clone()
            });
        }
        self.watching = videos
            .iter()
            .copied()
            .zip(subscribe.receive)
            .filter(|line| line.1 != 0)
            .collect();
        let sdp = like_chime(&answer);
        let tracks = self
            .watching
            .iter()
            .filter_map(|(mid, stream)| {
                let ssrc = *rtc.direct_api().stream_tx_by_mid(*mid, None)?.ssrc();
                Some(signal::Track {
                    stream_id: Some(*stream),
                    ssrc: Some(ssrc),
                    track_label: label_of(&sdp, &mid.to_string()),
                })
            })
            .collect();

        let mut meetings = self.state.meetings.lock();
        if let Some(meeting) = meetings.get_mut(&self.meeting)
            && let Some(peer) = meeting.peers.get_mut(&self.id)
            && peer.streams != streams
        {
            peer.streams.clone_from(&streams);
            meeting.send_index();
        }
        for (_, stream) in &self.watching {
            if let Some(meeting) = meetings.get(&self.meeting) {
                meeting.cast(Some(self.id), &Cast::Refresh(*stream));
            }
        }
        drop(meetings);
        let shares = self.attendee.ends_with(signal::CONTENT);
        let key = if shares {
            "participants_screenshare_on"
        } else {
            "participants_camera_on"
        };
        let on = !streams.is_empty();
        self.state
            .change(|world| world.show_in_huddle(&self.meeting, &self.user, key, on));
        Ok(Frame {
            subscribe_ack: Some(signal::SubscribeAck {
                duplex: Some(Duplex::Rx as i32),
                allocations,
                answer: Some(sdp),
                tracks,
            }),
            ..Frame::new(Kind::SubscribeAck)
        })
    }

    fn receive(&mut self, packet: &[u8], source: SocketAddr) -> Result<(), Gone> {
        let (Some(rtc), Ok(contents)) = (&mut self.rtc, packet.try_into()) else {
            return Ok(());
        };
        let destination = self.udp.local_addr().map_err(|_| Gone(true))?;
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination,
            contents,
        };
        rtc.handle_input(Input::Receive(Instant::now(), receive))?;
        self.poll()
    }

    fn poll(&mut self) -> Result<(), Gone> {
        while let Some(rtc) = &mut self.rtc {
            match rtc.poll_output()? {
                Output::Timeout(at) => {
                    self.wake = at;
                    break;
                }
                Output::Transmit(send) => {
                    let _ = self.udp.try_send_to(&send.contents, send.destination);
                }
                Output::Event(Event::Connected) => self.arrive(),
                Output::Event(Event::MediaData(data)) => self.media(data),
                Output::Event(Event::KeyframeRequest(request)) => {
                    let stream = self.watching.iter().find(|line| line.0 == request.mid);
                    if let Some((_, stream)) = stream {
                        self.refresh(*stream);
                    }
                }
                Output::Event(_) => {}
            }
        }
        Ok(())
    }

    /// The sound flows, so the others learn about this attendee.
    fn arrive(&mut self) {
        if std::mem::replace(&mut self.here, true) {
            return;
        }
        let share = self.attendee.ends_with(signal::CONTENT);
        {
            let mut meetings = self.state.meetings.lock();
            let meeting = meetings.entry(self.meeting.clone()).or_default();
            let streams = self.sending.iter().map(|(_, stream)| signal::Stream {
                stream_id: Some(*stream),
                group_id: Some(*stream),
                attendee_id: Some(self.attendee.clone()),
                external_user_id: Some(self.external.clone()),
                media: Some(Media::Video as i32),
                ..Default::default()
            });
            let peer = Peer {
                attendee: self.attendee.clone(),
                user: self.external.clone(),
                muted: self.muted,
                level: (-127, Instant::now()),
                streams: streams.collect(),
                inbox: self.outbox.clone(),
            };
            meeting.frame(None, people(vec![person(self.id, &peer)]));
            meeting.peers.insert(self.id, peer);
            let everyone = meeting
                .peers
                .iter()
                .map(|(id, peer)| person(*id, peer))
                .collect();
            let _ = self.outbox.send(Cast::Frame(Arc::new(people(everyone))));
            meeting.send_index();
        }
        if !share {
            self.state
                .change(|world| world.enter_huddle(&self.meeting, &self.user));
        }
    }

    /// Passes on what the client sent.
    fn media(&mut self, data: MediaData) {
        let mut meetings = self.state.meetings.lock();
        let Some(meeting) = meetings.get_mut(&self.meeting) else {
            return;
        };
        if data.mid == self.audio {
            let level = data.ext_vals.audio_level.unwrap_or(-127);
            if let Some(peer) = meeting.peers.get_mut(&self.id) {
                peer.level = (level, Instant::now());
            }
            if !self.muted {
                meeting.cast(
                    Some(self.id),
                    &Cast::Sound(Arc::new(data), self.attendee.clone()),
                );
            }
        } else if let Some((_, stream)) = self.sending.iter().find(|line| line.0 == data.mid) {
            meeting.cast(Some(self.id), &Cast::Picture(Arc::new(data), *stream));
        }
    }

    async fn cast(&mut self, cast: Cast) -> Result<(), Gone> {
        match cast {
            Cast::Frame(frame) => return self.send(&frame).await,
            Cast::Sound(data, from) => self.sound(&data, from),
            Cast::Picture(data, stream) => {
                let line = self.watching.iter().find(|line| line.1 == stream);
                if let (Some(rtc), Some((mid, _))) = (&mut self.rtc, line)
                    && let Some(writer) = rtc.writer(*mid)
                    && let Some(pt) = writer.match_params(data.params)
                {
                    writer.write(pt, data.network_time, data.time, data.data.clone())?;
                }
            }
            Cast::Refresh(stream) => {
                let line = self.sending.iter().find(|line| line.1 == stream);
                if let (Some(rtc), Some((mid, _))) = (&mut self.rtc, line)
                    && let Some(mut writer) = rtc.writer(*mid)
                {
                    // Before the first picture there is nothing to refresh.
                    let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
                }
            }
            Cast::Hang => {
                tokio::time::sleep(HANG).await;
                return Err(Gone(true));
            }
            Cast::Stop(None) => return Err(Gone(true)),
            Cast::Stop(Some(status)) => {
                let frame = Frame {
                    audio_status: Some(signal::AudioStatus {
                        status: Some(status),
                    }),
                    ..Frame::new(Kind::AudioStatus)
                };
                self.send(&frame).await?;
                let close = CloseFrame {
                    code: 4410,
                    reason: "the meeting ended".into(),
                };
                self.socket.send(Message::Close(Some(close))).await?;
                return Err(Gone(false));
            }
        }
        self.poll()
    }

    /// Sends the sound of the loudest person.
    fn sound(&mut self, data: &MediaData, from: String) {
        let now = Instant::now();
        let level = data.ext_vals.audio_level.unwrap_or(-127);
        let other = self.speaker.as_ref().is_some_and(|(speaker, loud, at)| {
            *speaker != from && now.duration_since(*at) < HOLD && *loud >= level
        });
        if other {
            return;
        }
        // A quiet packet does not keep the word.
        let at = match &self.speaker {
            Some((speaker, _, at)) if *speaker == from && level < -60 => *at,
            _ => now,
        };
        self.speaker = Some((from, level, at));
        let Some(rtc) = &mut self.rtc else { return };
        let Some(writer) = rtc.writer(self.audio) else {
            return;
        };
        let Some(pt) = writer.match_params(data.params) else {
            return;
        };
        // The packets of all speakers go out on one clock, without holes inside a sentence.
        let clock = self.started.elapsed().as_millis() as u64 * 48;
        self.sent = if clock > self.sent + 4 * 960 {
            clock
        } else {
            self.sent + 960
        };
        let time = MediaTime::new(self.sent, Frequency::FORTY_EIGHT_KHZ);
        // A lost packet is no reason to end the call.
        let _ = writer.write(pt, now, time, data.data.clone());
    }

    /// Tells how loud everyone is.
    async fn levels(&mut self) -> Result<(), Gone> {
        if !self.here {
            return Ok(());
        }
        let states = {
            let meetings = self.state.meetings.lock();
            let Some(meeting) = meetings.get(&self.meeting) else {
                return Ok(());
            };
            let peers = meeting
                .peers
                .iter()
                .filter(|(_, peer)| !peer.attendee.ends_with(signal::CONTENT));
            peers
                .map(|(id, peer)| {
                    let fresh = peer.level.1.elapsed() < HOLD && !peer.muted;
                    let volume = if fresh {
                        u32::from(peer.level.0.unsigned_abs())
                    } else {
                        127
                    };
                    signal::AudioState {
                        stream_id: Some(*id),
                        volume: Some(volume),
                        signal: Some(2),
                        ..Default::default()
                    }
                })
                .collect()
        };
        let frame = Frame {
            audio_metadata: Some(signal::AudioMetadata { states }),
            ..Frame::new(Kind::AudioMetadata)
        };
        self.send(&frame).await
    }

    /// Takes the attendee out of the meeting.
    fn gone(self, dropped: bool) {
        let empty = {
            let mut meetings = self.state.meetings.lock();
            let Some(meeting) = meetings.get_mut(&self.meeting) else {
                return;
            };
            if meeting.peers.remove(&self.id).is_some() {
                // Chime names the stream only: no attendee and no mute mean that it left.
                let left = signal::AudioStream {
                    stream_id: Some(self.id),
                    dropped: dropped.then_some(true),
                    ..Default::default()
                };
                meeting.frame(None, people(vec![left]));
                meeting.send_index();
            }
            meeting.peers.is_empty()
        };
        let share = self.attendee.ends_with(signal::CONTENT);
        let (state, meeting, user) = (self.state, self.meeting, self.user);
        if share {
            state.change(|world| {
                world.show_in_huddle(&meeting, &user, "participants_screenshare_on", false);
            });
            return;
        }
        if !dropped {
            state.change(|world| world.exit_huddle(&meeting, &user));
        }
        if !dropped && !empty {
            return;
        }
        // Someone who lost the network can come back for a moment.
        tokio::spawn(async move {
            tokio::time::sleep(GRACE).await;
            let back = state.meetings.lock().get(&meeting).is_some_and(|meeting| {
                meeting
                    .peers
                    .values()
                    .any(|peer| peer.user.ends_with(&user))
            });
            state.change(|world| {
                if !back {
                    world.exit_huddle(&meeting, &user);
                }
                world.end_huddle(&meeting);
            });
        });
    }
}

/// Whether a later offer is one that Amazon's client never makes: a stream without its attendee,
/// or video lines that the list of streams does not match. In real huddles the server hung for
/// everybody right after such offers. Which of these it trips over is a guess.
fn is_strange(subscribe: &signal::Subscribe) -> bool {
    let offer = subscribe.offer.as_deref().unwrap_or_default();
    let nameless = |stream: &signal::Stream| stream.attendee_id.is_none();
    subscribe.send.iter().any(nameless) || subscribe.receive.len() != lines(offer, "video").len()
}

/// The names of an offer's lines of one kind, in order.
fn lines(offer: &str, kind: &str) -> Vec<Mid> {
    let mut mids = Vec::new();
    let mut fits = false;
    for line in offer.lines() {
        if let Some(media) = line.strip_prefix("m=") {
            fits = media.starts_with(kind);
        } else if fits && let Some(mid) = line.strip_prefix("a=mid:") {
            mids.push(Mid::from(mid));
        }
    }
    mids
}

/// The name of the video in one line of an answer. Slack's client finds the person by it.
fn label_of(sdp: &str, mid: &str) -> Option<String> {
    let mut parts = sdp.split("\r\nm=");
    let line = parts.find(|part| {
        part.lines()
            .any(|line| line.strip_prefix("a=mid:") == Some(mid))
    })?;
    let label = line.lines().find_map(|line| line.strip_prefix("a=msid:"))?;
    label.split(' ').next().map(str::to_owned)
}

/// Makes an answer look like Chime's: it does not say which packets belong to which line, and it
/// repeats the lines of the codec for lost packets.
fn like_chime(answer: &str) -> String {
    let mut out = String::with_capacity(answer.len());
    for line in answer.lines() {
        if line.starts_with("a=ssrc") || line.contains("urn:ietf:params:rtp-hdrext:sdes:mid") {
            continue;
        }
        if line.starts_with("m=video")
            && let Some((_, last)) = line.rsplit_once(' ')
        {
            out.push_str(&format!("{line} {last}\r\n"));
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
        if line.starts_with("a=rtpmap:") && line.contains(" rtx/") {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out
}

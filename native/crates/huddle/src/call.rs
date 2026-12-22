//! One call: Chime's signaling socket and the WebRTC connection, with its reconnects.

use std::{
    collections::{BTreeMap, HashSet},
    net::SocketAddr,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use str0m::{
    Candidate, IceConnectionState, Input, Output, Rtc,
    change::{SdpAnswer, SdpPendingOffer},
    media::{Direction, Frequency, MediaKind, MediaTime, Mid},
    net::{Protocol, Receive},
};
use tokio::{
    net::{TcpStream, UdpSocket},
    sync::mpsc,
    time::{sleep, sleep_until, timeout},
};
use tokio_tungstenite::{
    MaybeTlsStream, WebSocketStream, connect_async,
    tungstenite::{self, client::IntoClientRequest, http::HeaderValue},
};

use crate::{
    Command, Credentials, Devices, End, Event, Message, Person,
    audio::Audio,
    signal::{self, Duplex, Frame, Kind, Media, PingKind},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Inbox = mpsc::UnboundedReceiver<Command>;

const TICK: Duration = Duration::from_millis(10);
const PING: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(12);
/// How long a broken call tries to come back.
const GIVE_UP: Duration = Duration::from_secs(120);

/// Why one connection stopped.
enum Stop {
    /// The call is over.
    End(End),
    /// The network failed. Another try can work.
    Lost(String),
}

fn lost(error: impl std::fmt::Display) -> Stop {
    Stop::Lost(error.to_string())
}

pub async fn run(
    credentials: Credentials,
    devices: Devices,
    muted: bool,
    mut inbox: Inbox,
    event: Box<dyn FnMut(Event) + Send>,
) {
    let audio = match Audio::new(devices, muted) {
        Ok(audio) => audio,
        Err(error) => return end(event, End::Failed(error.to_string())),
    };
    let mut shared = Shared {
        credentials,
        audio,
        event,
        microphone: None,
    };
    let mut since: Option<Instant> = None;
    let mut wait = Duration::from_millis(500);
    loop {
        let mut connected = false;
        let why = match connect(&mut shared, &mut inbox, &mut connected).await {
            Stop::End(why) => return end(shared.event, why),
            Stop::Lost(why) => why,
        };
        if connected {
            since = None;
            wait = Duration::from_millis(500);
        }
        let since = *since.get_or_insert_with(Instant::now);
        if since.elapsed() > GIVE_UP {
            return end(shared.event, End::Failed(why));
        }
        (shared.event)(Event::Reconnecting);
        shared.audio.playout.reset();
        tokio::select! {
            () = sleep(wait) => {}
            () = shared.until_leave(&mut inbox) => return end(shared.event, End::Left),
        }
        wait = (wait * 2).min(Duration::from_secs(5));
    }
}

fn end(mut event: Box<dyn FnMut(Event) + Send>, why: End) {
    event(Event::Ended(why));
}

/// What stays when the connection changes.
struct Shared {
    credentials: Credentials,
    audio: Audio,
    event: Box<dyn FnMut(Event) + Send>,
    /// What we last said about the microphone.
    microphone: Option<bool>,
}

impl Shared {
    /// Follows the commands that need no connection.
    fn settings(&mut self, command: Command) {
        match command {
            Command::Mute(muted) => self.audio.muted = muted,
            Command::Devices(devices) => self.audio.set_devices(devices),
            Command::Send { .. } | Command::Leave => {}
        }
    }

    /// Follows commands while there is no connection, until one ends the call.
    async fn until_leave(&mut self, inbox: &mut Inbox) {
        while let Some(command) = inbox.recv().await {
            if matches!(command, Command::Leave) {
                return;
            }
            self.settings(command);
        }
    }
}

/// Holds one connection until it stops.
async fn connect(shared: &mut Shared, inbox: &mut Inbox, connected: &mut bool) -> Stop {
    let credentials = shared.credentials.clone();
    let opened = tokio::select! {
        opened = timeout(CONNECT, open(&credentials)) => opened,
        () = shared.until_leave(inbox) => return Stop::End(End::Left),
    };
    let (socket, udp) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(stop)) => return stop,
        Err(_) => return lost("the server did not answer"),
    };
    let mut link = match Link::new(shared, socket, udp) {
        Ok(link) => link,
        Err(stop) => return stop,
    };
    let stop = match link.hold(inbox).await {
        Ok(never) => match never {},
        Err(stop) => stop,
    };
    *connected = link.connected;
    if matches!(stop, Stop::End(End::Left)) {
        link.leave().await;
    }
    stop
}

/// Opens the signaling socket and a UDP socket on the address that reaches the sound server.
async fn open(credentials: &Credentials) -> Result<(Socket, UdpSocket), Stop> {
    let url = &credentials.signaling_url;
    let mark = if url.contains('?') { '&' } else { '?' };
    let url =
        format!("{url}{mark}X-Chime-Control-Protocol-Version=3&X-Amzn-Chime-Send-Close-On-Error=1");
    let mut request = url.into_client_request().map_err(lost)?;
    let protocols = format!("{}, {}", signal::SUBPROTOCOL, credentials.token);
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&protocols).map_err(lost)?,
    );
    let (socket, _) = connect_async(request).await.map_err(|error| match error {
        tungstenite::Error::Http(response) if response.status() == 403 => {
            Stop::End(End::Failed("the server refused the token".into()))
        }
        error => lost(error),
    })?;
    let remote = tokio::net::lookup_host(&credentials.audio_host)
        .await
        .map_err(lost)?
        .next()
        .ok_or_else(|| lost("the sound server has no address"))?;
    // Nothing is sent here. Connecting only tells which local address routes to the server.
    let any = if remote.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let probe = UdpSocket::bind(any).await.map_err(lost)?;
    probe.connect(remote).await.map_err(lost)?;
    let local = probe.local_addr().map_err(lost)?.ip();
    let udp = UdpSocket::bind((local, 0)).await.map_err(lost)?;
    Ok((socket, udp))
}

struct Link<'a> {
    shared: &'a mut Shared,
    socket: Socket,
    udp: UdpSocket,
    local: SocketAddr,
    rtc: Rtc,
    /// When the WebRTC state wants to run again.
    wake: Instant,
    audio: Mid,
    pending: Option<SdpPendingOffer>,
    connected: bool,
    people: BTreeMap<u32, Person>,
    pings: u32,
    heard: Instant,
}

enum Never {}

impl<'a> Link<'a> {
    fn new(shared: &'a mut Shared, socket: Socket, udp: UdpSocket) -> Result<Self, Stop> {
        let now = Instant::now();
        let local = udp.local_addr().map_err(lost)?;
        let mut rtc = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            // The playout buffer deals with lost packets, so do not hold sound back for long.
            .set_reordering_size_audio(2)
            .set_reordering_timeout_audio(Some(Duration::from_millis(30)))
            .build(now);
        rtc.add_local_candidate(Candidate::host(local, "udp").map_err(lost)?);
        Ok(Self {
            shared,
            socket,
            udp,
            local,
            rtc,
            wake: now,
            audio: Mid::from("0"),
            pending: None,
            connected: false,
            people: BTreeMap::new(),
            pings: 0,
            heard: now,
        })
    }

    async fn hold(&mut self, inbox: &mut Inbox) -> Result<Never, Stop> {
        self.ping().await?;
        let mut join = Frame::new(Kind::Join);
        join.join = Some(signal::Join {
            protocol_version: Some(2),
            max_num_of_videos: Some(25),
            // The server tells about changed streams.
            flags: Some(2),
            client_details: Some(signal::ClientDetails {
                app_name: Some("Slack".into()),
                platform_name: Some(std::env::consts::OS.into()),
                client_source: Some("taut".into()),
                ..Default::default()
            }),
            audio_session_id: Some(join.timestamp_ms & u64::from(u32::MAX)),
            wants_compressed_sdp: Some(false),
        });
        self.send(join).await?;

        let started = Instant::now();
        let mut ticks = tokio::time::interval(TICK);
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut pings = tokio::time::interval(PING);
        let mut packet = vec![0; 2048];
        loop {
            let wake = tokio::time::Instant::from_std(self.wake);
            tokio::select! {
                received = self.udp.recv_from(&mut packet) => {
                    // An error here is an answer to an earlier packet, such as a closed port.
                    if let Ok((count, source)) = received {
                        self.receive(&packet[..count], source)?;
                    }
                }
                _ = ticks.tick() => self.tick(started)?,
                () = sleep_until(wake) => {
                    self.rtc.handle_input(Input::Timeout(Instant::now())).map_err(lost)?;
                    self.poll()?;
                }
                message = self.socket.next() => match message {
                    Some(Ok(tungstenite::Message::Binary(bytes))) => {
                        self.heard = Instant::now();
                        if let Some(frame) = Frame::decode_frame(&bytes) {
                            self.frame(frame).await?;
                        }
                    }
                    Some(Ok(tungstenite::Message::Close(close))) => {
                        let code = close.map_or(1000, |close| u16::from(close.code));
                        return Err(match code {
                            4410 => Stop::End(End::Over),
                            4403 => Stop::End(End::Failed("the server refused the token".into())),
                            code => lost(format!("the server closed the call ({code})")),
                        });
                    }
                    Some(Ok(_)) => {}
                    Some(Err(error)) => return Err(lost(error)),
                    None => return Err(lost("the server closed the call")),
                },
                _ = pings.tick() => {
                    if self.heard.elapsed() > 3 * PING {
                        return Err(lost("the server is silent"));
                    }
                    self.ping().await?;
                }
                command = inbox.recv() => match command {
                    None | Some(Command::Leave) => return Err(Stop::End(End::Left)),
                    Some(command) => self.command(command).await?,
                },
            }
        }
    }

    async fn send(&mut self, frame: Frame) -> Result<(), Stop> {
        let message = tungstenite::Message::Binary(frame.encode_frame().into());
        self.socket.send(message).await.map_err(lost)
    }

    async fn ping(&mut self) -> Result<(), Stop> {
        self.pings += 1;
        self.send(Frame::ping(PingKind::Ping, self.pings)).await
    }

    async fn command(&mut self, command: Command) -> Result<(), Stop> {
        let frame = match command {
            Command::Mute(muted) => Frame {
                audio_control: Some(signal::AudioControl { muted: Some(muted) }),
                ..Frame::new(Kind::AudioControl)
            },
            Command::Send {
                ref topic,
                ref data,
                lifetime_ms,
            } => Frame {
                data: Some(signal::Data {
                    messages: vec![signal::DataMessage {
                        topic: Some(topic.clone()),
                        data: Some(data.clone()),
                        lifetime_ms: Some(lifetime_ms),
                        ..Default::default()
                    }],
                }),
                ..Frame::new(Kind::DataMessage)
            },
            Command::Devices(_) | Command::Leave => {
                self.shared.settings(command);
                return Ok(());
            }
        };
        self.shared.settings(command);
        self.send(frame).await
    }

    /// Asks the server for the sound, with an offer for the WebRTC connection.
    async fn subscribe(&mut self) -> Result<(), Stop> {
        let mut changes = self.rtc.sdp_api();
        self.audio = changes.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = changes.apply().ok_or_else(|| lost("no offer to make"))?;
        self.pending = Some(pending);
        let mut frame = Frame::new(Kind::Subscribe);
        frame.subscribe = Some(signal::Subscribe {
            duplex: Some(Duplex::Rx as i32),
            // The numbers are the ones that Amazon's client sends for every call.
            send: vec![signal::Stream {
                stream_id: Some(1),
                group_id: Some(1),
                framerate: Some(15),
                max_bitrate_kbps: Some(600),
                avg_bitrate_bps: Some(400_000),
                track_label: Some("AmazonChimeExpressAudio".into()),
                media: Some(Media::Audio as i32),
                ..Default::default()
            }],
            receive: vec![0],
            offer: Some(offer.to_sdp_string()),
            audio_host: Some(self.shared.credentials.audio_host.clone()),
            audio_checkin: Some(false),
            audio_muted: Some(self.shared.audio.muted),
            videos: Vec::new(),
        });
        self.send(frame).await
    }

    async fn frame(&mut self, frame: Frame) -> Result<(), Stop> {
        if let Some(error) = &frame.error
            && let Some(status) = error.status
            && status >= 400
        {
            let text = error.description.clone().unwrap_or_default();
            return Err(match status {
                403 => Stop::End(End::Failed(format!("the server refused us: {text}"))),
                410 => Stop::End(End::Over),
                _ => lost(format!("{status} {text}")),
            });
        }
        if frame.join_ack.is_some() {
            self.subscribe().await?;
        }
        if let Some(ack) = frame.subscribe_ack
            && let Some(answer) = ack.answer
            && let Some(pending) = self.pending.take()
        {
            let answer = SdpAnswer::from_sdp_string(&clean(&answer)).map_err(lost)?;
            self.rtc
                .sdp_api()
                .accept_answer(pending, answer)
                .map_err(lost)?;
            self.poll()?;
        }
        if let Some(ping) = frame.ping_pong
            && ping.kind == PingKind::Ping as i32
        {
            self.send(Frame::ping(PingKind::Pong, ping.id)).await?;
        }
        if let Some(streams) = frame.audio_streams {
            for stream in streams.streams {
                let id = stream.stream_id.unwrap_or_default();
                match (stream.attendee_id, stream.muted) {
                    (Some(attendee), muted) => {
                        self.people.insert(
                            id,
                            Person {
                                user: stream.external_user_id.unwrap_or_default(),
                                attendee,
                                muted: muted.unwrap_or_default(),
                            },
                        );
                    }
                    // Only the mute changed.
                    (None, Some(muted)) => {
                        if let Some(person) = self.people.get_mut(&id) {
                            person.muted = muted;
                        }
                    }
                    // A stream without anything else is someone who left.
                    (None, None) => {
                        self.people.remove(&id);
                    }
                }
            }
            let people = self.people.values().cloned().collect();
            (self.shared.event)(Event::People(people));
        }
        if let Some(metadata) = frame.audio_metadata {
            let levels = metadata
                .states
                .iter()
                .filter_map(|state| {
                    let person = self.people.get(&state.stream_id?)?;
                    // Amazon's client calls -42 dB silent and -14 dB loud.
                    let level = (42.0 - state.volume? as f32) / 28.0;
                    (level > 0.0).then(|| (person.attendee.clone(), level.min(1.0)))
                })
                .collect();
            (self.shared.event)(Event::Levels(levels));
        }
        if let Some(status) = frame.audio_status.and_then(|status| status.status) {
            let end = match status {
                301 => Some(End::Elsewhere),
                403 | 409 => Some(End::Failed(format!(
                    "the server refused the sound ({status})"
                ))),
                410 => Some(End::Over),
                411 => Some(End::Removed),
                500.. => return Err(lost(format!("the sound server failed ({status})"))),
                _ => None,
            };
            if let Some(end) = end {
                return Err(Stop::End(end));
            }
        }
        for message in frame.data.into_iter().flat_map(|data| data.messages) {
            (self.shared.event)(Event::Message(Message {
                topic: message.topic.unwrap_or_default(),
                data: message.data.unwrap_or_default(),
                attendee: message.sender.unwrap_or_default(),
                user: message.sender_user.unwrap_or_default(),
            }));
        }
        Ok(())
    }

    fn receive(&mut self, packet: &[u8], source: SocketAddr) -> Result<(), Stop> {
        // Anything on the network can send us a packet, so one that is not WebRTC is no error.
        let Ok(contents) = packet.try_into() else {
            return Ok(());
        };
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination: self.local,
            contents,
        };
        self.rtc
            .handle_input(Input::Receive(Instant::now(), receive))
            .map_err(lost)?;
        self.poll()
    }

    /// Moves sound between the devices and the connection.
    fn tick(&mut self, started: Instant) -> Result<(), Stop> {
        if !self.connected && started.elapsed() > CONNECT {
            return Err(lost("no sound connection"));
        }
        let now = Instant::now();
        let (rtc, mid, connected) = (&mut self.rtc, self.audio, self.connected);
        self.shared.audio.tick(now, |packet| {
            if !connected {
                return;
            }
            let Some(writer) = rtc.writer(mid) else {
                return;
            };
            let Some(pt) = writer.payload_params().next().map(|params| params.pt()) else {
                return;
            };
            let time = MediaTime::new(packet.time, Frequency::FORTY_EIGHT_KHZ);
            // A packet that cannot go now is only lost sound.
            let _ = writer.audio_level(packet.level, packet.level > -50).write(
                pt,
                now,
                time,
                packet.data,
            );
        });
        let microphone = Some(self.shared.audio.has_mic());
        if self.shared.microphone != microphone {
            self.shared.microphone = microphone;
            (self.shared.event)(Event::Microphone(microphone == Some(true)));
        }
        self.poll()
    }

    /// Sends what the WebRTC state has ready, and takes what it received.
    fn poll(&mut self) -> Result<(), Stop> {
        loop {
            match self.rtc.poll_output().map_err(lost)? {
                Output::Timeout(at) => {
                    self.wake = at;
                    return Ok(());
                }
                Output::Transmit(send) => {
                    // A full socket drops the packet, like the network would.
                    let _ = self.udp.try_send_to(&send.contents, send.destination);
                }
                Output::Event(str0m::Event::Connected) => {
                    self.connected = true;
                    (self.shared.event)(Event::Connected);
                }
                Output::Event(str0m::Event::IceConnectionStateChange(
                    IceConnectionState::Disconnected,
                )) => return Err(lost("the sound connection broke")),
                Output::Event(str0m::Event::Closed) => {
                    return Err(lost("the server closed the sound connection"));
                }
                Output::Event(str0m::Event::MediaData(data)) if data.mid == self.audio => {
                    let time = data.time.rebase(Frequency::FORTY_EIGHT_KHZ).numer();
                    self.shared
                        .audio
                        .playout
                        .push(data.network_time, time, data.data);
                }
                Output::Event(_) => {}
            }
        }
    }

    /// Tells the server that we go, and gives it a moment to answer.
    async fn leave(&mut self) {
        let frame = Frame {
            leave: Some(signal::Empty {}),
            ..Frame::new(Kind::Leave)
        };
        if self.send(frame).await.is_err() {
            return;
        }
        let answer = async {
            while let Some(Ok(message)) = self.socket.next().await {
                if let tungstenite::Message::Binary(bytes) = message
                    && Frame::decode_frame(&bytes).is_some_and(|f| f.leave_ack.is_some())
                {
                    return;
                }
            }
        };
        let _ = timeout(Duration::from_secs(2), answer).await;
        let _ = self.socket.close(None).await;
    }
}

/// Chime repeats a payload type and its lines when a stream has more than one codec setting, which
/// a strict SDP parser refuses. This keeps the first of each.
fn clean(answer: &str) -> String {
    let mut seen = HashSet::new();
    let mut out = String::with_capacity(answer.len());
    for line in answer.lines() {
        if line.starts_with("m=") {
            seen.clear();
            let mut types = HashSet::new();
            let parts = line.split(' ').enumerate();
            let kept: Vec<_> = parts
                .filter(|(at, part)| *at < 3 || types.insert(*part))
                .map(|(_, part)| part)
                .collect();
            out.push_str(&kept.join(" "));
        } else if ["a=rtpmap:", "a=fmtp:", "a=rtcp-fb:"]
            .iter()
            .any(|start| line.starts_with(start))
            && !seen.insert(line)
        {
            continue;
        } else {
            out.push_str(line);
        }
        out.push_str("\r\n");
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn cleaning_keeps_one_of_each_payload_line() {
        let answer = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=rtpmap:111 opus/48000/2\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97 97\r\na=rtpmap:97 rtx/90000\r\na=rtpmap:97 rtx/90000\r\n\
            a=sendonly\r\nm=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=rtpmap:97 rtx/90000\r\n";
        assert_eq!(
            super::clean(answer),
            "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=rtpmap:111 opus/48000/2\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=rtpmap:97 rtx/90000\r\n\
            a=sendonly\r\nm=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=rtpmap:97 rtx/90000\r\n"
        );
    }
}

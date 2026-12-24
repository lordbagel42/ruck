//! One call: Chime's signaling socket and the WebRTC connection, with its reconnects.

use std::{
    collections::BTreeMap,
    net::SocketAddr,
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

use futures_util::{SinkExt, StreamExt};
use str0m::{
    Candidate, IceConnectionState, Input, Output, Rtc,
    bwe::{Bitrate, BweKind},
    change::{SdpAnswer, SdpApi, SdpPendingOffer},
    media::{Direction, Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid},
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
    Command, Credentials, Devices, End, Event, Film, Filming, Health, Message, Person, Video,
    Watch,
    allow::Access,
    audio::Audio,
    film::{News, Sent, Studio},
    sdp::{self, Places},
    signal::{self, CONTENT, Duplex, Frame, Kind, Media, PingKind},
    steps::{Steps, Way},
    turn::{self, News as Relayed, Relay},
    view::{self, Coded, Job},
};

type Socket = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Inbox = mpsc::UnboundedReceiver<Command>;

const TICK: Duration = Duration::from_millis(10);
const PING: Duration = Duration::from_secs(10);
const CONNECT: Duration = Duration::from_secs(12);
/// How long a relay may take before the call goes without one.
const RELAY: Duration = Duration::from_secs(3);
/// How long a broken call tries to come back.
const GIVE_UP: Duration = Duration::from_secs(120);
/// A server that says nothing more within this time after an offer, and then stays silent for
/// [`HANGS`], hangs because of the offer. Every new offer would stop it again for everybody.
const TRIPS: Duration = Duration::from_secs(3);
const HANGS: Duration = Duration::from_secs(6);
/// A connection that breaks so soon after an offer can have broken because of it.
const SOON: Duration = Duration::from_secs(15);
/// What the network can surely take, until it was measured.
const START: Bitrate = Bitrate::kbps(1500);
/// The server does not adapt the videos to our network.
const NO_ADAPTION: i32 = 2;
/// The name that Amazon's client gives to its video.
const VIDEO: &str = "AmazonChimeExpressVideo";
/// The numbers that a video has in the offer. The type of H.264 is one that every client has.
const H264: (u8, u8, u32) = (96, 97, 0x42_e0_1f);

/// Why one connection stopped.
enum Stop {
    /// The call is over.
    End(End),
    /// The network failed. Another try can work.
    Lost(String),
}

impl std::fmt::Display for Stop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::End(end) => write!(f, "{end:?}"),
            Self::Lost(why) => write!(f, "lost: {why}"),
        }
    }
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
    let (inside, news) = mpsc::unbounded_channel();
    let mut shared = Shared {
        steps: Steps {
            attendee: credentials.attendee.clone(),
            connection: 0,
        },
        credentials,
        audio,
        event,
        microphone: None,
        access: Access::Allowed,
        film: None,
        takes: 0,
        watches: Vec::new(),
        viewer: None,
        inside,
        news,
        offered: None,
        no_video: false,
        listens: false,
        // Without randomness the number is only less useful to Amazon.
        session: turn::id().map_or(0, |id| u32::from_be_bytes([id[0], id[1], id[2], id[3]])),
    };
    let mut since: Option<Instant> = None;
    let mut wait = Duration::from_millis(500);
    // How many connections in a row broke soon after an offer.
    let mut breaks = 0;
    loop {
        let mut connected = false;
        shared.steps.connection += 1;
        let stop = connect(&mut shared, &mut inbox, &mut connected).await;
        shared
            .steps
            .step("stop", &[("why", &stop), ("connected", &connected)]);
        let why = match stop {
            Stop::End(why) => return end(shared.event, why),
            Stop::Lost(why) => why,
        };
        let offered = shared.offered.take();
        if connected && offered.is_some_and(|at| at.elapsed() < SOON) {
            breaks += 1;
        } else {
            breaks = 0;
        }
        if breaks == 2 {
            let why = "the server stopped 2 times right after we joined";
            return end(shared.event, End::Failed(why.into()));
        }
        if connected {
            since = None;
            wait = Duration::from_millis(500);
        }
        let since = *since.get_or_insert_with(Instant::now);
        if since.elapsed() > GIVE_UP {
            return end(shared.event, End::Failed(why));
        }
        (shared.event)(Event::Reconnecting(why));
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
    steps: Steps,
    audio: Audio,
    event: Box<dyn FnMut(Event) + Send>,
    /// What we last said about the microphone.
    microphone: Option<bool>,
    access: Access,
    film: Option<Take>,
    takes: u64,
    /// The videos to receive.
    watches: Vec<Watch>,
    /// The thread that decodes them.
    viewer: Option<Sender<Job>>,
    inside: mpsc::UnboundedSender<Inside>,
    news: mpsc::UnboundedReceiver<Inside>,
    /// When the last offer of this connection went out.
    offered: Option<Instant>,
    /// The server refused our videos, so the call goes on with the sound alone.
    no_video: bool,
    /// Whether somebody wants to know how loud the microphone is.
    listens: bool,
    /// A random number that tells the server that a new connection belongs to the same call.
    session: u32,
}

/// Our own video.
struct Take {
    /// Tells the news of this camera from the late ones of the camera before it.
    id: u64,
    film: Film,
    studio: Studio,
    /// Pictures come.
    runs: bool,
}

/// What the threads for the videos tell the call.
enum Inside {
    /// The decoder needs a whole picture of this stream.
    Ask(u32),
    Camera(u64, News),
}

impl Shared {
    /// Follows the commands that need no connection.
    fn settings(&mut self, command: Command) {
        self.steps.step("command", &[("command", &command)]);
        match command {
            Command::Mute(muted) => self.audio.muted = muted,
            Command::Devices(devices) => self.audio.set_devices(devices),
            Command::Watch(watches) => self.watch(watches),
            Command::Film(film) => self.film(film),
            Command::Listen(on) => self.listens = on,
            Command::TestSpeaker => self.audio.test_speaker(),
            Command::Send { .. } | Command::Leave => {}
        }
    }

    fn watch(&mut self, watches: Vec<Watch>) {
        self.watches = watches;
        if self.viewer.is_none() && !self.watches.is_empty() {
            let inside = self.inside.clone();
            // Without the thread the videos stay away, and the sound goes on.
            self.viewer = view::start(move |stream| {
                let _ = inside.send(Inside::Ask(stream));
            })
            .ok();
        }
        if let Some(viewer) = &self.viewer {
            let _ = viewer.send(Job::Watch(self.watches.clone()));
        }
    }

    fn film(&mut self, film: Option<Film>) {
        self.film = None;
        let Some(film) = film else {
            return;
        };
        self.takes += 1;
        let (id, inside) = (self.takes, self.inside.clone());
        let studio = Studio::new(film.clone(), move |news| {
            let _ = inside.send(Inside::Camera(id, news));
        });
        match studio {
            Ok(studio) => {
                self.film = Some(Take {
                    id,
                    film,
                    studio,
                    runs: false,
                });
            }
            Err(error) => (self.event)(Event::Film(Filming::Failed(error.to_string()))),
        }
    }

    /// Follows the camera, and gives back a frame for the network.
    fn filmed(&mut self, id: u64, news: News) -> Option<Sent> {
        let take = self.film.as_mut().filter(|take| take.id == id)?;
        match news {
            News::Frame(sent) => return Some(sent),
            News::Runs(width, height) => {
                self.steps
                    .step("camera runs", &[("width", &width), ("height", &height)]);
                take.runs = true;
                (self.event)(Event::Film(Filming::Runs(width, height)));
            }
            News::Ended(end) => {
                let why = end.as_ref().err().map(ToString::to_string);
                let why = why.unwrap_or_default();
                self.steps.step("camera ended", &[("error", &why)]);
                self.film = None;
                (self.event)(Event::Film(match end {
                    Ok(()) => Filming::Ended,
                    Err(error) => error.into(),
                }));
            }
        }
        None
    }

    /// Follows commands while there is no connection, until one ends the call.
    async fn until_leave(&mut self, inbox: &mut Inbox) {
        while let Some(command) = inbox.recv().await {
            if matches!(command, Command::Leave) {
                self.steps.step("command", &[("command", &command)]);
                return;
            }
            self.settings(command);
        }
    }
}

/// Holds one connection until it stops.
async fn connect(shared: &mut Shared, inbox: &mut Inbox, connected: &mut bool) -> Stop {
    let credentials = shared.credentials.clone();
    let url = credentials.signaling_url.split('?').next();
    shared.steps.step(
        "open",
        &[
            ("server", &url.unwrap_or_default()),
            ("audio_host", &credentials.audio_host),
        ],
    );
    let opened = tokio::select! {
        opened = timeout(CONNECT, open(&credentials)) => opened,
        () = shared.until_leave(inbox) => return Stop::End(End::Left),
    };
    let (socket, udp) = match opened {
        Ok(Ok(opened)) => opened,
        Ok(Err(stop)) => return stop,
        Err(_) => return lost("the server did not answer"),
    };
    let place = |address: std::io::Result<SocketAddr>| {
        address.map_or_else(|error| error.to_string(), |at| at.to_string())
    };
    let server = match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => place(stream.peer_addr()),
        MaybeTlsStream::Rustls(stream) => place(stream.get_ref().0.peer_addr()),
        _ => String::new(),
    };
    shared.steps.step(
        "socket opened",
        &[("server", &server), ("local", &place(udp.local_addr()))],
    );
    let mut link = match Link::new(shared, socket, udp) {
        Ok(link) => link,
        Err(stop) => return stop,
    };
    let stop = match link.hold(inbox).await {
        Ok(never) => match never {},
        Err(stop) => stop,
    };
    *connected = link.connected;
    if let Some(take) = &link.shared.film {
        take.studio.send(false);
    }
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
    relay: Option<Relay>,
    /// When to stop waiting for the relay.
    patience: Option<Instant>,
    /// The way to the server is known, so the first offer can go out.
    ready: bool,
    /// The packets that came from the server, and that went to it.
    packets: u32,
    sent: u32,
    /// The frames that came from the server, and those of them that only tell who is loud.
    frames: u32,
    levels: u32,
    /// The last numbers of each line, for the log.
    lines: BTreeMap<String, String>,
    /// When the WebRTC state wants to run again.
    wake: Instant,
    audio: Mid,
    pending: Option<SdpPendingOffer>,
    /// The number of the last offer. A browser begins with 2.
    version: u32,
    /// Which line of the offer is which.
    places: Places,
    /// The server answered an offer.
    answered: bool,
    /// The line for our own video, which is the first one after the sound. It is there from the
    /// start and keeps still while there is no video, as in Amazon's client.
    camera: Mid,
    /// The server takes our video.
    sends: bool,
    /// The number of our video, and whether the server wants none of it now.
    own: Option<u32>,
    paused: bool,
    /// The lines for the videos of the others, in the order of the offer.
    views: Vec<View>,
    /// Every video that the meeting has.
    sources: Vec<signal::Stream>,
    connected: bool,
    people: BTreeMap<u32, Person>,
    pings: u32,
    started: Instant,
    heard: Instant,
    /// When the last packet came.
    arrived: Instant,
    /// How unevenly the sound arrived at the last look.
    jitter: Duration,
    /// The part of the sound that got lost on its way here and there. The numbers for the whole
    /// connection also count the padding of a video, which nobody reports as received.
    lost: [f32; 2],
    /// The server told that packets of our video arrived.
    seen: bool,
    ticks: u32,
}

/// A line of the offer that receives a video.
struct View {
    mid: Mid,
    /// 0 for a line that is free.
    stream: u32,
    /// The mark on its packets, which only the server knows.
    ssrc: Option<u32>,
}

enum Never {}

impl<'a> Link<'a> {
    fn new(shared: &'a mut Shared, socket: Socket, udp: UdpSocket) -> Result<Self, Stop> {
        let now = Instant::now();
        let local = udp.local_addr().map_err(lost)?;
        let places = Places::default();
        let (number, names) = places.extension();
        let mut config = Rtc::builder()
            .clear_codecs()
            .enable_opus(true, false)
            .set_extension(number, names)
            .enable_bwe(Some(START))
            .set_stats_interval(Some(Duration::from_secs(1)))
            // The playout buffer deals with lost packets, so do not hold sound back for long.
            .set_reordering_size_audio(2)
            .set_reordering_timeout_audio(Some(Duration::from_millis(30)));
        let (own, again, profile) = H264;
        let types = (own.into(), Some(again.into()));
        config
            .codec_config()
            .add_h264(types.0, types.1, true, profile);
        Ok(Self {
            shared,
            socket,
            udp,
            local,
            rtc: config.build(now),
            relay: None,
            patience: None,
            ready: false,
            packets: 0,
            sent: 0,
            frames: 0,
            levels: 0,
            lines: BTreeMap::new(),
            wake: now,
            audio: Mid::from("0"),
            pending: None,
            version: 1,
            places,
            answered: false,
            camera: Mid::from("1"),
            sends: false,
            own: None,
            paused: false,
            views: Vec::new(),
            sources: Vec::new(),
            connected: false,
            people: BTreeMap::new(),
            pings: 0,
            started: now,
            heard: now,
            arrived: now,
            jitter: Duration::ZERO,
            lost: [0.0; 2],
            seen: false,
            ticks: 0,
        })
    }

    async fn hold(&mut self, inbox: &mut Inbox) -> Result<Never, Stop> {
        self.ping().await?;
        let mut join = Frame::new(Kind::Join);
        join.join = Some(signal::Join {
            protocol_version: Some(2),
            // The server tells about changed streams.
            flags: Some(2),
            client_details: Some(signal::ClientDetails {
                app_name: Some("Slack".into()),
                platform_name: Some(std::env::consts::OS.into()),
                client_source: Some("amazon-chime-sdk-js".into()),
                sdk_version: Some("3.34.0".into()),
                os_name: Some(std::env::consts::OS.into()),
                ..Default::default()
            }),
            audio_session_id: Some(self.shared.session.into()),
            wants_compressed_sdp: Some(false),
            // The server pauses the videos of a client that says that it measures its network for
            // the server, but does not.
            adaption: Some(NO_ADAPTION),
            adaptions: vec![NO_ADAPTION],
            no_periodic_refresh: Some(true),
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
                        self.frames += 1;
                        let Some(frame) = Frame::decode_frame(&bytes) else {
                            self.shared.steps.unreadable(&bytes);
                            continue;
                        };
                        if frame.kind == Kind::AudioMetadata as i32 {
                            // Several come each second, so the log only gets their count.
                            self.levels += 1;
                        } else {
                            self.shared.steps.frame(Way::Received, &frame, &bytes);
                        }
                        self.frame(frame).await?;
                    }
                    Some(Ok(tungstenite::Message::Close(close))) => {
                        let reason = close.as_ref().map(|close| close.to_string());
                        let reason = reason.unwrap_or_default();
                        self.shared.steps.step("socket closed", &[("reason", &reason)]);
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
                    None | Some(Command::Leave) => {
                        self.shared.steps.step("leave", &[]);
                        return Err(Stop::End(End::Left));
                    }
                    Some(command) => self.command(command).await?,
                },
                Some(news) = self.shared.news.recv() => self.inside(news).await?,
            }
            if std::mem::take(&mut self.ready) {
                self.subscribe().await?;
            }
        }
    }

    async fn send(&mut self, frame: Frame) -> Result<(), Stop> {
        let bytes = frame.encode_frame();
        self.shared.steps.frame(Way::Sent, &frame, &bytes);
        let message = tungstenite::Message::Binary(bytes.into());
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
            Command::Watch(_) | Command::Film(_) => {
                self.shared.settings(command);
                return self.renew().await;
            }
            Command::Devices(_) | Command::Listen(_) | Command::TestSpeaker | Command::Leave => {
                self.shared.settings(command);
                return Ok(());
            }
        };
        self.shared.settings(command);
        self.send(frame).await
    }

    async fn inside(&mut self, news: Inside) -> Result<(), Stop> {
        match news {
            Inside::Ask(stream) => {
                self.shared
                    .steps
                    .step("ask for whole picture", &[("stream", &stream)]);
                let view = self.views.iter().find(|view| view.stream == stream);
                if let Some(view) = view
                    && let Some(mut writer) = self.rtc.writer(view.mid)
                {
                    // Before the first packet there is nobody to ask. The decoder asks again.
                    let _ = writer.request_keyframe(None, KeyframeRequestKind::Pli);
                }
                self.poll()
            }
            Inside::Camera(id, news) => match self.shared.filmed(id, news) {
                Some(sent) => self.show(sent),
                None => self.renew().await,
            },
        }
    }

    /// Sends a frame of our own video.
    fn show(&mut self, sent: Sent) -> Result<(), Stop> {
        let writer = self.rtc.writer(self.camera);
        if let Some(writer) = writer.filter(|_| self.sends && self.connected) {
            let Some(pt) = writer.payload_params().next().map(|params| params.pt()) else {
                return Ok(());
            };
            // The clock only has to run evenly. It may start anywhere.
            let time = sent.at.saturating_duration_since(self.started).as_micros() as u64;
            let time = MediaTime::new(time * 90 / 1000, Frequency::NINETY_KHZ);
            // The next whole picture repairs a lost one.
            let _ = writer.write(pt, Instant::now(), time, sent.data);
        }
        self.poll()
    }

    /// Tells the camera whether its frames can go out.
    fn roll(&self) {
        if let Some(take) = &self.shared.film {
            take.studio
                .send(self.sends && self.connected && !self.paused);
        }
    }

    /// Makes a new offer when the videos to send or to receive changed. One offer waits for its
    /// answer at a time.
    async fn renew(&mut self) -> Result<(), Stop> {
        if self.answered && self.pending.is_none() {
            self.subscribe().await?;
        }
        Ok(())
    }

    /// Finds the way to the media server. Amazon's own client only takes the relay, where the server
    /// names one.
    async fn route(&mut self, turn: Option<signal::Turn>) -> Result<(), Stop> {
        let turn = turn.unwrap_or_default();
        if let Some(place) = turn::server(&turn.uris)
            && let Ok(Ok(found)) = timeout(RELAY, tokio::net::lookup_host(place)).await
            && let Some(server) = found
                .into_iter()
                .find(|to| to.is_ipv4() == self.local.is_ipv4())
        {
            let (user, password) = (turn.username, turn.password);
            let (user, password) = (user.unwrap_or_default(), password.unwrap_or_default());
            let now = Instant::now();
            self.relay = Some(Relay::new(server, user, password, now).map_err(lost)?);
            self.shared
                .steps
                .step("ask relay for a place", &[("relay", &server)]);
            self.patience = Some(now + RELAY);
            self.pass_on();
            return Ok(());
        }
        self.go_direct()
    }

    /// Takes the way without a relay.
    fn go_direct(&mut self) -> Result<(), Stop> {
        self.shared
            .steps
            .step("go without relay", &[("local", &self.local)]);
        self.relay = None;
        self.patience = None;
        let own = Candidate::host(self.local, "udp").map_err(lost)?;
        self.rtc.add_local_candidate(own);
        self.ready = true;
        Ok(())
    }

    /// Sends what waits for the relay.
    fn pass_on(&mut self) {
        if let Some(relay) = &mut self.relay {
            for bytes in relay.out.drain(..) {
                // A full socket drops the packet, like the network would.
                let _ = self.udp.try_send_to(&bytes, relay.server);
            }
        }
    }

    /// Asks the server for the sound and the videos, with an offer for the WebRTC connection.
    async fn subscribe(&mut self) -> Result<(), Stop> {
        let video = !self.shared.no_video;
        let take = self.shared.film.as_ref().filter(|_| video);
        let camera = take
            .filter(|take| take.runs)
            .map(|take| (take.film.fps, take.film.kbps));
        let known = |stream: &u32| {
            let mut sources = self.sources.iter();
            sources.any(|source| source.stream_id == Some(*stream))
        };
        let watches = self.shared.watches.iter().map(|watch| watch.stream);
        let mut wanted: Vec<u32> = watches.filter(|stream| video && known(stream)).collect();

        let direction = if camera.is_some() {
            Direction::SendRecv
        } else {
            Direction::Inactive
        };
        let mut lost = Vec::new();
        let mut changes = self.rtc.sdp_api();
        let add = |changes: &mut SdpApi<'_>, kind, direction| {
            let mid = changes.add_media(kind, direction, None, None, None);
            self.places.add(mid);
            mid
        };
        if self.answered {
            changes.set_direction(self.camera, direction);
        } else {
            self.audio = add(&mut changes, MediaKind::Audio, Direction::SendRecv);
            self.camera = add(&mut changes, MediaKind::Video, direction);
        }
        // A line that somebody just left keeps still for one offer, so that the server and we
        // agree on whose packets it carries.
        let mut free = Vec::new();
        for (at, view) in self.views.iter_mut().enumerate() {
            if view.stream == 0 {
                free.push(at);
            } else if wanted.contains(&view.stream) {
                wanted.retain(|stream| *stream != view.stream);
            } else {
                view.stream = 0;
                lost.extend(view.ssrc.take());
                changes.set_direction(view.mid, Direction::Inactive);
            }
        }
        for stream in wanted {
            if let Some(at) = free.pop() {
                self.views[at].stream = stream;
                changes.set_direction(self.views[at].mid, Direction::RecvOnly);
            } else {
                let mid = add(&mut changes, MediaKind::Video, Direction::RecvOnly);
                self.views.push(View {
                    mid,
                    stream,
                    ssrc: None,
                });
            }
        }
        let Some((offer, pending)) = changes.apply() else {
            return Ok(());
        };
        for ssrc in lost {
            self.rtc.direct_api().remove_stream_rx(ssrc.into());
        }
        self.pending = Some(pending);
        self.version += 1;

        // The fields and the numbers of the sound are the ones that Amazon's client sends.
        let attendee = &self.shared.credentials.attendee;
        let mut send = vec![signal::Stream {
            stream_id: Some(1),
            group_id: Some(1),
            framerate: Some(15),
            max_bitrate_kbps: Some(600),
            avg_bitrate_bps: Some(400_000),
            track_label: Some("AmazonChimeExpressAudio".into()),
            attendee_id: Some(attendee.clone()),
            media: Some(Media::Audio as i32),
            ..Default::default()
        }];
        if let Some((fps, kbps)) = camera {
            send.push(signal::Stream {
                stream_id: Some(2),
                group_id: Some(2),
                framerate: Some(fps),
                max_bitrate_kbps: Some(kbps),
                track_label: Some(VIDEO.into()),
                attendee_id: Some(attendee.clone()),
                media: Some(Media::Video as i32),
                ..Default::default()
            });
            let desired = Bitrate::kbps(kbps.into());
            self.rtc.bwe().set_bitrate(Bitrate::ZERO, desired);
        }
        let duplex = if send.len() > 1 {
            Duplex::Both
        } else {
            Duplex::Rx
        };
        let mut frame = Frame::new(Kind::Subscribe);
        frame.subscribe = Some(signal::Subscribe {
            duplex: Some(duplex as i32),
            send,
            receive: std::iter::once(0)
                .chain(self.views.iter().map(|view| view.stream))
                .collect(),
            offer: Some(sdp::offer(&offer.to_sdp_string(), self.version)),
            audio_host: Some(self.shared.credentials.audio_host.clone()),
            audio_checkin: Some(false),
            audio_muted: Some(self.shared.audio.muted),
            videos: Vec::new(),
        });
        self.shared.offered = Some(Instant::now());
        self.send(frame).await
    }

    /// The server took the last offer.
    fn agreed(&mut self, ack: signal::SubscribeAck) {
        self.answered = true;
        for view in self.views.iter_mut().filter(|view| view.stream != 0) {
            let mut tracks = ack.tracks.iter();
            let track = tracks.find(|track| track.stream_id == Some(view.stream));
            let ssrc = track.and_then(|track| track.ssrc).filter(|ssrc| *ssrc != 0);
            if let Some(ssrc) = ssrc.filter(|_| ssrc != view.ssrc)
                && self.rtc.media(view.mid).is_some()
            {
                let mut api = self.rtc.direct_api();
                if let Some(old) = view.ssrc {
                    api.remove_stream_rx(old.into());
                }
                api.expect_stream_rx(ssrc.into(), None, view.mid, None);
                view.ssrc = Some(ssrc);
            }
        }
        let mut allocations = ack.allocations.iter();
        let own = allocations.find(|one| one.track_label.as_deref() == Some(VIDEO));
        self.own = own.and_then(|own| own.stream_id);
        let media = self.rtc.media(self.camera);
        self.sends = media.is_some_and(|media| media.direction().is_sending());
        self.paused = false;
        self.roll();
    }

    /// The meeting has these videos now.
    fn listed(&mut self, sources: Vec<signal::Stream>) {
        let me = self.shared.credentials.attendee.trim_end_matches(CONTENT);
        let mut best = BTreeMap::<u32, signal::Stream>::new();
        for source in sources {
            let attendee = source.attendee_id.as_deref().unwrap_or_default();
            if source.media != Some(Media::Video as i32) || attendee.trim_end_matches(CONTENT) == me
            {
                continue;
            }
            // One camera can come in more than one quality.
            let group = source.group_id.or(source.stream_id).unwrap_or_default();
            let better = |old: &signal::Stream| old.max_bitrate_kbps < source.max_bitrate_kbps;
            if best.get(&group).is_none_or(better) {
                best.insert(group, source);
            }
        }
        self.sources = best.into_values().collect();
        let videos = self.sources.iter().map(|source| {
            let attendee = source.attendee_id.clone().unwrap_or_default();
            Video {
                stream: source.stream_id.unwrap_or_default(),
                screen: attendee.ends_with(CONTENT),
                attendee,
                user: source.external_user_id.clone().unwrap_or_default(),
                size: (
                    source.width.unwrap_or_default(),
                    source.height.unwrap_or_default(),
                ),
            }
        });
        let videos = videos.collect();
        (self.shared.event)(Event::Videos(videos));
    }

    async fn frame(&mut self, frame: Frame) -> Result<(), Stop> {
        if let Some(error) = &frame.error
            && let Some(status) = error.status
            && status >= 400
        {
            let text = error.description.clone().unwrap_or_default();
            if self.answered && self.pending.is_some() {
                // The sound worked before this offer, so the next try is without videos.
                self.shared.no_video = true;
                let failed = Filming::Failed(format!("the server refused the video ({status})"));
                (self.shared.event)(Event::Film(failed));
            }
            return Err(match status {
                403 => Stop::End(End::Failed(format!("the server refused us: {text}"))),
                410 => Stop::End(End::Over),
                _ => lost(format!("{status} {text}")),
            });
        }
        if let Some(ack) = frame.join_ack {
            self.route(ack.turn).await?;
        }
        if let Some(ack) = frame.subscribe_ack
            && let Some(answer) = &ack.answer
            && let Some(pending) = self.pending.take()
        {
            let answer =
                SdpAnswer::from_sdp_string(&sdp::answer(answer, &self.places)).map_err(lost)?;
            self.rtc
                .sdp_api()
                .accept_answer(pending, answer)
                .map_err(lost)?;
            self.agreed(ack);
            self.poll()?;
            // What changed since the offer needs another one.
            self.renew().await?;
        }
        if let Some(index) = frame.index {
            self.listed(index.sources);
            self.renew().await?;
        }
        if let Some(change) = &frame.pause
            && self.own.is_some_and(|own| change.stream_ids.contains(&own))
        {
            self.paused = frame.kind == Kind::Pause as i32;
            self.roll();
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
            // A shared screen is an attendee of its own, but nobody.
            let people = self.people.values();
            let people = people.filter(|person| !person.attendee.ends_with(CONTENT));
            let people = people.cloned().collect();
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
        let relay = self.relay.as_mut().filter(|relay| relay.server == source);
        let Some(relay) = relay else {
            return self.take(packet, source, self.local);
        };
        let news = relay.receive(packet, Instant::now());
        let own = relay.address;
        self.pass_on();
        match news {
            Ok(Some(Relayed::Ready(address))) if self.patience.take().is_some() => {
                self.shared
                    .steps
                    .step("relay is ready", &[("address", &address)]);
                let own = Candidate::relayed(address, self.local, "udp").map_err(lost)?;
                self.rtc.add_local_candidate(own);
                self.ready = true;
                Ok(())
            }
            Ok(Some(Relayed::Data(from, data))) => match own {
                Some(own) => self.take(data, from, own),
                None => Ok(()),
            },
            Ok(_) => Ok(()),
            Err(error) if self.patience.is_some() => {
                self.shared.steps.step("relay failed", &[("error", &error)]);
                self.go_direct()
            }
            Err(error) => Err(lost(error)),
        }
    }

    /// Reads a packet that came to one of our addresses.
    fn take(
        &mut self,
        packet: &[u8],
        source: SocketAddr,
        destination: SocketAddr,
    ) -> Result<(), Stop> {
        // Anything on the network can send us a packet, so one that is not WebRTC is no error.
        let Ok(contents) = packet.try_into() else {
            return Ok(());
        };
        let receive = Receive {
            proto: Protocol::Udp,
            source,
            destination,
            contents,
        };
        self.packets += 1;
        self.arrived = Instant::now();
        self.rtc
            .handle_input(Input::Receive(Instant::now(), receive))
            .map_err(lost)?;
        self.poll()
    }

    /// Whether the last offer made the server hang.
    fn hangs(&self, now: Instant) -> bool {
        let silent = |since: Instant| now.saturating_duration_since(since) > HANGS;
        let tripped = |at: Instant| self.heard.saturating_duration_since(at) < TRIPS;
        self.connected
            && self.shared.offered.is_some_and(tripped)
            && silent(self.heard)
            && silent(self.arrived)
    }

    /// Moves sound between the devices and the connection.
    fn tick(&mut self, started: Instant) -> Result<(), Stop> {
        if !self.connected && started.elapsed() > CONNECT {
            return Err(lost("no sound connection"));
        }
        let now = Instant::now();
        if self.hangs(now) {
            let why = "the server stopped right after we joined or changed a video";
            return Err(Stop::End(End::Failed(why.into())));
        }
        if self.patience.is_some_and(|end| now >= end) {
            self.go_direct()?;
        }
        if let Some(relay) = &mut self.relay {
            relay.tick(now).map_err(lost)?;
            self.pass_on();
        }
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
        self.ticks = self.ticks.wrapping_add(1);
        if self.shared.listens && self.ticks.is_multiple_of(10) {
            (self.shared.event)(Event::Heard(self.shared.audio.level));
        }
        let microphone = Some(self.shared.audio.has_mic());
        if self.shared.microphone != microphone {
            self.shared.microphone = microphone;
            (self.shared.event)(Event::Microphone(microphone == Some(true)));
        }
        if self.shared.audio.access != self.shared.access {
            self.shared.access = self.shared.audio.access;
            if self.shared.access == Access::Forbidden {
                (self.shared.event)(Event::Unheard);
            }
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
                    self.sent += 1;
                    let relay = self.relay.as_mut();
                    if let Some(relay) = relay.filter(|it| it.address == Some(send.source)) {
                        let sent = relay.send(send.destination, &send.contents, Instant::now());
                        sent.map_err(lost)?;
                        self.pass_on();
                    } else {
                        // A full socket drops the packet, like the network would.
                        let _ = self.udp.try_send_to(&send.contents, send.destination);
                    }
                }
                Output::Event(str0m::Event::Connected) => {
                    self.connected = true;
                    self.shared.steps.step("sound flows", &[]);
                    (self.shared.event)(Event::Connected);
                    self.roll();
                }
                Output::Event(str0m::Event::IceConnectionStateChange(state)) => {
                    self.shared
                        .steps
                        .step("ice", &[("state", &format_args!("{state:?}"))]);
                    if state != IceConnectionState::Disconnected {
                        continue;
                    }
                    let refused = self.relay.as_ref().and_then(|relay| relay.refused.as_ref());
                    let why = refused.map(|refused| format!(": {refused}"));
                    let why = why.unwrap_or_default();
                    return Err(lost(format!("the sound connection broke{why}")));
                }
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
                Output::Event(str0m::Event::MediaData(data)) => {
                    let view = self.views.iter().find(|view| view.mid == data.mid);
                    if let Some(view) = view
                        && let Some(viewer) = &self.shared.viewer
                    {
                        let _ = viewer.send(Job::Decode(Coded {
                            stream: view.stream,
                            whole: data.is_keyframe(),
                            follows: data.contiguous,
                            data: data.data,
                        }));
                    }
                }
                Output::Event(str0m::Event::KeyframeRequest(request)) => {
                    let kind = format!("{:?}", request.kind);
                    self.shared
                        .steps
                        .step("server asks for whole picture", &[("kind", &kind)]);
                    if let Some(take) = &self.shared.film
                        && request.mid == self.camera
                    {
                        take.studio.refresh();
                    }
                }
                Output::Event(str0m::Event::EgressBitrateEstimate(kind)) => {
                    let (BweKind::Twcc { estimate, .. } | BweKind::Remb { estimate, .. }) = kind
                    else {
                        continue;
                    };
                    if let Some(take) = &self.shared.film {
                        // The sound and lost packets need a part of it.
                        take.studio.limit((estimate.as_f64() * 0.0009) as u32);
                    }
                }
                Output::Event(str0m::Event::MediaIngressStats(stats)) => {
                    if stats.mid == self.audio {
                        self.jitter = Duration::from_micros(u64::from(stats.jitter) * 1000 / 48);
                        self.lost[0] = stats.loss.unwrap_or(0.0);
                    }
                    self.lines.insert(
                        format!("from {}", self.line(stats.mid)),
                        format!(
                            "{} packets, {} bytes, loss {:?}, asked for {} whole pictures and {} \
                             packets again",
                            stats.packets, stats.bytes, stats.loss, stats.plis, stats.nacks
                        ),
                    );
                }
                Output::Event(str0m::Event::MediaEgressStats(stats)) => {
                    if stats.mid == self.audio {
                        self.lost[1] = stats.loss.unwrap_or(0.0);
                    }
                    if stats.mid == self.camera {
                        self.seen = stats.packets > 0 && stats.remote.is_some();
                    }
                    self.lines.insert(
                        format!("to {}", self.line(stats.mid)),
                        format!(
                            "{} packets, {} bytes, loss {:?}, reported {}",
                            stats.packets,
                            stats.bytes,
                            stats.loss,
                            stats.remote.is_some()
                        ),
                    );
                }
                Output::Event(str0m::Event::PeerStats(stats)) => {
                    self.tell_health(&stats);
                    if !self.connected {
                        continue;
                    }
                    let pair = stats.selected_candidate_pair;
                    (self.shared.event)(Event::Health(Health {
                        latency: pair
                            .and_then(|pair| pair.current_round_trip_time)
                            .or(stats.rtt),
                        jitter: self.jitter,
                        lost: self.lost[0].max(self.lost[1]),
                        delay: self.shared.audio.delay(),
                        seen: self.seen && self.shared.film.is_some(),
                        relayed: self.relay.is_some(),
                        packets: self.packets,
                    }));
                }
                Output::Event(_) => {}
            }
        }
    }

    /// What a line of the connection carries, for the log.
    fn line(&self, mid: Mid) -> String {
        if mid == self.audio {
            return "sound".to_owned();
        }
        if mid == self.camera {
            return "camera".to_owned();
        }
        let view = self.views.iter().find(|view| view.mid == mid);
        view.map_or_else(|| mid.to_string(), |view| format!("stream {}", view.stream))
    }

    /// Tells the log once a second what flowed until now, also while nothing does.
    fn tell_health(&mut self, stats: &str0m::stats::PeerStats) {
        let lines = std::mem::take(&mut self.lines);
        let lines: Vec<_> = lines
            .iter()
            .map(|(at, what)| format!("{at}: {what}"))
            .collect();
        let rate = stats.bwe_tx.map(|rate| rate.to_string());
        let latency = stats.selected_candidate_pair.as_ref();
        let latency = latency.and_then(|pair| pair.current_round_trip_time);
        self.shared.steps.step(
            "health",
            &[
                ("packets_received", &self.packets),
                ("packets_sent", &self.sent),
                ("frames_received", &self.frames),
                ("of_them_levels", &self.levels),
                ("ms_since_last_frame", &self.heard.elapsed().as_millis()),
                ("latency", &format_args!("{latency:?}")),
                ("jitter", &format_args!("{:?}", self.jitter)),
                ("room_to_send", &rate.unwrap_or_default()),
                ("lines", &lines.join("\n")),
            ],
        );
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
                    && let Some(frame) = Frame::decode_frame(&bytes)
                    && frame.leave_ack.is_some()
                {
                    self.shared.steps.frame(Way::Received, &frame, &bytes);
                    return;
                }
            }
        };
        let _ = timeout(Duration::from_secs(2), answer).await;
        if let Some(relay) = &mut self.relay {
            relay.leave(Instant::now());
            self.pass_on();
        }
        let _ = self.socket.close(None).await;
    }
}

//! Whole calls between real clients, through the media server of the test workspace.

use std::{
    f32::consts::TAU,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{self, Receiver},
    },
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use taut_huddle::check::{self, Kit, News, Outcome, Part};
use taut_huddle::{
    Call, Command, Credentials, Devices, End, Event, Fake, Film, Filming, Input, Person, Picture,
    Scene, Show, Video, Voice, Watch, audio::ms,
};
use taut_mock::{Mock, Options};

const CHANNEL: &str = "general";

struct Office {
    mock: Mock,
    channel: String,
}

struct Caller {
    credentials: Credentials,
    call: Call,
    events: Receiver<Event>,
    fake: Fake,
    seen: Vec<Event>,
}

#[tokio::main(flavor = "current_thread")]
async fn post(url: String, form: &[(&str, &str)], cookie: String) -> Value {
    let client = reqwest::Client::new();
    let mut parts = reqwest::multipart::Form::new();
    for (key, value) in form {
        parts = parts.text(key.to_string(), value.to_string());
    }
    let request = client.post(url).header("cookie", format!("d={cookie}"));
    let answer = request.multipart(parts).send().await.unwrap();
    serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
}

#[tokio::main(flavor = "current_thread")]
async fn control(url: String, body: Value) -> Value {
    let request = reqwest::Client::new().post(url).body(body.to_string());
    let answer = request.send().await.unwrap();
    serde_json::from_slice(&answer.bytes().await.unwrap()).unwrap()
}

impl Office {
    fn new() -> Self {
        let mock = Mock::start(&Options {
            messages: 10,
            chatter: false,
            ..Options::default()
        })
        .unwrap();
        let state = control(format!("{}/mock/state", mock.url()), json!({}));
        let channels = state["channels"].as_array().unwrap();
        let general = channels.iter().find(|channel| channel["name"] == CHANNEL);
        let channel = general.unwrap()["id"].as_str().unwrap().to_owned();
        Self { mock, channel }
    }

    fn huddle(&self, action: Value) {
        let mut body = action;
        body["channel"] = CHANNEL.into();
        control(format!("{}/mock/huddle", self.mock.url()), body);
    }

    fn join(&self, user: &str, tone: f32) -> Caller {
        let answer = post(
            format!("{}/api/rooms.join", self.mock.url()),
            &[("token", &Mock::token(user)), ("channel_id", &self.channel)],
            Mock::cookie(user),
        );
        assert_eq!(answer["ok"], true, "{answer}");
        let willy = &answer["call"]["free_willy"];
        let text = |value: &Value| value.as_str().unwrap().to_owned();
        let place = &willy["meeting"]["MediaPlacement"];
        let credentials = Credentials {
            attendee: text(&willy["attendee"]["AttendeeId"]),
            token: text(&willy["attendee"]["JoinToken"]),
            signaling_url: text(&place["SignalingUrl"]),
            audio_host: text(&place["AudioHostUrl"]),
        };
        let fake = Fake {
            voice: Voice::Tone(tone),
            ..Fake::default()
        };
        let devices = Devices {
            fake: Some(fake.clone()),
            ..Devices::default()
        };
        let (sender, events) = mpsc::channel();
        let call = taut_huddle::join(credentials.clone(), devices, false, move |event| {
            let _ = sender.send(event);
        });
        Caller {
            credentials,
            call: call.unwrap(),
            events,
            fake,
            seen: Vec::new(),
        }
    }
}

impl Caller {
    /// Waits for an event that fits, and gives it back.
    fn until(&mut self, what: &str, fits: impl Fn(&Event) -> bool) -> Event {
        let end = Instant::now() + Duration::from_secs(10);
        while Instant::now() < end {
            if let Ok(event) = self.events.recv_timeout(Duration::from_millis(100)) {
                self.seen.push(event.clone());
                if fits(&event) {
                    return event;
                }
            }
        }
        panic!("no {what} in {:?}", self.seen);
    }

    fn until_people(&mut self, what: &str, fits: impl Fn(&[Person]) -> bool) {
        self.until(
            what,
            |event| matches!(event, Event::People(people) if fits(people)),
        );
    }

    /// How much of a tone is in the next part of what this caller hears, from 0 to about 0.3.
    fn hears(&self, hz: f32) -> f32 {
        self.fake.heard.lock().unwrap().clear();
        std::thread::sleep(Duration::from_millis(500));
        let heard = self.fake.heard.lock().unwrap();
        assert!(
            heard.len() > ms(300),
            "the speaker got {} samples",
            heard.len()
        );
        let (mut sine, mut cosine) = (0.0, 0.0);
        for (at, sample) in heard.iter().enumerate() {
            let angle = at as f32 / 48_000.0 * hz * TAU;
            sine += sample * angle.sin();
            cosine += sample * angle.cos();
        }
        2.0 * (sine * sine + cosine * cosine).sqrt() / heard.len() as f32
    }

    fn until_hears(&self, hz: f32) {
        let end = Instant::now() + Duration::from_secs(8);
        while self.hears(hz) < 0.1 {
            assert!(Instant::now() < end, "the tone of {hz} Hz never comes");
        }
    }
}

/// A place that remembers what it shows.
#[derive(Default)]
struct Place {
    width: AtomicU32,
    count: AtomicU32,
    last: Mutex<Option<Picture>>,
}

impl Show for Place {
    fn width(&self) -> u32 {
        self.width.load(Ordering::Relaxed)
    }

    fn show(&self, picture: Picture) {
        self.count.fetch_add(1, Ordering::Relaxed);
        let old = self.last.lock().unwrap().replace(picture);
        if let Some(old) = old {
            old.pool.give(old.planes);
        }
    }
}

impl Place {
    fn new(width: u32) -> Arc<Self> {
        let place = Self::default();
        place.width.store(width, Ordering::Relaxed);
        Arc::new(place)
    }

    /// Waits for more pictures, and gives back their size.
    fn gets(&self, more: u32) -> (u32, u32) {
        let goal = self.count.load(Ordering::Relaxed) + more;
        let end = Instant::now() + Duration::from_secs(10);
        while self.count.load(Ordering::Relaxed) < goal {
            assert!(Instant::now() < end, "{more} more pictures never come");
            std::thread::sleep(Duration::from_millis(5));
        }
        let last = self.last.lock().unwrap();
        let picture = last.as_ref().unwrap();
        (picture.width, picture.height)
    }

    /// The brightness and the colours at a place, as parts of the width and the height.
    fn colour(&self, x: f32, y: f32) -> [i32; 3] {
        let last = self.last.lock().unwrap();
        let picture = last.as_ref().unwrap();
        let (width, height) = (picture.width as usize, picture.height as usize);
        let (x, y) = (
            (x * width as f32) as usize & !1,
            (y * height as f32) as usize & !1,
        );
        let [bright, colour] = &picture.planes;
        let pair = y / 2 * width + x;
        [bright[y * width + x], colour[pair], colour[pair + 1]].map(i32::from)
    }

    /// Whether the wall of a made-up person shows in the corner, in a colour like `like`.
    fn looks(&self, like: [i32; 3]) -> bool {
        let got = self.colour(0.96, 0.04);
        got.iter()
            .zip(like)
            .all(|(got, like)| (got - like).abs() < 8)
    }
}

impl Caller {
    fn until_videos(&mut self, what: &str, fits: impl Fn(&[Video]) -> bool) -> Vec<Video> {
        let event = self.until(
            what,
            |event| matches!(event, Event::Videos(videos) if fits(videos)),
        );
        let Event::Videos(videos) = event else {
            unreachable!()
        };
        videos
    }

    fn watch(&self, videos: &[(&Video, &Arc<Place>)]) {
        let watches = videos.iter().map(|(video, place)| Watch {
            stream: video.stream,
            on: Arc::clone(place) as Arc<dyn Show>,
        });
        self.call.send(Command::Watch(watches.collect()));
    }
}

fn film(scene: Scene) -> Film {
    Film {
        most: (640, 360),
        ..Film::new(Input::Fake(scene), None)
    }
}

/// A red and a blue wall, as brightness and colours.
const RED: ([u8; 3], [i32; 3]) = ([200, 40, 40], [92, 98, 202]);
const BLUE: ([u8; 3], [i32; 3]) = ([40, 40, 200], [66, 198, 112]);

#[test]
fn people_see_each_others_cameras_and_screens() {
    let office = Office::new();
    let mut ada = office.join("UADA", 440.0);
    let mut sam = office.join("USAM", 700.0);
    ada.until_people("second person", |people| people.len() == 2);

    // Ada sees Sam's camera while her own is off.
    sam.call
        .send(Command::Film(Some(film(Scene::Person(RED.0)))));
    sam.until("camera", |event| {
        *event == Event::Film(Filming::Runs(640, 360))
    });
    let videos = ada.until_videos("camera", |videos| videos.len() == 1);
    assert!(videos[0].user.ends_with("USAM") && !videos[0].screen);
    let from_sam = Place::new(600);
    ada.watch(&[(&videos[0], &from_sam)]);
    assert_eq!(from_sam.gets(5), (640, 360));
    assert!(from_sam.looks(RED.1), "{:?}", from_sam.colour(0.96, 0.04));

    // A small place gets a small picture, and one that nobody sees gets none.
    from_sam.width.store(150, Ordering::Relaxed);
    from_sam.gets(2);
    assert_eq!(from_sam.gets(1), (160, 90));
    from_sam.width.store(0, Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(200));
    let count = from_sam.count.load(Ordering::Relaxed);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(from_sam.count.load(Ordering::Relaxed), count);
    from_sam.width.store(600, Ordering::Relaxed);

    // Then Ada turns on hers, and both see each other.
    ada.call
        .send(Command::Film(Some(film(Scene::Person(BLUE.0)))));
    let videos = sam.until_videos("camera", |videos| videos.len() == 1);
    let from_ada = Place::new(600);
    sam.watch(&[(&videos[0], &from_ada)]);
    from_ada.gets(5);
    assert!(from_ada.looks(BLUE.1), "{:?}", from_ada.colour(0.96, 0.04));
    from_sam.gets(5);
    assert!(from_sam.looks(RED.1), "{:?}", from_sam.colour(0.96, 0.04));

    // Sam shares a screen beside the camera. Nobody new is in the call.
    let (sender, own) = mpsc::channel();
    let share = taut_huddle::share(&sam.credentials, film(Scene::Screen), move |event| {
        let _ = sender.send(event);
    });
    let share = share.unwrap();
    let videos = ada.until_videos("screen", |videos| videos.len() == 2);
    let screen = videos.iter().find(|video| video.screen).unwrap();
    let camera = videos.iter().find(|video| !video.screen).unwrap();
    assert!(screen.user.ends_with("USAM"));
    let from_screen = Place::new(600);
    ada.watch(&[(screen, &from_screen), (camera, &from_sam)]);
    from_screen.gets(3);
    let dark = from_screen.colour(0.95, 0.95);
    assert!((dark[0] - 44).abs() < 8, "{dark:?}");
    from_sam.gets(5);
    assert!(from_sam.looks(RED.1), "the camera shows the screen");
    let people = ada.seen.iter().rev().find_map(|event| match event {
        Event::People(people) => Some(people.len()),
        _ => None,
    });
    assert_eq!(people, Some(2));
    assert!(sam.seen.iter().all(|event| match event {
        Event::Videos(videos) => videos.iter().all(|video| !video.user.ends_with("USAM")),
        _ => true,
    }));

    // Ada looks at the camera only, then at the screen only.
    ada.watch(&[(camera, &from_sam)]);
    from_sam.gets(5);
    ada.watch(&[(screen, &from_screen)]);
    from_screen.gets(3);
    let dark = from_screen.colour(0.95, 0.95);
    assert!(
        (dark[0] - 44).abs() < 8,
        "the screen shows the camera: {dark:?}"
    );

    // The share ends, and the camera after it.
    share.send(Command::Leave);
    let ended = own.iter().any(|event| event == Event::Ended(End::Left));
    assert!(ended);
    ada.until_videos("camera alone", |videos| videos.len() == 1);
    sam.call.send(Command::Film(None));
    ada.until_videos("no video", |videos| videos.is_empty());
    from_ada.gets(5);
}

#[test]
fn videos_come_back_after_a_broken_network() {
    let office = Office::new();
    let mut ada = office.join("UADA", 440.0);
    let mut sam = office.join("USAM", 700.0);
    ada.until_people("second person", |people| people.len() == 2);
    sam.call
        .send(Command::Film(Some(film(Scene::Person(RED.0)))));
    let place = Place::new(600);
    let videos = ada.until_videos("camera", |videos| videos.len() == 1);
    ada.watch(&[(&videos[0], &place)]);
    place.gets(5);

    office.huddle(json!({"action": "drop", "user": "USAM"}));
    sam.until("connection", |event| *event == Event::Connected);
    ada.until_videos("no camera", |videos| videos.is_empty());
    let videos = ada.until_videos("camera", |videos| videos.len() == 1);
    ada.watch(&[(&videos[0], &place)]);
    place.gets(5);
    assert!(place.looks(RED.1), "{:?}", place.colour(0.96, 0.04));
}

#[test]
fn two_people_hear_each_other_mute_talk_and_leave() {
    let office = Office::new();
    let mut ada = office.join("UADA", 440.0);
    ada.until("connection", |event| *event == Event::Connected);
    let mut sam = office.join("USAM", 700.0);
    ada.until_people("second person", |people| people.len() == 2);
    sam.until_people("full list", |people| {
        people.len() == 2 && people.iter().any(|person| person.user.ends_with("UADA"))
    });
    ada.until_hears(700.0);
    sam.until_hears(440.0);
    assert!(ada.hears(440.0) < 0.03, "Ada hears herself");

    // Sam speaks, and the levels say so.
    let sams = |person: &Person| person.user.ends_with("USAM");
    let Some(Event::People(people)) = ada.seen.iter().rfind(|e| matches!(e, Event::People(_)))
    else {
        panic!("nobody is here");
    };
    let sam_id = people.iter().find(|p| sams(p)).unwrap().attendee.clone();
    ada.until("Sam's level", |event| {
        matches!(event, Event::Levels(levels) if levels.iter().any(|(id, level)| *id == sam_id && *level > 0.5))
    });

    sam.call.send(Command::Mute(true));
    ada.until_people("mute", |people| people.iter().any(|p| sams(p) && p.muted));
    std::thread::sleep(Duration::from_millis(300));
    assert!(ada.hears(700.0) < 0.01, "a muted person is heard");
    sam.call.send(Command::Listen(true));
    sam.until(
        "own voice",
        |event| matches!(event, Event::Heard(level) if *level > 0.5),
    );
    sam.call.send(Command::Listen(false));
    sam.call.send(Command::TestSpeaker);
    // The second bell fades, so its mean over the time is low.
    assert!(sam.hears(987.8) > 0.02, "the test sound does not play");
    assert!(ada.hears(987.8) < 0.01, "a test sound is heard by others");
    let health = ada.until("health", |event| matches!(event, Event::Health(_)));
    let Event::Health(health) = health else {
        unreachable!()
    };
    assert!(health.relayed, "the call does not take the relay");
    assert!(health.latency.is_some_and(|time| time.as_millis() < 500));
    assert!(health.lost < 0.05, "{health:?}");
    sam.call.send(Command::Mute(false));
    ada.until_hears(700.0);

    sam.call.send(Command::Send {
        topic: "data-channel".into(),
        data: b"tada".to_vec(),
        lifetime_ms: 0,
    });
    let message = ada.until("message", |event| matches!(event, Event::Message(_)));
    let Event::Message(message) = message else {
        unreachable!()
    };
    assert_eq!(
        (message.data.as_slice(), message.attendee),
        (b"tada".as_slice(), sam_id)
    );

    sam.call.send(Command::Leave);
    sam.until("end", |event| *event == Event::Ended(End::Left));
    ada.until_people("one person", |people| people.len() == 1);
}

#[test]
fn a_call_survives_a_broken_network_and_ends_for_all() {
    let office = Office::new();
    let mut ada = office.join("UADA", 440.0);
    let mut sam = office.join("USAM", 700.0);
    ada.until_people("second person", |people| people.len() == 2);
    ada.until_hears(700.0);

    office.huddle(json!({"action": "drop", "user": "UADA"}));
    ada.until("reconnect", |event| matches!(event, Event::Reconnecting(_)));
    ada.until("connection", |event| *event == Event::Connected);
    ada.until_hears(700.0);
    sam.until_hears(440.0);

    office.huddle(json!({"action": "remove", "user": "USAM"}));
    sam.until("removal", |event| *event == Event::Ended(End::Removed));
    office.huddle(json!({"action": "end"}));
    ada.until("end", |event| *event == Event::Ended(End::Over));
}

#[test]
fn a_call_does_not_come_back_to_a_server_that_it_stops() {
    let office = Office::new();
    let mut ada = office.join("UADA", 440.0);
    ada.until("connection", |event| *event == Event::Connected);
    let mut sam = office.join("USAM", 700.0);
    sam.until("connection", |event| *event == Event::Connected);

    // The server hangs right after Sam's offer.
    office.huddle(json!({"action": "hang"}));
    let end = sam.until("end", |event| matches!(event, Event::Ended(_)));
    assert!(matches!(end, Event::Ended(End::Failed(_))), "{end:?}");
    let tries = |event: &Event| matches!(event, Event::Reconnecting(_));
    assert!(!sam.seen.iter().any(tries), "{:?}", sam.seen);

    // The server drops Sam twice right after he came.
    let mut sam = office.join("USAM", 700.0);
    for _ in 0..2 {
        sam.until("connection", |event| *event == Event::Connected);
        office.huddle(json!({"action": "drop", "user": "USAM"}));
    }
    let end = sam.until("end", |event| matches!(event, Event::Ended(_)));
    assert!(matches!(end, Event::Ended(End::Failed(_))), "{end:?}");
}

#[test]
fn a_wrong_token_ends_at_once() {
    let office = Office::new();
    drop(office.join("UADA", 440.0));
    let credentials = Credentials {
        attendee: "nobody".into(),
        token: "wrong".into(),
        signaling_url: format!(
            "{}/chime/R000000001",
            office.mock.url().replace("http", "ws")
        ),
        audio_host: office.mock.url().replace("http://", ""),
    };
    let (sender, events) = mpsc::channel();
    let devices = Devices {
        fake: Some(Fake::default()),
        ..Devices::default()
    };
    let _call = taut_huddle::join(credentials, devices, false, move |event| {
        let _ = sender.send(event);
    });
    let end = events.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(matches!(end, Event::Ended(End::Failed(_))), "{end:?}");
}

#[test]
fn a_test_tries_every_part_and_waits_for_the_answer_of_the_user() {
    let office = Office::new();
    let answer = post(
        format!("{}/api/huddles.readiness", office.mock.url()),
        &[("token", &Mock::token("UADA"))],
        Mock::cookie("UADA"),
    );
    let willy = &answer["free_willy"];
    let text = |value: &Value| value.as_str().unwrap().to_owned();
    let place = &willy["meeting"]["MediaPlacement"];
    let fake = Fake::default();
    let kit = Kit {
        devices: Devices {
            fake: Some(fake.clone()),
            ..Devices::default()
        },
        camera: Input::Fake(Scene::Person([90, 90, 90])),
        screen: Input::Fake(Scene::Screen),
        credentials: Credentials {
            attendee: text(&willy["attendee"]["AttendeeId"]),
            token: text(&willy["attendee"]["JoinToken"]),
            signaling_url: text(&place["SignalingUrl"]),
            audio_host: text(&place["AudioHostUrl"]),
        },
    };
    let (sender, news) = mpsc::channel();
    let check = check::run(kit, move |event| sender.send(event).unwrap_or(())).unwrap();
    let next = || news.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(next(), News::Began(Part::Microphone));
    assert_eq!(next(), News::Ended(Part::Microphone, Outcome::Good));
    assert_eq!(next(), News::Began(Part::Speaker));
    assert!(news.recv_timeout(Duration::from_millis(500)).is_err());
    let loud = fake.heard.lock().unwrap().iter().any(|s| s.abs() > 0.05);
    assert!(loud, "the user must hear something");
    check.hears(false);
    let mut outcomes = Vec::new();
    while let Ok(event) = news.recv_timeout(Duration::from_secs(20)) {
        if let News::Ended(part, outcome) = event {
            outcomes.push((part, outcome));
        }
    }
    let wanted = Part::ALL.into_iter().skip(1).map(|part| {
        let good = part != Part::Speaker;
        (part, if good { Outcome::Good } else { Outcome::Failed })
    });
    assert_eq!(outcomes, wanted.collect::<Vec<_>>());
}

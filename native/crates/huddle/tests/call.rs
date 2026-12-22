//! Whole calls between real clients, through the media server of the test workspace.

use std::{
    f32::consts::TAU,
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use taut_huddle::{
    Call, Command, Credentials, Devices, End, Event, Fake, Person, Voice, audio::ms,
};
use taut_mock::{Mock, Options};

const CHANNEL: &str = "general";

struct Office {
    mock: Mock,
    channel: String,
}

struct Caller {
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
        let call = taut_huddle::join(credentials, devices, false, move |event| {
            let _ = sender.send(event);
        });
        Caller {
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
    ada.until("reconnect", |event| *event == Event::Reconnecting);
    ada.until("connection", |event| *event == Event::Connected);
    ada.until_hears(700.0);
    sam.until_hears(440.0);

    office.huddle(json!({"action": "remove", "user": "USAM"}));
    sam.until("removal", |event| *event == Event::Ended(End::Removed));
    office.huddle(json!({"action": "end"}));
    ada.until("end", |event| *event == Event::Ended(End::Over));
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

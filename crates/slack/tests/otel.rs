//! The traces of a whole run, on their way to Ruck's server.

use std::io::Read as _;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use taut_mock::{ME, Mock, Options};
use taut_slack::engine::Outgoing;
use taut_slack::privacy::{self, Level, Privacy, Share, Topic};
use taut_slack::{Cmd, Engine, Event, Id, Session, otel, trace};

const LIMIT: Duration = Duration::from_secs(20);

fn read(batch: &[u8]) -> Vec<Value> {
    let mut text = String::new();
    let mut reader = flate2::read::GzDecoder::new(batch);
    reader.read_to_string(&mut text).unwrap();
    let lines = text.lines();
    lines
        .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e} in {line}")))
        .collect()
}

#[test]
fn a_run_is_traced_from_the_command_to_its_result_without_credentials() {
    let mock = Mock::start(&Options {
        messages: 200,
        chatter: false,
        enterprise: true,
        ..Options::default()
    })
    .unwrap();
    let folder = std::env::temp_dir().join(format!("taut-traces-{}", std::process::id()));
    let key = trace::key();
    otel::start(mock.url(), key.clone(), Some(folder.clone()), "1".into());
    let session = Session {
        base_url: mock.url(),
        token: Mock::org_token(ME),
        cookie: Mock::cookie(ME),
        ..Session::default()
    };
    let engine = Engine::start(session, || {}).unwrap();
    let until = |what: &str, done: &mut dyn FnMut(&Event) -> bool| {
        let end = Instant::now() + LIMIT;
        while !engine
            .wait(Duration::from_millis(50))
            .is_some_and(|event| done(&event))
        {
            assert!(Instant::now() < end, "timed out waiting until {what}");
        }
    };
    let (mut booted, mut connected) = (false, false);
    until("the workspace loads", &mut |event| {
        booted |= matches!(event, Event::Boot(_));
        connected |= matches!(event, Event::Connected { .. });
        booted && connected
    });
    // Other people's credentials can be in a message, too.
    let text = "see https://example.com/a?access_token=hunter2hunter2&page=3 and xoxb-1-other \
                {\"password\": \"correct horse\"}";
    let press = otel::root("press");
    press.run(|| {
        engine.send(Cmd::Send(Outgoing {
            channel: Id::new("C0001GENERAL"),
            thread: None,
            text: text.into(),
            body: None,
            broadcast: false,
            client_msg_id: "11111111-1111-4111-8111-111111111111".into(),
            without_preview: Vec::new(),
            attachments: Vec::new(),
        }));
    });
    // A plugin can bring a credential of its own.
    engine.send(Cmd::Call {
        id: 1,
        plugin: true,
        method: "api.test".into(),
        params: vec![("X-Api-Key".into(), "swordfish".into())],
    });
    drop(press);
    let (mut sent, mut came) = (false, false);
    until("the message is there", &mut |event| {
        sent |= matches!(event, Event::Sent { .. });
        came |= matches!(event, Event::Message { .. });
        sent && came
    });
    // The socket is done with one message, and has traced it, when the next one comes.
    mock.say("C0004CODE", json!({"user": "UADA", "text": "next"}));
    until(
        "the next message is there",
        &mut |event| matches!(event, Event::Message { channel, .. } if channel.as_str() == "C0004CODE"),
    );
    // They go out with a bug report, and do not wait for their next turn.
    trace::Report::new().send(mock.url(), key.clone(), None, |_| {});
    let end = Instant::now() + LIMIT;
    while mock.traces().is_empty() {
        assert!(Instant::now() < end, "no batch came");
        std::thread::sleep(Duration::from_millis(20));
    }
    drop(engine);
    // The rest waits in the folder for the next run.
    trace::finish();
    let mut lines: Vec<Value> = mock.traces().iter().flat_map(|batch| read(batch)).collect();
    for file in std::fs::read_dir(&folder).into_iter().flatten() {
        lines.extend(read(&std::fs::read(file.unwrap().path()).unwrap()));
    }

    let all =
        |name: &str| -> Vec<&Value> { lines.iter().filter(|line| line["name"] == name).collect() };
    let parent = |of: &Value| {
        let mut spans = lines.iter();
        spans.find(|line| line["span"] == of["parent"]).unwrap()
    };
    let post = all("chat.postMessage")[0];
    assert_eq!(post["attributes"]["status"], 200);
    assert_eq!(post["attributes"]["answer"]["ok"], true);
    assert_eq!(post["attributes"]["parameters"]["channel"], "C0001GENERAL");
    let command = parent(post);
    assert_eq!(command["name"], "command");
    assert_eq!(parent(command)["name"], "press");
    let event = all("event").into_iter().find(|event| {
        let event = event["attributes"]["event"].as_str();
        event.unwrap().starts_with("Sent")
    });
    assert_eq!(event.unwrap()["trace"], post["trace"]);
    let socket = all("socket").into_iter().find(|frame| {
        let message = &frame["attributes"]["message"];
        message["type"] == "message" && message["channel"] == "C0001GENERAL"
    });
    assert!(socket.is_some(), "the message also came from the socket");
    assert_eq!(all("client.init")[0]["attributes"]["status"], 200);

    let written = Value::from(lines.clone()).to_string();
    assert!(written.contains("example.com/a?access_token="));
    assert!(written.contains("&page=3"));
    let (cookie, token) = (Mock::cookie(ME), Mock::token(ME));
    for secret in [
        &cookie,
        &token,
        &key,
        "xox",
        "hunter2",
        "correct horse",
        "swordfish",
    ] {
        let at = written.find(secret);
        let near = at.map(|at| &written[at.saturating_sub(100)..at + secret.len()]);
        assert!(at.is_none(), "{secret} is in {near:?}");
    }

    // Without contents, only names of methods, codes and numbers are left.
    let mut choice = Privacy::default();
    choice.set_contents(false);
    choice.set(Topic::Clicks, Share::Never);
    let before = otel::root("chat.update");
    privacy::allow(&choice);
    assert!(!folder.exists(), "what waits has contents");
    drop(before);
    let mut span = otel::root("chat.postMessage".to_owned());
    span.set("text", "the dino park").set("status", 200);
    span.fail("no_text");
    drop(span);
    otel::root("Orpheus wrote".to_owned()).fail("meet Orpheus");
    drop(otel::root("press"));
    trace::finish();
    let files = std::fs::read_dir(&folder).unwrap().flatten();
    let left: Vec<Value> = files
        .flat_map(|file| read(&std::fs::read(file.path()).unwrap()))
        .filter(|line| line["kind"] != "source")
        .collect();
    let left: Vec<_> = left
        .iter()
        .map(|line| json!([line["name"], line["error"], line["attributes"]]))
        .collect();
    let wanted = [
        json!(["chat.postMessage", "no_text", {"status": 200}]),
        json!(["?", "?", {}]),
    ];
    assert_eq!(left, wanted);

    privacy::allow(&Privacy::of(Level::Nothing));
    assert!(!folder.exists(), "nothing waits without the leave");
    assert!(!otel::on());

    // The user can take it back, and then the server is asked again.
    privacy::allow(&Privacy::default());
    otel::start(mock.url(), key, Some(folder), "1".into());
    let end = Instant::now() + LIMIT;
    while !otel::trusted() {
        assert!(Instant::now() < end, "the traces do not go on");
        std::thread::sleep(Duration::from_millis(20));
    }
}

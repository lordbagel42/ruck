//! The real client against the local workspace server.

use std::time::{Duration, Instant};

use taut_mock::{ME, Mock, Options};
use taut_slack::engine::{Outgoing, Source};
use taut_slack::model::Delivery;
use taut_slack::{Client, Cmd, Engine, Error, Event, Id, Session, Store};

const LIMIT: Duration = Duration::from_secs(10);

fn mock() -> Mock {
    Mock::start(&Options {
        messages: 400,
        chatter: false,
        ..Options::default()
    })
    .unwrap()
}

fn session(mock: &Mock, user: &str) -> Session {
    Session {
        base_url: mock.url(),
        token: Mock::token(user),
        cookie: Mock::cookie(user),
        enterprise: None,
    }
}

struct App {
    engine: Engine,
    store: Store,
}

impl App {
    fn new(mock: &Mock, user: &str) -> Self {
        let mut app = Self {
            engine: Engine::start(session(mock, user), || {}).unwrap(),
            store: Store::default(),
        };
        app.until("the workspace loads", |app| {
            app.store.booted && app.store.connected && !app.store.emoji.is_empty()
        });
        app
    }

    /// Applies events until a condition holds.
    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        let end = Instant::now() + LIMIT;
        while !done(self) {
            assert!(Instant::now() < end, "timed out waiting until {what}");
            if let Some(event) = self.engine.wait(Duration::from_millis(50)) {
                self.store.apply(event, Instant::now());
            }
        }
    }

    fn open(&mut self, channel: &Id) {
        if let Some(cmd) = self.store.open(channel) {
            self.engine.send(cmd);
        }
        let id = channel.clone();
        self.until("the channel loads", move |app| {
            app.store
                .timeline(&id)
                .is_some_and(|t| !t.messages.is_empty())
        });
    }

    fn say(&mut self, channel: &Id, text: &str) {
        let cmd = self.store.send(Outgoing {
            channel: channel.clone(),
            thread: None,
            text: text.into(),
            body: None,
            broadcast: false,
            client_msg_id: String::new(),
            without_preview: Vec::new(),
        });
        self.engine.send(cmd);
    }

    fn last(&self, channel: &Id) -> &taut_slack::model::Message {
        self.store
            .timeline(channel)
            .unwrap()
            .messages
            .last()
            .unwrap()
    }
}

/// Calls a control endpoint with the plugin fetch, which carries no credentials.
fn control(app: &App, mock: &Mock, action: &str, body: serde_json::Value) {
    let fetch = taut_slack::client::Fetch {
        url: format!("{}/mock/{action}", mock.url()),
        method: "POST".into(),
        headers: Vec::new(),
        body: Some(body.to_string()),
        hosts: vec!["127.0.0.1".into()],
    };
    let client = app.engine.client().clone();
    let (tx, rx) = std::sync::mpsc::channel();
    app.engine.spawner().unwrap().spawn(async move {
        tx.send(client.fetch(fetch).await).ok();
    });
    let answer = rx.recv_timeout(LIMIT).unwrap().unwrap();
    assert_eq!(answer.status, 200, "{}", answer.body);
}

/// Waits for something that a plugin asked for.
fn wait<T: Send + 'static>(
    app: &App,
    work: impl Future<Output = Result<T, taut_slack::client::Error>> + Send + 'static,
) -> Result<T, taut_slack::client::Error> {
    let (tx, rx) = std::sync::mpsc::channel();
    app.engine.spawner().unwrap().spawn(async move {
        tx.send(work.await).ok();
    });
    rx.recv_timeout(LIMIT).unwrap()
}

#[test]
fn a_plugin_never_sees_a_credential() {
    let mock = mock();
    let app = App::new(&mock, ME);
    let token = Mock::token(ME);
    let call = |method: &'static str, params: Vec<(&'static str, String)>| {
        let client = app.engine.client().clone();
        wait(&app, async move {
            let params: Vec<_> = params.iter().map(|(k, v)| (*k, v.as_str())).collect();
            client.call_for_plugin(method, &params).await
        })
    };
    let general = || ("channel", "C0001GENERAL".to_owned());
    let echo = call(
        "chat.postMessage",
        vec![general(), ("text", format!("my token is {token}"))],
    );
    assert!(!echo.unwrap().to_string().contains(&token));
    let history = call("conversations.history", vec![general()]).unwrap();
    let history = history.to_string();
    assert!(history.contains("[hidden by Taut]") && !history.contains(&token));

    let rights = vec![
        ("permissions", r#"["CAN_AT_CHANNEL"]"#.to_owned()),
        ("channel_id", "C0001GENERAL".to_owned()),
    ];
    let allowed = call("permissions/info", rights).unwrap()["allowed"].take();
    assert_eq!(allowed, serde_json::json!(["CAN_AT_CHANNEL"]));
    for method in [
        "auth.test",
        "rtm.connect",
        "",
        "../api/auth.test",
        "x/../../api/auth.test",
        "a?b",
    ] {
        assert!(call(method, Vec::new()).is_err(), "{method}");
    }
    let other = ("token", "xoxp-1".to_owned());
    assert!(call("conversations.history", vec![general(), other]).is_err());
}

#[test]
fn a_plugin_fetch_reaches_only_its_hosts() {
    let mock = mock();
    let app = App::new(&mock, ME);
    let fetch = |hosts: &[&str]| {
        let client = app.engine.client().clone();
        let request = taut_slack::client::Fetch {
            url: format!("{}/mock/state", mock.url()),
            method: "POST".into(),
            headers: Vec::new(),
            body: None,
            hosts: hosts.iter().map(|host| (*host).into()).collect(),
        };
        wait(&app, async move { client.fetch(request).await })
    };
    assert_eq!(fetch(&["127.0.0.1"]).unwrap().status, 200);
    assert!(fetch(&["example.com"]).is_err());
    assert!(fetch(&[]).is_err());
}

#[test]
fn two_people_talk() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut me = App::new(&mock, ME);
    let mut ada = App::new(&mock, "UADA");
    me.open(&general);
    ada.open(&general);

    me.say(&general, "hello *Ada*");
    let id = general.clone();
    ada.until("the message arrives", move |app| {
        app.last(&id).text == "hello *Ada*"
    });
    let id = general.clone();
    me.until("the message is delivered", move |app| {
        app.last(&id).delivery == Delivery::Sent
    });
    let count = |app: &App| {
        let messages = &app.store.timeline("C0001GENERAL").unwrap().messages;
        messages.iter().filter(|m| m.text == "hello *Ada*").count()
    };
    assert_eq!(count(&me), 1);

    let ts = ada.last(&general).ts;
    let cmd = ada.store.toggle_reaction(&general, ts, "wave").unwrap();
    ada.engine.send(cmd);
    let id = general.clone();
    me.until("the reaction arrives", move |app| {
        app.last(&id).reactions.iter().any(|r| r.name == "wave")
    });

    me.engine.send(Cmd::Edit {
        channel: general.clone(),
        text: "hello everyone".into(),
        body: None,
        before: std::sync::Arc::new(ada.last(&general).clone()),
    });
    let id = general.clone();
    ada.until("the edit arrives", move |app| {
        let last = app.last(&id);
        last.text == "hello everyone" && last.edited.is_some() && last.reactions.len() == 1
    });
    me.engine.send(Cmd::Delete {
        channel: general.clone(),
        ts,
    });
    let id = general.clone();
    ada.until("the message goes away", move |app| app.last(&id).ts != ts);
}

#[test]
fn threads_users_and_search() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    assert!(app.store.user("ULEO").is_none(), "users load on demand");
    let cmd = app.store.take_wanted().unwrap();
    app.engine.send(cmd);
    app.until("the user loads", |app| app.store.user("ULEO").is_some());

    app.engine.send(Cmd::Threads { before: None });
    app.until("threads load", |app| app.store.threads_loaded);
    let thread = app
        .store
        .threads
        .iter()
        .find(|t| t.root.text.contains("How did you measure"))
        .expect("the seeded thread")
        .clone();
    assert!(thread.unread > 0);
    let cmd = app
        .store
        .open_thread(&general, thread.root.ts)
        .expect("a request");
    app.engine.send(cmd);
    let (id, root) = (general.clone(), thread.root.ts);
    app.until("the thread loads", move |app| {
        app.store.thread(&id, root).unwrap().messages.len() == 7
    });

    app.engine.send(Cmd::Search {
        query: "sky shader from:@rosa".into(),
        page: 1,
        sort: "timestamp",
        direction: "desc",
        only: Vec::new(),
    });
    let end = Instant::now() + LIMIT;
    loop {
        assert!(Instant::now() < end, "no search result");
        if let Some(Event::Search { result, .. }) = app.engine.wait(LIMIT) {
            let hits = result.unwrap().hits;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].channel, general);
            break;
        }
    }
}

#[test]
fn a_lost_socket_comes_back_without_a_gap() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    control(&app, &mock, "disconnect", serde_json::json!({}));
    app.until("the socket closes", |app| !app.store.connected);
    control(
        &app,
        &mock,
        "say",
        serde_json::json!({"channel": "general", "text": "while you were out"}),
    );
    app.until("the socket opens again", |app| app.store.connected);
    let cmd = app.store.open(&general).expect("stale history reloads");
    app.engine.send(cmd);
    let id = general.clone();
    app.until("the missed message shows", move |app| {
        app.last(&id).text == "while you were out"
    });
}

#[test]
fn rate_limits_are_waited_out_and_failures_are_shown() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    control(
        &app,
        &mock,
        "fail",
        serde_json::json!({"method": "chat.postMessage", "retry_after": 1}),
    );
    app.say(&general, "patience");
    let id = general.clone();
    app.until("the message is delivered late", move |app| {
        app.last(&id).delivery == Delivery::Sent
    });
    control(
        &app,
        &mock,
        "fail",
        serde_json::json!({"method": "chat.postMessage", "error": "restricted_action"}),
    );
    app.say(&general, "nope");
    let id = general.clone();
    app.until("the message fails", move |app| {
        app.last(&id).delivery == Delivery::Failed
    });
}

#[test]
fn sign_in_reads_the_token_from_the_page() {
    let mock = mock();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let session = taut_slack::client::sign_in(&mock.url(), &Mock::cookie(ME))
            .await
            .unwrap();
        assert_eq!(session.token, Mock::token(ME));
        let client = Client::new(session).unwrap();
        assert_eq!(
            client.call("auth.test", &[]).await.unwrap()["user_id"],
            "U0ME"
        );

        let wrong = Client::new(Session {
            cookie: "wrong".into(),
            ..client.session().clone()
        });
        let error = wrong.unwrap().call("auth.test", &[]).await.unwrap_err();
        assert_eq!(error, Error::Slack("invalid_auth".into()));
        assert!(error.is_signed_out());
    });
}

#[test]
fn a_canvas_is_read_and_changed() {
    use taut_slack::canvas::{Canvas, Change, Kind};
    let mock = mock();
    let app = App::new(&mock, ME);
    let channel = Id::from("C0004CODE");
    let id = app.store.channel(&channel).unwrap().canvas.clone().unwrap();
    let next = |app: &App| -> Canvas {
        let end = Instant::now() + LIMIT;
        loop {
            assert!(Instant::now() < end, "no canvas");
            if let Some(Event::Canvas(canvas)) = app.engine.wait(LIMIT) {
                return *canvas;
            }
        }
    };
    app.engine.send(Cmd::Canvas(id.clone()));
    let canvas = next(&app);
    assert_eq!(canvas.title, "How we work");
    let open = |canvas: &Canvas| {
        let open = canvas
            .blocks
            .iter()
            .filter(|block| matches!(block.kind, Kind::Check { done: false, .. }));
        open.cloned().collect::<Vec<_>>()
    };
    let before = open(&canvas);
    let mut ticked = before[0].clone();
    ticked.kind = Kind::Check {
        depth: 0,
        done: true,
    };
    app.engine.send(Cmd::EditCanvas {
        canvas: id,
        changes: vec![
            Change::Replace {
                section: ticked.id.clone(),
                markdown: ticked.markdown(),
            },
            Change::InsertAfter {
                section: ticked.id.clone(),
                markdown: "- [ ] a*b".replace('*', "\\*"),
            },
        ],
    });
    let after = open(&next(&app));
    assert_eq!(after.len(), before.len());
    assert_eq!(after[0].markdown(), "- [ ] a\\*b");
    assert_eq!(after[1], before[1]);
}

#[test]
fn settings_reach_the_users_other_clients_and_come_back() {
    let mock = mock();
    let mut here = App::new(&mock, ME);
    let mut there = App::new(&mock, ME);
    assert!(!here.store.pref_on("time24", false));
    // A fast change of mind ends with the last choice.
    for value in ["show_all", "show_unreads_only"].repeat(20) {
        let cmd = here.store.set_pref("sidebar_behavior", value);
        here.engine.send(cmd);
    }
    for (name, value) in [
        ("time24", "true"),
        ("sidebar_behavior", "show_mentions_only"),
        // Slack keeps this one among the settings for notifications.
        ("no_text_in_notifications", "true"),
    ] {
        let cmd = here.store.set_pref(name, value);
        here.engine.send(cmd);
    }
    assert!(here.store.pref_on("time24", false));
    let changed = |app: &App| {
        app.store.pref_on("time24", false)
            && app.store.pref_text("sidebar_behavior") == "show_mentions_only"
            && app.store.pref_on("no_text_in_notifications", false)
    };
    there.until("the other client has the settings", changed);
    assert!(there.store.is_muted("C0012INFRAALERTS"));
    assert!(changed(&App::new(&mock, ME)));
}

#[test]
fn the_last_choice_wins_where_an_earlier_one_is_slow() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut here = App::new(&mock, ME);
    let mut there = App::new(&mock, "UADA");
    here.open(&general);
    there.open(&general);
    here.say(&general, "vote");
    let id = general.clone();
    here.until("the message is sent", move |app| {
        app.last(&id).delivery == Delivery::Sent
    });
    let ts = here.last(&general).ts;
    let voted = |app: &App| {
        let message = app.store.message(&general, ts);
        message.is_some_and(|message| message.reactions.iter().any(|one| one.name == "tada"))
    };
    let toggle = |app: &mut App| {
        let cmd = app.store.toggle_reaction(&general, ts, "tada").unwrap();
        app.engine.send(cmd);
    };
    toggle(&mut here);
    there.until("the vote arrives", voted);
    control(
        &here,
        &mock,
        "fail",
        serde_json::json!({"method": "reactions.remove", "retry_after": 1}),
    );
    toggle(&mut here);
    toggle(&mut here);
    there.until("the vote goes", |app| !voted(app));
    there.until("the vote comes back", voted);
}

/// The mock refuses a file until the socket says that it exists.
#[test]
fn new_files_are_shared_once_slack_has_made_them() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    let file = |name: &str| {
        let bytes = Source::Bytes(name.as_bytes().into());
        (name.to_owned(), String::new(), bytes)
    };
    app.engine.send(Cmd::Upload {
        id: 1,
        channel: general.clone(),
        thread: None,
        comment: taut_slack::body::parse(&serde_json::Value::Null, "two files"),
        broadcast: false,
        files: vec![file("one.txt"), file("two.txt")],
    });
    app.until("the files arrive", |app| {
        app.last(&general).files.len() == 2
    });
}

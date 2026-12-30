//! The real client against the local workspace server.

use std::time::{Duration, Instant};

use ruck_mock::{ME, Mock, Options};
use ruck_slack::engine::{Outgoing, Source};
use ruck_slack::model::Delivery;
use ruck_slack::{Client, Cmd, Engine, Error, Event, Id, Part, Session, Store, Ts};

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
        ..Session::default()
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
            app.store.booted && app.store.connected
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
            attachments: Vec::new(),
        });
        self.engine.send(cmd);
    }

    fn last(&self, channel: &Id) -> &ruck_slack::model::Message {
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
    let fetch = ruck_slack::client::Fetch {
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
    work: impl Future<Output = Result<T, ruck_slack::client::Error>> + Send + 'static,
) -> Result<T, ruck_slack::client::Error> {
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
            client.call_for_plugin(method, &params, true).await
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
    assert!(history.contains("[hidden by Ruck]") && !history.contains(&token));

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
        let request = ruck_slack::client::Fetch {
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
fn a_long_thread_loads_in_parts() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    let root = app.last(&general).ts;
    for number in 0..450 {
        let reply = serde_json::json!({"channel": "general", "thread_ts": root.to_string(),
            "text": format!("reply {number}")});
        control(&app, &mock, "say", reply);
    }
    // The socket tells of each reply. They must come from the thread itself.
    let id = general.clone();
    app.until("the replies are over", move |app| {
        app.store.message(&id, root).unwrap().reply_count == 450
    });
    let load = |app: &mut App, cmd: Option<Cmd>| {
        let before = app.store.thread(&general, root).unwrap().version;
        app.engine.send(cmd.expect("a request"));
        let id = general.clone();
        app.until("the part loads", move |app| {
            app.store.thread(&id, root).unwrap().version > before
        });
        let thread = app.store.thread(&general, root).unwrap();
        assert_eq!(thread.reply_total(root), 450);
        assert_eq!(thread.messages[0].ts, root);
        let numbers = thread.messages[1..].iter().map(|m| {
            let number = m.text.strip_prefix("reply ").unwrap();
            number.parse::<usize>().unwrap()
        });
        let numbers: Vec<_> = numbers.collect();
        assert!(numbers.windows(2).all(|pair| pair[0] + 1 == pair[1]));
        let ends = (numbers[0], numbers[numbers.len() - 1]);
        (ends, thread.has_more, thread.detached)
    };
    let cmd = app.store.open_thread(&general, root);
    let part = load(&mut app, cmd);
    assert_eq!(part, ((0, 198), false, true));
    let there = app.store.thread(&general, root).unwrap().messages[150].ts;
    assert!(
        app.store
            .open_thread_at(&general, root, Part::Around(there))
            .is_none()
    );

    // The end, and then the page before it.
    let cmd = app.store.open_thread_at(&general, root, Part::End);
    let part = load(&mut app, cmd);
    assert_eq!(part, ((251, 449), true, false));
    let cmd = app.store.load_replies(&general, root, false);
    let part = load(&mut app, cmd);
    assert_eq!(part, ((53, 449), true, false));

    // Around a reply, on to the end and back to the start.
    let cmd = app
        .store
        .open_thread_at(&general, root, Part::Around(there));
    assert!(cmd.is_none(), "it is loaded");
    let first = app.store.thread(&general, root).unwrap().messages[1].ts;
    let cmd = app.store.open_thread_at(&general, root, Part::Start);
    load(&mut app, cmd);
    let cmd = app
        .store
        .open_thread_at(&general, root, Part::Around(Ts(first.0 + 1)));
    assert!(cmd.is_none(), "it is loaded");
    let cmd = app.store.load_replies(&general, root, true);
    let part = load(&mut app, cmd);
    assert_eq!(part, ((0, 396), false, true));
    // A new reply shows once the thread reaches it.
    let reply = serde_json::json!({"channel": "general", "thread_ts": root.to_string(),
        "text": "reply 450"});
    control(&app, &mock, "say", reply);
    let id = general.clone();
    app.until("the reply comes", move |app| {
        app.store.message(&id, root).unwrap().reply_count == 451
    });
    let newest = |app: &App| {
        let thread = app.store.thread(&general, root).unwrap();
        thread.messages.last().unwrap().text.clone()
    };
    assert_eq!(newest(&app), "reply 396");
    let cmd = app.store.load_replies(&general, root, true);
    app.engine.send(cmd.expect("a request"));
    let id = general.clone();
    app.until("the end loads", move |app| {
        !app.store.thread(&id, root).unwrap().detached
    });
    assert_eq!(newest(&app), "reply 450");
    let thread = app.store.thread(&general, root).unwrap();
    assert_eq!(thread.messages.len(), 452);
}

/// A jump from the activity list to an early reply of a long thread finds the replies before it.
#[test]
fn a_long_thread_keeps_the_replies_before_a_jump() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    let root = app.last(&general).ts;
    for number in 0..450 {
        let reply = serde_json::json!({"channel": "general", "thread_ts": root.to_string(),
            "text": format!("reply {number}")});
        control(&app, &mock, "say", reply);
    }
    let id = general.clone();
    app.until("the replies are over", move |app| {
        app.store.message(&id, root).unwrap().reply_count == 450
    });
    let cmd = app.store.open_thread(&general, root);
    app.engine.send(cmd.expect("a request"));
    let id = general.clone();
    app.until("the start loads", move |app| {
        app.store
            .thread(&id, root)
            .is_some_and(|thread| thread.load == ruck_slack::store::Load::Ready)
    });
    let thread = app.store.thread(&general, root).unwrap();
    assert_eq!(thread.messages[1].text, "reply 0");
    let goal = thread
        .messages
        .iter()
        .find(|message| message.text == "reply 100")
        .expect("the goal is loaded");
    let goal = goal.ts;
    assert!(
        app.store
            .open_thread_at(&general, root, Part::Around(goal))
            .is_none(),
        "the jump needs no other page"
    );
}

/// Slack's directory says less than the start does.
#[test]
fn the_directory_keeps_what_the_start_said() {
    let mock = mock();
    let mut app = App::new(&mock, ME);
    let joined = |app: &App| {
        let mut all: Vec<_> = app.store.channels().filter(|c| c.is_member).collect();
        all.sort_by_key(|channel| channel.id.clone());
        all.iter().map(|c| c.id.clone()).collect::<Vec<_>>()
    };
    let before = joined(&app);
    let mut wanted = before.clone();
    wanted.push("ULEO".into());
    app.engine.send(Cmd::Find(wanted));
    app.engine.send(Cmd::FindChannels {
        query: String::new(),
    });
    app.until("another channel loads", |app| {
        app.store.channels().any(|channel| !channel.is_member)
    });
    app.until("the user loads", |app| app.store.user("ULEO").is_some());
    assert_eq!(joined(&app), before);

    let picture = app.store.user("ULEO").unwrap().avatar.clone().unwrap();
    assert!(picture.starts_with("https://ca.slack-edge.com/T0MOCK0001-ULEO-"));
    let client = app.engine.client().clone();
    let bytes = wait(
        &app,
        async move { client.download(&picture, 1 << 20).await },
    );
    assert!(bytes.unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn a_restored_user_without_a_picture_is_loaded_again() {
    let mock = mock();
    let mut app = App::new(&mock, ME);
    app.engine.send(Cmd::Find(vec!["ULEO".into()]));
    app.until("the user loads", |app| app.store.user("ULEO").is_some());
    let mut snapshot = serde_json::to_value(app.store.snapshot()).unwrap();
    let user = snapshot["users"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|user| user["id"] == "ULEO")
        .unwrap();
    user["avatar"] = serde_json::Value::Null;
    user["avatar_large"] = serde_json::Value::Null;

    let mut store = Store::default();
    store.restore(ruck_slack::store::Snapshot::rescue(snapshot));
    assert!(store.take_wanted().is_none(), "unseen people do not load");
    assert!(store.user("ULEO").unwrap().avatar.is_none());
    let cmd = store.take_wanted().expect("restored picture is requested");
    drop(app);
    let mut app = App {
        engine: Engine::start(session(&mock, ME), || {}).unwrap(),
        store,
    };
    app.engine.send(cmd);
    app.until("the restored user loads", |app| {
        app.store
            .user("ULEO")
            .and_then(|user| user.avatar.as_ref())
            .is_some()
    });
    assert!(
        app.store.take_wanted().is_none(),
        "the user loads only once"
    );
    let picture = app.store.user("ULEO").unwrap().avatar.clone().unwrap();
    let client = app.engine.client().clone();
    let bytes = wait(
        &app,
        async move { client.download(&picture, 1 << 20).await },
    );
    assert!(bytes.unwrap().starts_with(b"\x89PNG"));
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
        let session = ruck_slack::client::sign_in(&mock.url(), &Mock::cookie(ME))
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
    use ruck_slack::canvas::{Canvas, Change, Kind};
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

/// A load of Activity shows the changes that the user made before it, also slow ones.
#[test]
fn activity_loads_after_its_changes() {
    let mock = mock();
    let app = App::new(&mock, ME);
    let send = |id, method: &str, params: &[(&str, &str)]| {
        let params = params.iter();
        app.engine.send(Cmd::Call {
            id,
            plugin: false,
            method: method.into(),
            params: params.map(|(a, b)| ((*a).into(), (*b).into())).collect(),
        });
    };
    let feed = |id| {
        send(id, "activity.feed", &[("limit", "5")]);
        let end = Instant::now() + LIMIT;
        loop {
            assert!(Instant::now() < end, "no answer to {id}");
            if let Some(Event::Called { id: of, result }) =
                app.engine.wait(Duration::from_millis(50))
                && of == id
            {
                let items = result.unwrap()["items"].as_array().unwrap().clone();
                return items
                    .iter()
                    .map(|item| item["key"].as_str().unwrap().to_owned())
                    .collect::<Vec<_>>();
            }
        }
    };
    let before = feed(1);
    let one = [("type", "at_user"), ("key", &*before[0])];
    send(2, "activity.archive", &one);
    assert!(!feed(3).contains(&before[0]));
    control(
        &app,
        &mock,
        "fail",
        serde_json::json!({"method": "activity.unarchive", "retry_after": 1}),
    );
    send(4, "activity.unarchive", &one);
    assert_eq!(feed(5), before);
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
        comment: ruck_slack::body::parse(&serde_json::Value::Null, "two files"),
        broadcast: false,
        files: vec![file("one.txt"), file("two.txt")],
        extras: Default::default(),
    });
    app.until("the files arrive", |app| {
        app.last(&general).files.len() == 2
    });
}

fn with_text<'a>(app: &'a App, channel: &Id, text: &str) -> Vec<&'a ruck_slack::model::Message> {
    let messages = app.store.timeline(channel).unwrap().messages.iter();
    let all = messages.filter(|message| message.text == text);
    all.map(|message| &**message).collect()
}

#[test]
fn a_message_is_there_once_when_its_answer_gets_lost() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    let lose = serde_json::json!({"lose": "chat.postMessage"});
    control(&app, &mock, "network", lose);
    app.say(&general, "did it arrive?");
    app.until("the message is sent", |app| {
        app.last(&general).delivery == Delivery::Sent && app.last(&general).text == "did it arrive?"
    });
    // The lost answer comes as an error after the socket brought the message.
    let end = Instant::now() + Duration::from_millis(500);
    app.until("the error is here", |_| Instant::now() > end);
    let all = with_text(&app, &general, "did it arrive?");
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].delivery, Delivery::Sent);
}

#[test]
fn messages_without_a_network_wait_for_the_user_in_their_order() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    let offline = |on: bool| serde_json::json!({"offline": on});
    control(&app, &mock, "network", offline(true));
    app.until("the socket closes", |app| !app.store.connected);
    app.say(&general, "one");
    app.say(&general, "two");
    app.until("both fail", |app| {
        let failed = |text| {
            let all = with_text(app, &general, text);
            all.len() == 1 && all[0].delivery == Delivery::Failed
        };
        failed("one") && failed("two")
    });
    control(&app, &mock, "network", offline(false));
    app.until("the socket opens again", |app| app.store.connected);
    let again = app.store.open(&general).expect("old history loads again");
    app.engine.send(again);
    for text in ["one", "two"] {
        let failed = with_text(&app, &general, text)[0].ts;
        let retry = app.store.retry(&general, failed).unwrap();
        app.engine.send(retry);
    }
    app.until("both arrive", |app| {
        let sent = |text| with_text(app, &general, text)[0].delivery == Delivery::Sent;
        sent("one") && sent("two")
    });
    let own = app.store.timeline(&general).unwrap().messages.iter();
    let own: Vec<_> = own.rev().take(2).map(|m| m.text.clone()).collect();
    assert_eq!(own, ["two", "one"]);
}

#[test]
fn names_and_read_marks_survive_a_time_without_a_network() {
    let mock = mock();
    let general = Id::from("C0001GENERAL");
    let mut app = App::new(&mock, ME);
    app.open(&general);
    mock.say(
        &general,
        serde_json::json!({"user": "UADA", "text": "look"}),
    );
    app.until("the message arrives", |app| {
        app.last(&general).text == "look"
    });
    let offline = |on: bool| serde_json::json!({"offline": on});
    control(&app, &mock, "network", offline(true));
    app.until("the socket closes", |app| !app.store.connected);
    assert!(app.store.user("UQUINN").is_none());
    let wanted = app.store.take_wanted().unwrap();
    app.engine.send(wanted);
    let mark = app.store.mark_read(&general).unwrap();
    app.engine.send(mark);
    let end = Instant::now() + Duration::from_secs(1);
    app.until("some time passes", |_| Instant::now() > end);
    assert!(!mock.has_read(ME, &general));
    control(&app, &mock, "network", offline(false));
    app.until("the counts come before the mark is heard", |app| {
        app.store.connected
    });
    app.until("the name comes", |app| app.store.user("UQUINN").is_some());
    app.until("Slack hears what was read", |_| mock.has_read(ME, &general));
    assert!(!app.store.channel(&general).unwrap().has_unreads);
}

#[test]
fn a_download_goes_on_where_it_broke() {
    let mock = mock();
    let app = App::new(&mock, ME);
    let client = app.engine.client().clone();
    let url = format!("{}/public/scene/lake.png", mock.url());
    let load = |url: &str| {
        let (client, url) = (client.clone(), url.to_owned());
        wait(&app, async move { client.download(&url, 10 << 20).await })
    };
    let whole = load(&url).unwrap();
    control(
        &app,
        &mock,
        "network",
        serde_json::json!({"cut": 1000, "times": 2}),
    );
    assert!(load(&url).unwrap() == whole);
    control(
        &app,
        &mock,
        "network",
        serde_json::json!({"cut": 0, "times": 9}),
    );
    assert!(load(&url).is_err());
}

#[test]
fn the_app_hears_that_slack_ended_the_session() {
    let mock = mock();
    let app = App::new(&mock, ME);
    let refuse = |method: &str, times: u64| {
        let fault = serde_json::json!({"method": method, "error": "invalid_auth", "times": times});
        control(&app, &mock, "fail", fault);
    };
    let ended = |limit: Duration| {
        let end = Instant::now() + limit;
        std::iter::from_fn(|| (Instant::now() < end).then(|| app.engine.wait(end - Instant::now())))
            .flatten()
            .any(|event| matches!(event, Event::SignedOut(_)))
    };
    // One method can refuse a token that is good.
    refuse("drafts.list", 1);
    app.engine.send(Cmd::Drafts);
    assert!(!ended(Duration::from_secs(1)));
    refuse("drafts.list", 1);
    refuse("auth.test", 9);
    app.engine.send(Cmd::Drafts);
    assert!(ended(LIMIT + Duration::from_secs(5)));
}

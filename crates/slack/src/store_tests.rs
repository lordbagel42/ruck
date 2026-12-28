use serde_json::{Value, json};

use super::*;
use crate::engine::{NotifyPrefs, live_event};
use crate::model::{Count, ThreadsState};

fn message(ts: &str, user: &str, text: &str) -> Value {
    json!({"type": "message", "channel": "C1", "ts": ts, "user": user, "text": text})
}

fn page(messages: &[Value]) -> Vec<Arc<Message>> {
    Message::list_from_json(&Value::Array(messages.to_vec()))
}

fn history(messages: &[Value], has_more: bool) -> Event {
    Event::History {
        channel: "C1".into(),
        messages: page(messages),
        has_more,
        before: None,
        after: None,
        around: None,
    }
}

fn store() -> Store {
    let mut store = Store::default();
    let channel = |id: &str, name: &str| {
        Channel::from_json(&json!({"id": id, "name": name, "is_member": true})).unwrap()
    };
    let mut boot = Boot {
        me: "UME".into(),
        channels: vec![channel("C1", "general"), channel("C2", "random")],
        ..Boot::default()
    };
    boot.channels.extend(Channel::from_json(
        &json!({"id": "D1", "is_im": true, "user": "U2"}),
    ));
    store.apply(Event::Boot(Box::new(boot)), Instant::now());
    store
}

fn live(store: &mut Store, event: &Value) {
    store.apply(live_event(event).expect("a known event"), Instant::now());
}

fn say(text: &str) -> Outgoing {
    Outgoing {
        channel: "C1".into(),
        text: text.into(),
        ..Outgoing::default()
    }
}

fn texts(store: &Store) -> Vec<&str> {
    let timeline = store.timeline("C1").unwrap();
    timeline.messages.iter().map(|m| m.text.as_str()).collect()
}

#[test]
fn a_reply_preserves_known_files_only_for_matching_placeholders() {
    let mut store = store();
    store.open(&"C1".into());
    let mut root = message("1.000001", "U2", "Pictures");
    root["files"] = json!([{"id":"F1","name":"one.png"},{"id":"F2","name":"two.png"},{"id":"F3","name":"three.png"}]);
    store.apply(history(&[root.clone()], false), Instant::now());
    root["reply_count"] = json!(1);
    root["files"] = json!([{"id":"F2","file_access":"check_file_info"},{"id":"F1","file_access":"access_denied"}]);
    live(
        &mut store,
        &json!({"type":"message","subtype":"message_changed","channel":"C1","message":root}),
    );
    let files = &store.timeline("C1").unwrap().messages[0].files;
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].name, "two.png");
    assert_eq!(files[1].file_access, "access_denied");
}

#[test]
fn a_sent_message_is_never_shown_twice() {
    // Slack's reply and its live event can arrive in either order.
    for live_first in [true, false] {
        let mut store = store();
        store.open(&"C1".into());
        store.apply(
            history(&[message("1.0", "U2", "hi")], false),
            Instant::now(),
        );
        let Cmd::Send(out) = store.send(Outgoing {
            channel: "C1".into(),
            thread: None,
            text: "yo".into(),
            body: None,
            broadcast: false,
            client_msg_id: String::new(),
            ..Outgoing::default()
        }) else {
            panic!("not a send")
        };
        assert_eq!(texts(&store), ["hi", "yo"]);
        let mut sent = message("9999999999.5", "UME", "yo");
        sent["client_msg_id"] = json!(out.client_msg_id);
        let answer = Event::Sent {
            channel: "C1".into(),
            thread: None,
            client_msg_id: out.client_msg_id,
            result: Ok(Arc::new(Message::from_json(&sent).unwrap())),
        };
        if live_first {
            live(&mut store, &sent);
            store.apply(answer, Instant::now());
        } else {
            store.apply(answer, Instant::now());
            live(&mut store, &sent);
        }
        assert_eq!(texts(&store), ["hi", "yo"], "live first: {live_first}");
        assert_eq!(
            store.timeline("C1").unwrap().messages[1].delivery,
            Delivery::Sent
        );
    }
}

/// A page is what Slack had when it answered, so it may lack what the window already shows.
#[test]
fn a_late_page_keeps_what_came_after_the_request() {
    for has_more in [true, false] {
        let mut store = store();
        store.open(&"C1".into());
        let old = [message("1.0", "U2", "one"), message("2.0", "U2", "two")];
        store.apply(history(&old, has_more), Instant::now());
        store.apply(Event::Connected { first: false }, Instant::now());
        assert!(
            store.open(&"C1".into()).is_some(),
            "asks for what it missed"
        );
        let Cmd::Send(out) = store.send(say("mine")) else {
            panic!("not a send")
        };
        let mut mine = message("3.0", "UME", "mine");
        mine["client_msg_id"] = json!(out.client_msg_id);
        live(&mut store, &mine);
        live(&mut store, &message("4.0", "U2", "gone soon"));
        live(&mut store, &message("5.0", "U2", "theirs"));
        let gone = json!({
            "type": "message", "subtype": "message_deleted", "channel": "C1", "deleted_ts": "4.0",
        });
        live(&mut store, &gone);
        // Slack answered before all that. Somebody deleted "two" while there was no connection.
        store.apply(history(&old[..1], has_more), Instant::now());
        assert_eq!(texts(&store), ["one", "mine", "theirs"]);
        // The next page is right again about everything.
        store.apply(Event::Connected { first: false }, Instant::now());
        store.open(&"C1".into());
        store.apply(
            history(&[message("5.0", "U2", "theirs")], false),
            Instant::now(),
        );
        assert_eq!(texts(&store), ["theirs"]);
    }
}

#[test]
fn a_message_sent_from_old_messages_shows_at_the_end() {
    // The page with the newest messages may come before Slack takes the message, or after.
    for page_first in [true, false] {
        let mut store = store();
        store.open(&"C1".into());
        store.apply(
            history(&[message("9.0", "U2", "new")], true),
            Instant::now(),
        );
        store.open_at(&"C1".into(), Ts::parse("1.0").unwrap());
        store.apply(
            Event::History {
                channel: "C1".into(),
                messages: page(&[message("1.0", "U2", "old")]),
                has_more: false,
                before: None,
                after: None,
                around: Ts::parse("1.0"),
            },
            Instant::now(),
        );
        let Cmd::Send(out) = store.send(say("mine")) else {
            panic!("not a send")
        };
        assert_eq!(texts(&store), ["old"], "there is a gap between the two");
        assert!(store.timeline("C1").unwrap().own.is_some());
        assert!(
            store.open(&"C1".into()).is_some(),
            "asks for the newest page"
        );
        let mut mine = message("10.0", "UME", "mine");
        mine["client_msg_id"] = json!(out.client_msg_id);
        let sent = Event::Sent {
            channel: "C1".into(),
            thread: None,
            client_msg_id: out.client_msg_id,
            result: Ok(page(&[mine]).remove(0)),
        };
        let newest = history(&[message("9.0", "U2", "new")], true);
        let events = if page_first {
            [newest, sent]
        } else {
            [sent, newest]
        };
        for event in events {
            store.apply(event, Instant::now());
        }
        assert_eq!(texts(&store), ["new", "mine"]);
        let timeline = store.timeline("C1").unwrap();
        assert!(timeline.own.is_some(), "a view can still go there");
        assert!(
            timeline
                .messages
                .iter()
                .all(|m| m.delivery == Delivery::Sent)
        );
    }
}

#[test]
fn a_failed_message_can_be_sent_again() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(history(&[], false), Instant::now());
    let send = Outgoing {
        channel: "C1".into(),
        thread: None,
        text: "yo".into(),
        body: None,
        broadcast: false,
        client_msg_id: "id-1".into(),
        ..Outgoing::default()
    };
    store.send(send);
    store.apply(
        Event::Sent {
            channel: "C1".into(),
            thread: None,
            client_msg_id: "id-1".into(),
            result: Err(Error::Slack("fatal_error".into())),
        },
        Instant::now(),
    );
    let failed = store.timeline("C1").unwrap().messages[0].clone();
    assert_eq!(failed.delivery, Delivery::Failed);
    assert!(matches!(
        store.retry(&"C1".into(), failed.ts),
        Some(Cmd::Send(out)) if out.client_msg_id == "id-1"
    ));
    assert_eq!(texts(&store), ["yo"]);
}

#[test]
fn counts_that_are_late_keep_newer_mentions() {
    let count = |latest: &str, mentions: u32| {
        Event::Counts(vec![crate::model::Count {
            id: "C1".into(),
            last_read: Ts::parse("1.0").unwrap(),
            latest: Ts::parse(latest).unwrap(),
            mention_count: mentions,
            has_unreads: mentions > 0,
        }])
    };
    let mut store = store();
    let mentions = |store: &Store| store.channel("C1").unwrap().mentions;
    for (latest, counted, all) in [("3.0", 2, 3), ("4.0", 3, 3)] {
        store.apply(Event::Connected { first: true }, Instant::now());
        live(&mut store, &message("4.0", "U2", "<@UME> look"));
        store.apply(count(latest, counted), Instant::now());
        assert_eq!(mentions(&store), all);
    }
    // The counts have the first of two new messages.
    store.apply(Event::Connected { first: false }, Instant::now());
    live(&mut store, &message("5.0", "U2", "<@UME> look"));
    live(&mut store, &message("6.0", "U2", "<@UME> look"));
    store.apply(count("5.0", 4), Instant::now());
    assert_eq!(mentions(&store), 5);
    // The counts have a message that the socket brings only later.
    store.apply(Event::Connected { first: false }, Instant::now());
    store.apply(count("7.0", 6), Instant::now());
    live(&mut store, &message("7.0", "U2", "<@UME> look"));
    assert_eq!(mentions(&store), 6);
    live(&mut store, &message("8.0", "U2", "<@UME> look"));
    assert_eq!(mentions(&store), 7);
    // The list of channels can come between the socket and its counts.
    store.apply(Event::Connected { first: true }, Instant::now());
    let general = json!({"id": "C1", "name": "general", "is_member": true});
    let boot = Boot {
        me: "UME".into(),
        channels: vec![Channel::from_json(&general).unwrap()],
        ..Boot::default()
    };
    store.apply(Event::Boot(Box::new(boot)), Instant::now());
    live(&mut store, &message("9.0", "U2", "<@UME> look"));
    store.apply(count("8.0", 7), Instant::now());
    assert_eq!(mentions(&store), 8);
    // Without a message since the socket opened, Slack is right.
    store.apply(Event::Connected { first: false }, Instant::now());
    store.apply(count("3.0", 0), Instant::now());
    assert_eq!(mentions(&store), 0);
}

#[test]
fn a_late_report_of_a_setting_keeps_the_newest_choice() {
    let mut store = store();
    let channel = Id::from("C1");
    let pref = |value: &str| Event::Pref("time24".into(), value.into());
    let notify = |muted: bool, desktop: &str| {
        let mut prefs = NotifyPrefs::default();
        prefs.muted.extend(muted.then(|| Id::from("C1")));
        let one = json!({"desktop": desktop}).as_object().cloned();
        prefs.channels.insert("C1".into(), one.unwrap());
        Event::NotifyPrefs(prefs)
    };
    let now = Instant::now();

    for value in [true, false, true] {
        store.set_pref("time24", value);
    }
    for report in ["true", "false", "true"] {
        store.apply(pref(report), now);
        assert!(store.pref_on("time24", false), "after {report}");
    }
    // Another client of the user changes it.
    store.apply(pref("false"), now);
    assert!(!store.pref_on("time24", false));

    store.set_channel_pref(&channel, "desktop", "nothing");
    store.set_muted(&channel, true);
    store.apply(notify(false, "nothing"), now);
    assert!(store.is_muted("C1"));
    store.apply(notify(true, "nothing"), now);
    store.apply(notify(false, "everything"), now);
    assert!(!store.is_muted("C1"));
    assert_eq!(store.channel_pref("C1", "desktop"), "everything");

    // Slack never reports this one, so what it says later is right.
    store.set_pref("time24", true);
    store.apply(pref("false"), now + Duration::from_secs(60));
    assert!(!store.pref_on("time24", false));
}

#[test]
fn a_late_report_of_the_sections_keeps_what_the_user_moved() {
    let mut store = store();
    let (one, two) = (Id::from("C1"), Id::from("C2"));
    let report = |channels: &[&str]| {
        Event::Sections(vec![Section {
            id: "making".into(),
            kind: "standard".into(),
            channels: channels.iter().map(|id| Id::from(*id)).collect(),
            ..Section::default()
        }])
    };
    let now = Instant::now();
    store.apply(report(&[]), now);
    for channel in [&one, &two] {
        store.set_section(channel, Some("making".into()));
    }
    // This report says nothing about sections.
    store.apply(Event::NotifyPrefs(NotifyPrefs::default()), now);
    // Slack takes the moves one after the other, in any order.
    for channels in [&[][..], &["C2"], &["C2", "C1"]] {
        store.apply(report(channels), now);
        let held = [&one, &two].map(|id| store.section_id(id));
        assert_eq!(held, [Some("making"); 2], "after {channels:?}");
    }
    // Another client of the user takes one out.
    store.apply(report(&["C2"]), now);
    assert_eq!(store.section_id(&one), None);

    // Slack refuses this one.
    store.set_section(&two, None);
    store.apply(Event::Unmoved(two.clone()), now);
    store.apply(report(&["C2"]), now);
    assert_eq!(store.section_id(&two), Some("making"));
}

#[test]
fn unread_state_follows_messages_and_marks() {
    let mut store = store();
    live(&mut store, &message("5.0", "U2", "hello"));
    let general = store.channel("C1").unwrap();
    assert!(general.has_unreads && general.mentions == 0);
    live(&mut store, &message("6.0", "U2", "hey <@UME>"));
    assert_eq!(store.channel("C1").unwrap().mentions, 1);
    let mut direct = message("7.0", "U2", "psst");
    direct["channel"] = json!("D1");
    live(&mut store, &direct);
    assert_eq!(store.channel("D1").unwrap().mentions, 1);
    assert_eq!(store.total_mentions(), 2);

    store.open(&"C1".into());
    store.apply(
        history(
            &[message("5.0", "U2", "a"), message("6.0", "U2", "b")],
            false,
        ),
        Instant::now(),
    );
    assert!(matches!(store.mark_read(&"C1".into()), Some(Cmd::Mark { ts, .. }) if ts.secs() == 6));
    assert!(!store.is_unread(store.channel("C1").unwrap()));
    assert!(store.mark_read(&"C1".into()).is_none(), "already read");
}

#[test]
fn replies_stay_out_of_the_channel_unless_broadcast() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(
        history(&[message("1.0", "U2", "root")], false),
        Instant::now(),
    );
    store.open_thread(&"C1".into(), Ts::parse("1.0").unwrap());
    let mut reply = message("2.0", "U2", "reply");
    reply["thread_ts"] = json!("1.0");
    live(&mut store, &reply);
    let mut broadcast = message("3.0", "U2", "both");
    broadcast["thread_ts"] = json!("1.0");
    broadcast["subtype"] = json!("thread_broadcast");
    live(&mut store, &broadcast);
    assert_eq!(texts(&store), ["root", "both"]);
    let thread = store
        .thread(&"C1".into(), Ts::parse("1.0").unwrap())
        .unwrap();
    assert_eq!(thread.messages.len(), 3);
}

#[test]
fn a_gap_after_reconnect_drops_old_messages() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(
        history(
            &[message("1.0", "U2", "a"), message("2.0", "U2", "b")],
            true,
        ),
        Instant::now(),
    );
    store.apply(Event::Connected { first: false }, Instant::now());
    assert!(matches!(
        store.open(&"C1".into()),
        Some(Cmd::History { before: None, .. })
    ));
    // The page overlaps, so the older message stays.
    store.apply(
        history(
            &[message("2.0", "U2", "b"), message("3.0", "U2", "c")],
            true,
        ),
        Instant::now(),
    );
    assert_eq!(texts(&store), ["a", "b", "c"]);
    // This page does not, so a hole would follow `c`.
    store.apply(history(&[message("9.0", "U2", "z")], true), Instant::now());
    assert_eq!(texts(&store), ["z"]);
}

#[test]
fn older_pages_go_in_front() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(history(&[message("5.0", "U2", "e")], true), Instant::now());
    assert!(matches!(
        store.load_older(&"C1".into()),
        Some(Cmd::History {
            before: Some(_),
            ..
        })
    ));
    assert!(store.load_older(&"C1".into()).is_none(), "one at a time");
    store.apply(
        Event::History {
            channel: "C1".into(),
            messages: page(&[message("3.0", "U2", "c"), message("4.0", "U2", "d")]),
            has_more: false,
            before: Ts::parse("5.0"),
            after: None,
            around: None,
        },
        Instant::now(),
    );
    assert_eq!(texts(&store), ["c", "d", "e"]);
    assert!(store.load_older(&"C1".into()).is_none(), "no more pages");
}

#[test]
fn reactions_ignore_repeats() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(history(&[message("1.0", "U2", "a")], false), Instant::now());
    let ts = Ts::parse("1.0").unwrap();
    store.toggle_reaction(&"C1".into(), ts, "wave");
    let mut event = json!({"type": "reaction_added", "user": "UME", "reaction": "wave", "item": {"channel": "C1", "ts": "1.0"}});
    live(&mut store, &event);
    assert_eq!(
        store.message(&"C1".into(), ts).unwrap().reactions[0].count,
        1
    );
    event["type"] = json!("reaction_removed");
    live(&mut store, &event);
    assert!(
        store
            .message(&"C1".into(), ts)
            .unwrap()
            .reactions
            .is_empty()
    );
}

#[test]
fn a_change_raises_the_revision() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(history(&[message("1.0", "U2", "a")], false), Instant::now());
    let ts = Ts::parse("1.0").unwrap();
    let before = store.message(&"C1".into(), ts).unwrap().revision;
    live(
        &mut store,
        &json!({"type": "message", "subtype": "message_changed", "channel": "C1", "message": message("1.0", "U2", "b")}),
    );
    let after = store.message(&"C1".into(), ts).unwrap();
    assert_eq!(after.text, "b");
    assert!(after.revision > before);
}

#[test]
fn views_ask_for_each_missing_user_once() {
    let mut store = store();
    assert!(store.user("U9").is_none() && store.user("U9").is_none());
    assert!(matches!(store.take_wanted(), Some(Cmd::Find(ids)) if ids.len() == 1));
    assert!(store.user("U9").is_none());
    assert!(store.take_wanted().is_none());
}

#[test]
fn a_snapshot_restores_what_was_open() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(
        history(&[message("1.0", "U2", "*a*")], false),
        Instant::now(),
    );
    let json = serde_json::to_vec(&store.snapshot()).unwrap();
    let mut fresh = Store::default();
    fresh.restore(serde_json::from_slice(&json).unwrap());
    assert_eq!(texts(&fresh), ["*a*"]);
    assert_eq!(fresh.sidebar(), store.sidebar());
    assert!(
        fresh.open(&"C1".into()).is_some(),
        "restored history is stale"
    );
}

#[test]
fn a_copy_of_another_build_gives_what_still_fits() {
    let mut store = store();
    for (channel, text) in [("C1", "kept"), ("C2", "odd")] {
        store.open(&channel.into());
        let mut page = history(&[message("1.0", "U2", text)], false);
        if let Event::History { channel: of, .. } = &mut page {
            *of = channel.into();
        }
        store.apply(page, Instant::now());
    }
    store.send(say("never sent"));
    let mut json = serde_json::to_value(store.snapshot()).unwrap();
    let mut pages = json["messages"].as_array_mut().unwrap().iter_mut();
    let odd = pages.find(|page| page[0] == "C2").unwrap();
    odd[1][0]["text"] = json!({"a shape": "of the past"});
    // A field that is new since then.
    let first = json["channels"][0].as_object_mut().unwrap();
    assert!(first.remove("topic").is_some());
    assert!(serde_json::from_value::<Snapshot>(json.clone()).is_err());

    let mut fresh = Store::default();
    fresh.restore(Snapshot::rescue(json));
    assert_eq!(texts(&fresh), ["kept", "never sent"]);
    assert_eq!(fresh.sidebar(), store.sidebar());
    assert_eq!(fresh.users().count(), store.users().count());
    assert!(fresh.timeline("C2").is_none(), "it loads again");
}

#[test]
fn what_slack_never_got_stays_for_the_next_start() {
    let mut store = store();
    store.open(&"C1".into());
    store.apply(
        history(
            &[message("5.0", "U2", "a"), message("6.0", "U2", "b")],
            true,
        ),
        Instant::now(),
    );
    store.send(say("in the channel"));
    let root = Ts::parse("5.0").unwrap();
    let mut reply = say("in a thread");
    reply.thread = Some(root);
    store.send(reply);
    // This channel was never open.
    let mut elsewhere = say("elsewhere");
    elsewhere.channel = "C2".into();
    store.send(elsewhere);
    let json = serde_json::to_vec(&store.snapshot()).unwrap();
    let mut fresh = Store::default();
    fresh.restore(serde_json::from_slice(&json).unwrap());
    let failed = |messages: &[Arc<Message>], text: &str| {
        let mut all = messages.iter();
        all.any(|m| m.text == text && m.delivery == Delivery::Failed)
    };
    assert_eq!(texts(&fresh), ["a", "b", "in the channel"]);
    assert!(failed(
        &fresh.timeline("C1").unwrap().messages,
        "in the channel"
    ));
    assert!(failed(&fresh.timeline("C2").unwrap().messages, "elsewhere"));
    let thread = &fresh.thread(&"C1".into(), root).unwrap().messages;
    assert!(failed(thread, "in a thread"));

    // Newer messages came, and Slack has the first one after all.
    let id = fresh.timeline("C1").unwrap().messages[2]
        .client_msg_id
        .clone();
    let mut arrived = message("7.0", "U1", "in the channel");
    arrived["client_msg_id"] = json!(id);
    fresh.apply(history(&[arrived], true), Instant::now());
    assert_eq!(texts(&fresh), ["in the channel"]);
}

#[test]
fn a_page_that_fails_loads_again_only_when_asked() {
    let mut store = store();
    let channel: Id = "C1".into();
    store.open(&channel);
    store.apply(history(&[message("5.0", "U2", "b")], true), Instant::now());
    assert!(store.load_older(&channel).is_some());
    let error = Error::Network("gone".into());
    let failed = Event::HistoryFailed {
        channel: channel.clone(),
        error,
    };
    store.apply(failed, Instant::now());
    assert!(store.load_older(&channel).is_none());
    store.forgive_page(&channel, None);
    assert!(matches!(
        store.load_older(&channel),
        Some(Cmd::History { before: Some(at), .. }) if at == Ts::parse("5.0").unwrap()
    ));

    // The network came back, and only then the page of before gives up.
    let failed = || Event::HistoryFailed {
        channel: channel.clone(),
        error: Error::Network("gone".into()),
    };
    store.apply(Event::Connected { first: false }, Instant::now());
    store.apply(failed(), Instant::now());
    assert!(store.load_older(&channel).is_some(), "it loads by itself");
    store.apply(failed(), Instant::now());
    assert!(store.load_older(&channel).is_none(), "but not for ever");
}

#[test]
fn sidebar_places_each_channel_once() {
    let mut store = store();
    store.sections = vec![Section {
        id: "S1".into(),
        kind: "standard".into(),
        name: "Work".into(),
        channels: vec!["C2".into(), "C404".into()],
        ..Section::default()
    }];
    let names: Vec<_> = store
        .sidebar()
        .into_iter()
        .map(|section| (section.name, section.channels.len()))
        .collect();
    assert_eq!(
        names,
        [
            ("Apps".into(), 0),
            ("Work".into(), 1),
            ("Channels".into(), 1),
            ("Direct messages".into(), 1)
        ]
    );
}

#[test]
fn only_what_moves_a_channel_sorts_the_sidebar() {
    let mut store = store();
    let mut change = |edit: fn(&mut Channel)| {
        let mut channel = store.channel("C1").unwrap().clone();
        edit(&mut channel);
        let before = (store.order_version, store.channels_version());
        store.apply(Event::Channel(Box::new(channel)), Instant::now());
        (
            store.order_version > before.0,
            store.channels_version() > before.1,
        )
    };
    assert_eq!(change(|c| c.topic = "New".into()), (false, true));
    assert_eq!(change(|c| c.name = "zebra".into()), (true, true));
    assert_eq!(change(|c| c.is_archived = true), (true, true));
}

#[test]
fn natural_order() {
    let mut names = [
        "team-10", "élan", "Team-2", "apple", "team-1b", "ècole", "team-1",
    ];
    names.sort_by(|a, b| natural(a, b));
    let sorted = [
        "apple", "team-1", "team-1b", "Team-2", "team-10", "ècole", "élan",
    ];
    assert_eq!(names, sorted);
}

#[test]
fn people_are_found_by_a_part_of_a_name() {
    let mut store = store();
    let user = |id: &str, display: &str, real: &str, handle: &str| User {
        id: id.into(),
        display_name: display.into(),
        real_name: real.into(),
        handle: handle.into(),
        ..User::default()
    };
    let users = vec![
        user("U1", "Samantha", "Samantha Ray", "sray"),
        user("U2", "Sam", "Sam Ortiz", "sam"),
        user("U3", "Ray (she/her)", "Rachel Sampson", "rachel"),
        user("U4", "Rosamund", "Rosamund Pike", "ros"),
        User {
            deleted: true,
            ..user("U5", "Sam Gone", "Sam Gone", "gone")
        },
    ];
    store.apply(Event::Users(users), Instant::now());
    let near = [("U1".into(), 1)].into_iter().collect();
    let find = |query: &str| {
        let ids = store.find_users(query, 10, &near);
        ids.iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    // The start of a word comes before a part inside one.
    assert_eq!(find("SAM"), ["U2", "U1", "U3", "U4"]);
    assert_eq!(find("ray"), ["U3", "U1"]);
    assert_eq!(find("sam o"), ["U2"]);
    assert_eq!(find("mund"), ["U4"]);
    assert_eq!(find("gone"), Vec::<String>::new());
}

#[test]
fn a_hidden_person_goes_quiet_until_the_user_wants_them_back() {
    let mut store = store();
    let _ = store.set_pref("hidden_users", "U3");
    let cmds = store.set_hidden(&"U2".into(), true);
    assert!(store.is_hidden("U2") && store.is_hidden("U3"));
    assert!(store.is_muted("D1"));
    let saved = |cmds: &[Cmd], wanted: &str| {
        let mut prefs = cmds.iter();
        prefs.any(|cmd| matches!(cmd, Cmd::Pref { name: "hidden_users", value } if value == wanted))
    };
    assert!(saved(&cmds, "U3,U2"), "{cmds:?}");
    let cmds = store.set_hidden(&"U2".into(), false);
    assert!(saved(&cmds, "U3"), "{cmds:?}");
    assert!(!store.is_hidden("U2") && !store.is_muted("D1"));
}

/// Slack often names only what changed, and the rest must stay.
#[test]
fn a_part_of_an_answer_keeps_the_rest() {
    let mut store = store();
    let whole = json!({"id": "C1", "name": "general", "is_member": true, "is_private": true,
        "topic": {"value": "Be kind"}, "creator": "U2", "created": 5, "is_archived": false,
        "is_ext_shared": true, "properties": {"canvas": {"file_id": "F1"}}});
    let apply = |store: &mut Store, value: &Value| {
        let channel = Channel::from_json(value).unwrap();
        store.apply(Event::Channel(Box::new(channel)), Instant::now());
    };
    apply(&mut store, &whole);
    let known = store.channel("C1").unwrap().clone();
    apply(&mut store, &json!({"id": "C1"}));
    assert_eq!(*store.channel("C1").unwrap(), known);
    apply(
        &mut store,
        &json!({"id": "C1", "topic": {"value": ""}, "is_private": false}),
    );
    let channel = store.channel("C1").unwrap();
    assert_eq!(
        (channel.topic.as_str(), channel.kind),
        ("", ChannelKind::Public)
    );
    assert_eq!(channel.name, "general");

    // News of the socket.
    live(
        &mut store,
        &json!({"type": "channel_rename", "channel": {"id": "C1", "name": "all"}}),
    );
    live(
        &mut store,
        &json!({"type": "channel_archive", "channel": "C1", "user": "U2"}),
    );
    let channel = store.channel("C1").unwrap();
    assert_eq!((channel.name.as_str(), channel.is_archived), ("all", true));
    assert!(channel.is_member);
    live(
        &mut store,
        &json!({"type": "channel_unarchive", "channel": "C1", "user": "U2"}),
    );
    assert!(!store.channel("C1").unwrap().is_archived);
    live(&mut store, &json!({"type": "im_close", "channel": "D1"}));
    assert!(!store.channel("D1").unwrap().is_open);
    live(
        &mut store,
        &json!({"type": "im_open", "channel": "D1", "user": "U2"}),
    );
    assert!(store.channel("D1").unwrap().is_open);

    // The list of channels comes again, but the sections and the counts fail.
    let boot = |sections, counts, threads| {
        let boot = Boot {
            me: "UME".into(),
            channels: vec![Channel::from_json(&json!({"id": "C1", "is_member": true})).unwrap()],
            sections,
            counts,
            threads,
            ..Boot::default()
        };
        Event::BootAgain(Box::new(boot))
    };
    let section = Section {
        id: "S1".into(),
        ..Section::default()
    };
    let count = Count {
        id: "C1".into(),
        latest: Ts::parse("9.0").unwrap(),
        last_read: Ts::parse("8.0").unwrap(),
        mention_count: 3,
        has_unreads: true,
    };
    let threads = ThreadsState {
        unread: true,
        mentions: 2,
        by_channel: None,
    };
    let full = boot(Some(vec![section]), Some(vec![count]), Some(threads));
    store.apply(full, Instant::now());
    store.apply(boot(None, None, None), Instant::now());
    assert_eq!((store.sections.len(), store.thread_mentions), (1, 2));
    let channel = store.channel("C1").unwrap();
    assert_eq!((channel.mentions, channel.name.as_str()), (3, "all"));
    // Without counts, a mark in the middle leaves the mentions and one at the end clears them.
    live(
        &mut store,
        &json!({"type": "channel_marked", "channel": "C1", "ts": "8.5"}),
    );
    assert_eq!(store.channel("C1").unwrap().mentions, 3);
    live(
        &mut store,
        &json!({"type": "channel_marked", "channel": "C1", "ts": "9.0"}),
    );
    let channel = store.channel("C1").unwrap();
    assert_eq!((channel.mentions, channel.has_unreads), (0, false));
}

#[test]
fn an_open_direct_message_appears_without_a_channel_object() {
    let mut store = store();
    // Slack opens a direct message with `im_open` alone when no channel
    // object has ever reached the client.
    live(
        &mut store,
        &json!({"type": "im_open", "channel": "D9", "user": "U3"}),
    );
    let channel = store.channel("D9").expect("the direct message");
    assert!(channel.is_dm());
    assert_eq!(channel.user.as_deref(), Some("U3".into()));
    assert!(channel.is_open && channel.is_member);
}

#[test]
fn a_changed_message_keeps_what_the_news_leaves_out() {
    let mut store = store();
    let mut first = message("5.0", "U2", "hello");
    first["reactions"] = json!([{"name": "wave", "count": 1, "users": ["U2"]}]);
    first["pinned_to"] = json!(["C1"]);
    first["edited"] = json!({"user": "U2", "ts": "5.1"});
    first["attachments"] = json!([{"text": "a preview"}]);
    store.apply(
        Event::History {
            channel: "C1".into(),
            messages: page(&[first]),
            has_more: false,
            before: None,
            after: None,
            around: None,
        },
        Instant::now(),
    );
    let news = json!({"type": "message", "subtype": "message_changed", "channel": "C1", "message": message("5.0", "U2", "hello")});
    live(&mut store, &news);
    let shown = &store.timeline("C1").unwrap().messages[0];
    assert_eq!((shown.reactions.len(), shown.attachments.len()), (1, 0));
    assert!(shown.pinned_by.is_some() && shown.edited.is_some());
}

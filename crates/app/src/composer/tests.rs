//! What the text field holds must reach Slack as it looks, and come back for editing.

use ruck_slack::body::{self, mrkdwn, to_mrkdwn};
use ruck_slack::engine::Source;
use ruck_slack::model::Delivery;
use rune::{Block as Line, Key, Mark, MarkRange, TextEdit};

use super::draft::{fill, read};
use crate::launch::Launch;
use crate::state::State;
use crate::testing::Window;

fn written(text: &str, marks: Vec<MarkRange>, lines: Vec<Line>) -> String {
    to_mrkdwn(&read(&TextEdit::from_parts(text, marks, lines)))
}

#[test]
fn text_is_escaped_once() {
    let plain = |text: &str| written(text, vec![], vec![]);
    assert_eq!(plain("a < b && c > d"), "a &lt; b &amp;&amp; c &gt; d");
    assert_eq!(plain("&lt;"), "&amp;lt;");
    assert_eq!(plain("<!channel> <@U1>"), "&lt;!channel&gt; &lt;@U1&gt;");
    assert_eq!(plain("  \n\n indent\nb \n \n"), " indent\nb");
}

#[test]
fn marks_and_pills_become_mrkdwn() {
    let marks = vec![
        MarkRange::new(0..4, Mark::Pill("@U1".into())),
        MarkRange::new(5..9, Mark::Bold),
        MarkRange::new(10..14, Mark::Link("https://a.b/?x=1&y=2".into())),
        MarkRange::new(15..18, Mark::Pill("#C1".into())),
        MarkRange::new(19..24, Mark::Pill("!here".into())),
    ];
    assert_eq!(
        written("@Ada bold link #ab @here", marks, vec![Line::Paragraph]),
        "<@U1> *bold* <https://a.b/?x=1&amp;y=2|link> <#C1> <!here>"
    );
}

#[test]
fn lines_become_blocks() {
    let lines = vec![
        Line::Paragraph,
        Line::Code,
        Line::Code,
        Line::Quote,
        Line::Quote,
        Line::Numbered(0),
        Line::Numbered(0),
    ];
    let content = read(&TextEdit::from_parts(
        "a\n*x*\n<b>\nq\nr\none\ntwo",
        vec![],
        lines,
    ));
    assert_eq!(
        to_mrkdwn(&content),
        "a\n```*x*\n&lt;b&gt;```\n&gt; q\n&gt; r\n1. one\n2. two"
    );
}

/// A message that the user opens for editing and saves without a change must not change.
#[test]
fn editing_keeps_the_content() {
    let s = State::new(Launch::default());
    for text in [
        "plain *bold* _it_ ~no~ `code`",
        "a\n\nb",
        "```\nlet a = 1;\n\nb\n```",
        "> quote\nafter",
        "<https://a.b|label> and <https://c.d>",
        "<@U1> <#C1> <!channel> :tada: :wave::skin-tone-3:",
        "1 &lt; 2 &amp;&amp; 3",
    ] {
        let content = mrkdwn(text);
        let edit = fill(&s, &content);
        assert_eq!(to_mrkdwn(&read(&edit)), to_mrkdwn(&content), "{text}");
    }
    let nested = vec![
        body::Block::List {
            ordered: true,
            indent: 0,
            start: 1,
            items: vec![vec![text("a")], vec![text("b\nc")]],
        },
        body::Block::List {
            ordered: false,
            indent: 1,
            start: 1,
            items: vec![vec![text("d")]],
        },
        body::Block::List {
            ordered: true,
            indent: 0,
            start: 3,
            items: vec![vec![text("e")]],
        },
    ];
    assert_eq!(read(&fill(&s, &nested)), nested);
    let mention = body::Inline::User("U1".into(), body::Style::default());
    let heading = vec![
        body::Block::Heading {
            level: 2,
            items: vec![text("For "), mention],
        },
        body::Block::Text(vec![text("b")]),
    ];
    assert_eq!(read(&fill(&s, &heading)), heading);
}

fn text(text: &str) -> body::Inline {
    body::Inline::Text(text.to_owned(), body::Style::default())
}

// ---- the whole box ----

const CTRL: rune::Mods = rune::Mods {
    cmd: true,
    ..rune::Mods::NONE
};

fn window() -> Window {
    let mut window = Window::new();
    // Names and messages come in any order.
    window.until("people have names", |s| {
        !s.store()
            .find_users("ada", 1, &Default::default())
            .is_empty()
    });
    window.until("the page has messages", |s| {
        let channel = s.shared.open.borrow().channel.clone();
        let store = s.store();
        let timeline = channel.and_then(|channel| store.timeline(&channel));
        timeline.is_some_and(|timeline| !timeline.messages.is_empty())
    });
    window.click("composer");
    window
}

/// The newest message of the open conversation, as Slack has it.
fn newest(s: &State) -> (String, Delivery) {
    let channel = s.shared.open.borrow().channel.clone().unwrap();
    let store = s.store();
    let messages = &store.timeline(&channel).unwrap().messages;
    let last = messages.last().unwrap();
    (to_mrkdwn(&last.body), last.delivery)
}

fn sends(window: &mut Window, text: &str) {
    window.press(Key::Enter);
    let wanted = (text.to_owned(), Delivery::Sent);
    window.until(&format!("{text:?} is sent"), |s| newest(s) == wanted);
}

fn typed(window: &Window) -> String {
    let s = &window.rt.state;
    let spot = super::current(s).unwrap();
    let text = s.composer.text(&spot);
    text.map_or_else(String::new, |edit| edit.text.clone())
}

#[test]
fn undo_right_after_send_restores_the_reply() {
    let mut window = window();
    let here = window.rt.state.here().unwrap();
    let root = window.rt.state.store().timeline(&here).unwrap().messages[0].ts;
    window.run(|s, tx| {
        s.store_mut()
            .set_pref("should_show_unsend_message_confirmation", false);
        s.open_thread(&here, root, tx);
    });
    let spot = super::Spot::new(&window.rt.state, &here, Some(root));
    window.run(|_, tx| tx.focus(super::key(&spot), false));
    window.write("restore this reply");
    window.press(Key::Enter);
    window.press_with(Key::Command('z'), CTRL);
    window.until("the reply returns to the composer", |s| {
        s.composer
            .text(&spot)
            .is_some_and(|edit| edit.text == "restore this reply")
    });
    let shows = |s: &State| {
        s.store().thread(&here, root).is_some_and(|thread| {
            thread
                .messages
                .iter()
                .any(|one| !one.is_deleted() && to_mrkdwn(&one.body) == "restore this reply")
        })
    };
    window.until("the reply is deleted", |s| !shows(s));
}

#[test]
fn a_reply_taken_back_lights_red_before_it_goes() {
    let mut window = window();
    let here = window.rt.state.here().unwrap();
    let root = window.rt.state.store().timeline(&here).unwrap().messages[0].ts;
    window.run(|s, tx| {
        s.store_mut()
            .set_pref("should_show_unsend_message_confirmation", false);
        s.open_thread(&here, root, tx);
    });
    let spot = super::Spot::new(&window.rt.state, &here, Some(root));
    window.run(|_, tx| tx.focus(super::key(&spot), false));
    window.write("take this back");
    window.press(Key::Enter);
    let sent = |s: &State| {
        let store = s.store();
        let thread = store.thread(&here, root)?;
        thread
            .messages
            .last()
            .filter(|one| {
                !one.is_deleted()
                    && one.delivery == Delivery::Sent
                    && to_mrkdwn(&one.body) == "take this back"
            })
            .map(|one| one.ts)
    };
    window.until("the reply is sent", |s| sent(s).is_some());
    let ts = sent(&window.rt.state).unwrap();
    window.press_with(Key::Command('z'), CTRL);
    // Slack takes the reply back at once, but Ruck holds the delete while the red light shows.
    window.run(|s, tx| {
        s.apply(
            ruck_slack::engine::Event::Deleted {
                channel: here.clone(),
                ts,
            },
            tx,
        );
    });
    let shows = |s: &State| {
        s.store().thread(&here, root).is_some_and(|thread| {
            thread
                .messages
                .iter()
                .any(|one| one.ts == ts && !one.is_deleted())
        })
    };
    assert!(shows(&window.rt.state), "it stays while it is red");
    assert!(window.rt.state.messages.unsent(&here, ts).is_some());
    window.until("the reply goes", |s| !shows(s));
}

#[test]
fn typed_formatting_and_mentions_reach_slack() {
    let mut window = window();
    window.write("*bold* & <b> @ada");
    window.press(Key::Tab);
    window.write("see ");
    window.press_with(Key::Text("b".into()), CTRL);
    window.write("now");
    sends(&mut window, "*bold* &amp; &lt;b&gt; <@UADA> see *now*");
    assert_eq!(typed(&window), "");
}

#[test]
fn an_address_is_a_link_at_once() {
    let mut window = window();
    window.write("see https://a.b/c");
    let links = |window: &Window| {
        let spot = super::current(&window.rt.state).unwrap();
        let edit = window.rt.state.composer.text(&spot).unwrap();
        let marks = edit.marks().iter();
        let marks = marks.map(|mark| edit.text[mark.start..mark.end].to_owned());
        marks.collect::<Vec<_>>()
    };
    assert_eq!(links(&window), ["https://a.b/c"]);
    window.write(". ");
    assert_eq!(links(&window), ["https://a.b/c"]);
    for _ in 0..20 {
        window.press_with(Key::Text("z".into()), CTRL);
    }
    assert_eq!(typed(&window), "");
    window.rt.paste("or https://d.e now");
    window.frame();
    assert_eq!(links(&window), ["https://d.e"]);
}

#[test]
fn a_bare_domain_in_a_sentence_is_sent_as_a_link() {
    let mut window = window();
    window.write("Try docs.example.com, please.");
    let spot = super::current(&window.rt.state).unwrap();
    let edit = window.rt.state.composer.text(&spot).unwrap();
    assert_eq!(
        edit.marks(),
        &[MarkRange::new(
            4..20,
            Mark::Link("http://docs.example.com".into())
        )]
    );
    sends(
        &mut window,
        "Try <http://docs.example.com|docs.example.com>, please.",
    );
}

#[test]
fn pasting_an_address_links_the_selected_words() {
    let mut window = window();
    window.write("Read the docs");
    window.run(|s, _| {
        let spot = super::current(s).unwrap();
        s.composer.text_mut(&spot).set_selection(5, 13);
    });
    window.rt.paste("https://example.com/guide");
    window.frame();
    assert_eq!(typed(&window), "Read the docs");
    window.write(" now");
    sends(&mut window, "Read <https://example.com/guide|the docs> now");
}

#[test]
fn signs_stay_signs_where_the_user_wants_markup() {
    let mut window = window();
    window.run(|s, _| {
        s.store_mut().set_pref("plain_text_mode", true);
    });
    window.write("*bold* `a<b` :smile: ");
    window.press_with(Key::Enter, rune::Mods::SHIFT);
    window.write("- one");
    assert_eq!(typed(&window), "*bold* `a<b` 😄 \n- one");
    sends(&mut window, "*bold* `a&lt;b` :smile: \n• one");
    window.press(Key::Up);
    for _ in 0..5 {
        window.frame();
    }
    let spot = window.rt.state.composer.editing.clone().unwrap();
    let edit = window.rt.state.composer.text(&spot).unwrap();
    assert_eq!(edit.text, "*bold* `a<b` 😄 \n* one");
}

#[test]
fn a_draft_stays_with_its_conversation() {
    let mut window = window();
    let first = window.rt.state.shared.open.borrow().channel.clone();
    let first = first.unwrap();
    window.write("not yet");
    window.run(|s, tx| s.open_channel(&"C0004CODE".into(), tx));
    assert_eq!(typed(&window), "");
    window.write("other");
    window.run(|s, tx| s.open_channel(&first, tx));
    assert_eq!(typed(&window), "not yet");
    sends(&mut window, "not yet");
    window.run(|s, tx| s.open_channel(&"C0004CODE".into(), tx));
    assert_eq!(typed(&window), "other");
}

/// Slack has one draft for a conversation, so both cards show the same words.
#[test]
fn a_conversation_in_both_cards_has_one_draft() {
    let mut window = window();
    window.write("a");
    let channel = window.rt.state.here().unwrap();
    window.run(|s, tx| s.open_split(crate::state::Pane::Channel(channel), tx));
    window.write("b");
    for (key, split) in [("composer", false), ("split-composer", true)] {
        window.click(key);
        assert_eq!(window.rt.state.in_split, split);
        window.press(Key::End);
        window.write("c");
    }
    assert_eq!(typed(&window), "abcc");
}

#[test]
fn a_message_goes_out_when_its_time_comes() {
    let mut window = window();
    window.write("later");
    window.run(|s, tx| {
        let spot = super::current(s).unwrap();
        super::schedule(s, &spot, crate::times::now() + 4, tx);
    });
    assert_eq!(typed(&window), "");
    assert_ne!(newest(&window.rt.state).0, "later");
    window.until("it is posted", |s| newest(s).0 == "later");
    window.until("it does not wait any more", |s| {
        s.store().drafts.iter().all(|draft| draft.at == 0)
    });
}

#[test]
fn up_edits_the_last_own_message() {
    let mut window = window();
    window.write("helo");
    sends(&mut window, "helo");
    window.press(Key::Up);
    for _ in 0..5 {
        window.frame();
    }
    window.press(Key::Backspace);
    window.write("lo");
    window.press(Key::Enter);
    window.until("the edit is saved", |s| newest(s).0 == "hello");

    // Escape leaves the message as it is.
    window.press(Key::Up);
    for _ in 0..5 {
        window.frame();
    }
    window.write(" there");
    window.press(Key::Escape);
    for _ in 0..5 {
        window.frame();
    }
    assert_eq!(newest(&window.rt.state).0, "hello");
    window.write("next");
    assert_eq!(typed(&window), "next");
}

#[test]
fn slash_commands_and_shortcuts_act_on_the_conversation() {
    let mut window = window();
    let here = window.rt.state.here().unwrap();
    // A shortcut leaves no words behind.
    window.write("/mute");
    window.press(Key::Tab);
    assert!(window.rt.state.store().is_muted(&here));
    assert_eq!(typed(&window), "");

    window.write("/open code");
    window.press(Key::Enter);
    assert_eq!(*window.rt.state.here().unwrap(), *"C0004CODE");
    assert!(!window.rt.state.composer.has_draft(&here));

    window.write("/topic");
    window.press(Key::Enter);
    let open = &window.rt.state.overlay;
    assert!(matches!(open, Some(crate::overlay::Overlay::Details)));
}

/// The mark in the sidebar is for the box of the conversation. A reply shows in its thread.
#[test]
fn a_reply_marks_no_conversation() {
    let mut window = window();
    let here = window.rt.state.here().unwrap();
    let first = |s: &State| Some(s.store().timeline(&here)?.messages.first()?.ts);
    window.until("the messages come", |s| first(s).is_some());
    let root = first(&window.rt.state).unwrap();
    window.run(|s, tx| s.open_thread(&here, root, tx));
    for (thread, words, marks) in [(Some(root), "a reply", false), (None, "a message", true)] {
        for _ in 0..30 {
            window.frame();
        }
        let spot = super::Spot::new(&window.rt.state, &here, thread);
        window.run(|_, tx| tx.focus(super::key(&spot), false));
        window.write(words);
        let composer = &window.rt.state.composer;
        assert_eq!(composer.text(&spot).unwrap().text, words);
        assert_eq!(composer.has_draft(&here), marks, "{words}");
    }
}

#[test]
fn a_poll_counts_the_votes() {
    let mut window = window();
    window.write("/poll \"Pizza?\" \"Yes\" \"No\"");
    window.press(Key::Enter);
    let poll = |s: &State| newest(s).0;
    window.until("the poll is here", |s| poll(s).contains("Pizza?"));
    for _ in 0..30 {
        window.frame();
    }
    let vote = {
        let s = &window.rt.state;
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let last = store.timeline(&channel).unwrap().messages.last().unwrap();
        let mut controls = last.body.iter().filter_map(|block| match block {
            body::Block::Aside { control, .. } => Some(control),
            _ => None,
        });
        let second = controls.nth(1).unwrap();
        format!(
            "app/{channel}/{}/{}/{}",
            last.ts,
            second.block,
            second.action()
        )
    };
    window.click(&vote);
    window.until("the vote shows", |s| poll(s).contains("<@U0ME>"));
}

#[test]
fn a_voice_message_is_recorded_and_sent() {
    let mut window = window();
    window.click("composer-audio");
    window.until("the clip has a second", |s| {
        super::clip::length(s).is_some_and(|length| length.as_secs() >= 1)
    });
    window.click("clip-stop");
    window.write("listen");
    window.press(Key::Enter);
    let file = |s: &State| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let last = store.timeline(&channel).unwrap().messages.last().cloned();
        last.and_then(|message| message.files.first().cloned())
    };
    window.until("the clip is sent", |s| file(s).is_some());
    let sent = file(&window.rt.state).unwrap();
    assert!(sent.is_audio(), "{sent:?}");
}

#[test]
fn a_video_clip_is_paused_looked_at_and_sent() {
    let mut window = window();
    window.click("composer-video");
    window.until("the camera shows", super::film::ready);
    window.click("film-record");
    let length = |s: &State| super::film::length(s).unwrap_or_default();
    window.until("the clip has a second", |s| length(s) >= 1.0);
    window.press(Key::Text(" ".into()));
    let paused = length(&window.rt.state);
    std::thread::sleep(std::time::Duration::from_millis(500));
    let still = length(&window.rt.state) - paused;
    assert!(still < 0.2, "it went on for {still} s");
    window.press(Key::Text(" ".into()));
    window.until("it goes on", |s| length(s) > paused + 0.5);
    // A screen comes and goes without a break.
    let before = length(&window.rt.state);
    window.click("film-screen");
    window.until("the screen shows", super::film::shows_screen);
    window.click("film-screen");
    window.until("the camera is back", |s| !super::film::shows_screen(s));
    assert!(length(&window.rt.state) >= before);
    window.click("film-stop");
    window.click("film-done");
    window.press(Key::Enter);
    let file = |s: &State| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let last = store.timeline(&channel).unwrap().messages.last().cloned();
        last.and_then(|message| message.files.first().cloned())
    };
    window.until("the clip is sent", |s| file(s).is_some());
    let sent = file(&window.rt.state).unwrap();
    assert!(sent.is_video() && sent.subtype == "slack_video", "{sent:?}");
    assert!(sent.name.ends_with(".mp4"), "{}", sent.name);
}

#[test]
fn escape_keeps_the_keyboard_in_the_message_box() {
    let mut window = window();
    window.write("still");
    window.press(Key::Escape);
    window.write(" here");
    assert_eq!(typed(&window), "still here");
}

#[test]
fn escape_drops_a_voice_message() {
    let mut window = window();
    window.write("still here");
    window.click("composer-audio");
    window.until("it records", |s| super::clip::length(s).is_some());
    window.press(Key::Escape);
    assert!(super::clip::length(&window.rt.state).is_none());
    assert_eq!(typed(&window), "still here");
}

#[test]
fn an_older_app_hears_its_button() {
    let mut window = window();
    window.run(|s, tx| s.open_channel(&"D0009DIRECT".into(), tx));
    let shown = |s: &State| {
        let store = s.store();
        let timeline = store.timeline("D0009DIRECT")?;
        let mut messages = timeline.messages.iter();
        let old = messages.find(|message| !message.attachments.is_empty())?;
        Some((old.ts, to_mrkdwn(&old.attachments[0].body)))
    };
    window.until("the app's message loads", |s| shown(s).is_some());
    for _ in 0..30 {
        window.frame();
    }
    let ts = shown(&window.rt.state).unwrap().0;
    window.click(&format!("app/D0009DIRECT/{ts}/attachment-1/legacy-0"));
    window.until("the app answers", |s| {
        shown(s).is_some_and(|(_, text)| text == "<@U0ME> chose approve")
    });
}

#[test]
fn the_up_key_can_go_to_the_message_list() {
    up_goes_to_the_list("composer_up_arrow_shortcut", 2.into());
}

/// Slack's server never says what the user picked for this key, only what the account had before.
#[test]
fn the_up_key_does_what_the_account_says_until_the_user_picks() {
    let mut window = up_goes_to_the_list("up_to_browse_kb_shortcut", true.into());
    sends(&mut window, "hi");
    window.run(|s, _| {
        s.store_mut().set_pref("composer_up_arrow_shortcut", "3");
    });
    window.press(Key::Up);
    assert!(window.rt.state.composer.editing.is_some());
}

fn up_goes_to_the_list(setting: &'static str, value: serde_json::Value) -> Window {
    let mut window = Window::new();
    window.until("the messages load", |s| {
        let open = s.shared.open.borrow().channel.clone().unwrap_or_default();
        let store = s.store();
        store
            .timeline(&open)
            .is_some_and(|timeline| !timeline.messages.is_empty())
    });
    window.run(|s, tx| {
        let cmd = s.store_mut().set_pref(setting, value);
        s.send(cmd);
        let crate::state::Page::Channel(open) = s.page.clone() else {
            panic!("no channel is open");
        };
        super::focus_new(s, &open, None, tx);
    });
    let at = |window: &Window| crate::messages::hovered(&window.rt.state).map(|(_, ts)| ts);
    assert_eq!(at(&window), None);
    window.press(Key::Up);
    let newest = at(&window).expect("the newest message");
    window.press(Key::Up);
    assert!(at(&window).expect("the one before") < newest);
    window.press(Key::Down);
    window.press(Key::Down);
    assert_eq!(at(&window), None);
    // The keyboard is in the box again.
    window.write("hi");
    window.press(Key::Up);
    assert_eq!(at(&window), None);
    window
}

#[test]
fn a_sent_message_comes_back_to_the_box() {
    let mut window = window();
    let shows = |s: &State| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let mut messages = store.timeline(&channel).unwrap().messages.iter();
        messages.any(|one| !one.is_deleted() && to_mrkdwn(&one.body) == "oops *now*")
    };
    let undo = |window: &mut Window| window.press_with(Key::Command('z'), CTRL);
    // Nothing was sent yet, so there is nothing to take back.
    undo(&mut window);
    assert!(window.rt.state.overlay.is_none());

    window.write("oops *now*");
    sends(&mut window, "oops *now*");
    undo(&mut window);
    window.click("confirm-ok");
    window.until("the message is gone", |s| !shows(s));
    assert_eq!(typed(&window), "oops now");
    window.write("!");
    sends(&mut window, "oops *now!*");
}

#[test]
fn text_without_a_place_goes_to_the_box() {
    let mut window = window();
    window.write("a");
    window.run(|_, tx| tx.focus("header", false));
    window.press(Key::Text("r".into()));
    assert_eq!(typed(&window), "ar");
}

#[test]
fn three_dashes_draw_a_line() {
    let mut window = window();
    window.write("above");
    window.press_with(Key::Enter, rune::Mods::SHIFT);
    window.write("--- below");
    window.press(Key::Enter);
    window.until("the message is sent with its line", |s| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let last = store.timeline(&channel).unwrap().messages.last().unwrap();
        last.delivery == Delivery::Sent
            && matches!(
                &last.body[..],
                [
                    body::Block::Text(_),
                    body::Block::Divider,
                    body::Block::Text(_)
                ]
            )
    });
}

/// The keys send it from the box, and the user lands on the message in its new place.
#[test]
fn a_forwarded_message_opens_where_it_went() {
    let mut window = window();
    window.until("the messages are here", |s| {
        let store = s.store();
        let timeline = store.timeline("C0001GENERAL");
        timeline.is_some_and(|timeline| !timeline.messages.is_empty())
    });
    window.run(|s, tx| {
        let from = ruck_slack::Id::from("C0001GENERAL");
        let ts = s.store().timeline(&from).unwrap().messages[0].ts;
        super::forward::open(s, &from, ts, tx);
    });
    window.click("forward-to");
    window.write("ship");
    window.press(Key::Enter);
    window.write("look");
    let command = rune::Mods {
        cmd: true,
        ctrl: true,
        ..rune::Mods::NONE
    };
    window.press_with(Key::Enter, command);
    assert!(window.rt.state.overlay.is_none(), "the keys send it");
    window.until("the message is in its channel", |s| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        channel.as_str() == "C0003SHIP"
            && s.store().timeline(&channel).is_some_and(|timeline| {
                let last = timeline.messages.last();
                last.is_some_and(|last| {
                    to_mrkdwn(&last.body) == "look" && !last.attachments.is_empty()
                })
            })
    });
}

#[test]
fn a_person_is_introduced_without_a_word() {
    let mut window = window();
    window.run(|s, tx| super::forward::open_contact(s, &"UROSA".into(), tx));
    window.click("forward-to");
    window.write("general");
    window.press(Key::Enter);
    window.click("forward-ok");
    window.until("the card is in the channel", |s| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let last = store.timeline(&channel).unwrap().messages.last().unwrap();
        let card = last.attachments.first();
        last.user.as_ref() == Some(&store.me)
            && last.body.is_empty()
            && card.is_some_and(|card| card.body == [body::Block::Contact("UROSA".into())])
    });
}

#[test]
fn one_letter_reaches_an_action_inside_a_submenu() {
    let mut window = window();
    let pinned = |s: &State| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let messages = &store.timeline(&channel).unwrap().messages;
        let last = messages.last().unwrap();
        (channel, last.ts, last.pinned_by.is_some())
    };
    window.until("the messages are here", |s| {
        let channel = s.shared.open.borrow().channel.clone().unwrap();
        let store = s.store();
        let timeline = store.timeline(&channel);
        timeline.is_some_and(|timeline| !timeline.messages.is_empty())
    });
    let (channel, ts, before) = pinned(&window.rt.state);
    assert!(!before);
    window.run(|s, tx| {
        assert!(crate::menus::message_key(s, &channel, ts, "p", tx));
    });
    assert!(pinned(&window.rt.state).2);
    // Everybody sees the pins, so taking one away asks first.
    window.run(|s, tx| {
        assert!(crate::menus::message_key(s, &channel, ts, "p", tx));
    });
    assert!(pinned(&window.rt.state).2);
    window.click("unpin-ok");
    assert!(!pinned(&window.rt.state).2);
    assert!(window.rt.state.overlay.is_none());
}

/// Opens the plus menu, whose entries `name` picks from.
fn plus(window: &mut Window, name: &str) {
    let name = name.to_owned();
    window.run(move |s, tx| {
        let spot = super::current(s).unwrap();
        let rows = super::extras::rows(s, &spot, "composer-attach");
        let row = rows.into_iter().find_map(|row| match row {
            crate::menus::Row::Item(item) if item.label == name => Some(item),
            _ => None,
        });
        (row.unwrap().run)(s, tx);
    });
}

#[test]
fn canvases_and_gifs_go_with_a_message() {
    let mut window = window();
    let holds = |s: &State| {
        let channel = s.here().unwrap();
        let store = s.store();
        let messages = &store.timeline(&channel).unwrap().messages;
        let last = messages.iter().rfind(|one| one.delivery == Delivery::Sent);
        last.map_or((0, 0), |last| (last.files.len(), last.attachments.len()))
    };
    // A GIF needs no words.
    plus(&mut window, "GIF");
    window.until("the GIFs come", |s| !crate::gifs::urls(s).is_empty());
    window.click("gif-1");
    window.press(Key::Enter);
    window.until("the GIF is sent", |s| holds(s) == (0, 1));
    assert!(!window.rt.state.composer.has_draft("C0001GENERAL"));

    // Words, a canvas, a GIF and a new file wait together for their time.
    let attach = |window: &mut Window| {
        plus(window, "Canvas");
        window.until("the canvases come", |s| {
            !s.documents.existing.shown().is_empty()
        });
        let (canvas, _) = window.rt.state.documents.existing.shown().swap_remove(0);
        window.click(&format!("canvas-pick-{canvas}"));
        window.click("canvas-pick-insert");
        plus(window, "GIF");
        window.click("gif-0");
    };
    attach(&mut window);
    window.write("all of it");
    window.run(|s, tx| {
        let spot = super::current(s).unwrap();
        let file = ("a.txt".to_owned(), Source::Bytes(b"a"[..].into()));
        super::upload::attach(s, &spot, vec![file], tx);
        super::schedule(s, &spot, crate::times::now() + 4, tx);
    });
    window.until("it is posted", |s| holds(s) == (2, 1));

    // Slack keeps them with the draft, and the box gets them back.
    attach(&mut window);
    window.until("the draft is saved", |s| {
        let store = s.store();
        let mut drafts = store.drafts.iter();
        drafts.any(|draft| {
            draft.extras.files.len() == 1
                && draft.extras.files[0].1 == "write"
                && draft.extras.attachments.len() == 1
        })
    });
}

#[test]
fn a_sent_draft_does_not_come_back_after_a_conflict() {
    let mut window = window();
    let saved = |s: &State| s.store().drafts.iter().any(|draft| draft.at == 0);
    let own = |window: &Window| window.rt.state.mock.as_ref().unwrap().drafts();
    window.write("first");
    window.until("the draft is saved", saved);
    // Slack knows a newer time than this device.
    window.rt.state.mock.as_ref().unwrap().change_drafts(None);
    window.write(" more");
    window.until("the change is saved", |s| {
        let store = s.store();
        let mut drafts = store.drafts.iter();
        drafts.any(|draft| crate::messages::body::plain(s, &draft.body) == "first more")
    });
    window.rt.state.mock.as_ref().unwrap().change_drafts(None);
    sends(&mut window, "first more");
    let mut turns = 0;
    while !own(&window).is_empty() {
        window.frame();
        turns += 1;
        assert!(turns < 500, "Slack still has {:?}", own(&window));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(typed(&window), "");

    // What another device wrote in the meantime stays.
    window.write("second");
    window.until("the next draft is saved", saved);
    window
        .rt
        .state
        .mock
        .as_ref()
        .unwrap()
        .change_drafts(Some("from the phone"));
    sends(&mut window, "second");
    window.until("the other words are here", |s| {
        let store = s.store();
        let mut drafts = store.drafts.iter();
        drafts.any(|draft| crate::messages::body::plain(s, &draft.body) == "from the phone")
    });
    assert_eq!(typed(&window), "from the phone");
}

#[test]
fn other_devices_show_the_draft_of_the_box() {
    let mut window = window();
    let boxed = |window: &Window| window.rt.state.mock.as_ref().unwrap().boxed_drafts();
    let has = |window: &mut Window, words: &str| {
        for _ in 0..500 {
            window.frame();
            if matches!(&boxed(window)[..], [one] if one.contains(words)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("other devices show {:?}, not {words}", boxed(window));
    };
    // Another device has a draft here, which this one did not hear about.
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.draft_elsewhere(ruck_mock::ME, "C0001GENERAL", "from the phone");
    window.write("mine");
    // It hears about the draft before it saves its own.
    window.run(|s, _| s.send(ruck_slack::engine::Cmd::Drafts));
    has(&mut window, "mine");
    let all = window.rt.state.mock.as_ref().unwrap().drafts();
    assert!(all.iter().any(|one| one.contains("from the phone")));

    // The other one goes into the box, and this one beside it.
    let other = |s: &State| {
        let store = s.store();
        let mut drafts = store.drafts.iter();
        let phone = drafts.find(|one| crate::messages::body::plain(s, &one.body) != "mine");
        phone.cloned()
    };
    window.until("the other draft is known", |s| other(s).is_some());
    window.run(|s, tx| {
        let draft = other(s).unwrap();
        super::sync::show(s, &draft, tx);
    });
    has(&mut window, "from the phone");
    assert_eq!(typed(&window), "from the phone");
    let all = window.rt.state.mock.as_ref().unwrap().drafts();
    assert!(all.iter().any(|one| one.contains("mine")));
}

#[test]
fn pasting_a_copied_list_makes_each_line_an_item() {
    let mut window = window();
    window.click("composer");
    window.rt.paste("• one\n• two\n- three\n1. four\n2. five");
    window.frame();
    let s = &window.rt.state;
    let spot = super::current(s).unwrap();
    let edit = s.composer.text(&spot).unwrap();
    assert_eq!(edit.text, "one\ntwo\nthree\nfour\nfive");
    assert_eq!(
        edit.blocks(),
        &[
            Line::Bullet(0),
            Line::Bullet(0),
            Line::Bullet(0),
            Line::Numbered(0),
            Line::Numbered(0),
        ]
    );
}

#[test]
fn pasting_a_list_item_with_breaks_makes_an_item_of_each_line() {
    let mut window = window();
    window.click("composer");
    let content = rune::ClipboardContent::new("one\ntwo\nthree")
        .with_html("<ul><li>one<br>two<br>three</li></ul>");
    window.rt.paste_content(content);
    window.frame();
    let s = &window.rt.state;
    let spot = super::current(s).unwrap();
    let edit = s.composer.text(&spot).unwrap();
    assert_eq!(edit.text, "one\ntwo\nthree");
    assert_eq!(
        edit.blocks(),
        &[Line::Bullet(0), Line::Bullet(0), Line::Bullet(0)]
    );
    assert!(edit.soft_breaks().is_empty());
}

/// Slack answers for an app small enough to make its preview later: nothing shows until then.
#[test]
fn a_pending_preview_shows_no_card() {
    let mut window = window();
    window.rt.state.mock.as_ref().unwrap().requests();
    let url = "https://github.com/an-owner/a-repo";
    window.rt.paste(url);
    window.frame();
    let mut asked = Vec::new();
    for _ in 0..120 {
        window.frame();
        asked.extend(window.rt.state.mock.as_ref().unwrap().requests());
        if asked.iter().any(|one| one["method"] == "chat.unfurlLink") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        asked.iter().any(|one| one["method"] == "chat.unfurlLink"),
        "the link was not looked up"
    );
    for _ in 0..30 {
        window.frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let key = format!("preview-{url}");
    let shown = window
        .rt
        .elements()
        .iter()
        .any(|element| element.key.as_deref() == Some(key.as_str()));
    assert!(!shown, "a pending preview drew an empty card");
}

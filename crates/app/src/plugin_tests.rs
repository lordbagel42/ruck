//! Runs every bundled plugin against a small workspace, without a network.

use std::cell::Cell;
use std::sync::Arc;
use std::time::Instant;

use ruck_plugins::{Action, Bundled, Entry, Open, OptKind, Outcome, Place, Plugins, Target};
use ruck_slack::Id;
use ruck_slack::engine::Event;
use ruck_slack::model::{Boot, Channel, Message, Team, User};
use rune::{App, AppSpec, Cx, El, Env, Runtime, Tx, col};
use serde_json::{Value, json};

use crate::launch::Launch;
use crate::overlay::Overlay;
use crate::plugin_ui;
use crate::state::State;

const HACK_CLUB: &str = "T0266FRGM";

type Draw = fn(&State) -> Vec<El>;

thread_local! {
    /// What the test's window shows. A view cannot capture anything.
    static DRAW: Cell<Draw> = const { Cell::new(|_| Vec::new()) };
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    plugin_ui::sync(s, cx.window_size());
    let dialog = match &s.overlay {
        Some(Overlay::Plugin { plugin, modal }) => {
            s.plugins.render_modal::<State>(plugin, &modal.render)
        }
        _ => Vec::new(),
    };
    col()
        .w_full()
        .h_full()
        .children(DRAW.get()(s))
        .children(dialog)
}

fn users() -> Vec<User> {
    [
        json!({"id": "UME", "name": "me", "profile": {"display_name": "me"}}),
        json!({"id": "UADA", "name": "ada", "real_name": "Ada Lovelace",
            "profile": {"display_name": "ada", "pronouns": " she/\nher ", "api_app_id": ""}}),
        json!({"id": "UBOB", "name": "bob", "profile": {"display_name": "bob"}}),
        json!({"id": "UCAT", "name": "cat", "profile": {"display_name": "cat"}}),
        json!({"id": "UAPP", "name": "helper", "is_bot": true, "profile": {"display_name": "Helper"}}),
        json!({"id": "UGUEST", "name": "guest", "is_restricted": true, "profile": {"display_name": "guest"}}),
        json!({"id": "USLACKBOT", "name": "slackbot", "profile": {"display_name": "Slackbot"}}),
    ]
    .iter()
    .filter_map(User::from_json)
    .collect()
}

fn channels() -> Vec<Channel> {
    [
        json!({"id": "CGEN", "name": "general", "is_channel": true, "is_member": true, "num_members": 5}),
        json!({"id": "COUT", "name": "outside", "is_channel": true, "is_member": false}),
        json!({"id": "CPRIV", "name": "secret", "is_private": true, "is_group": true, "is_member": true}),
        json!({"id": "DBOT", "is_im": true, "user": "USLACKBOT", "is_open": true}),
        json!({"id": "DADA", "is_im": true, "user": "UADA", "is_open": true}),
    ]
    .iter()
    .filter_map(Channel::from_json)
    .collect()
}

/// A window with one workspace and the plugins under test.
struct Test {
    rt: Runtime<State>,
    now: f64,
    /// The seconds that pass with each [`Test::run`].
    step: f64,
}

impl Test {
    /// Turns on only these plugins, each with its options.
    fn new(plugins: &[(&str, Value)]) -> Self {
        let folder = std::env::temp_dir().join(format!(
            "ruck-plugin-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let launch = Launch {
            data: Some(folder.clone()),
            ..Launch::default()
        };
        let spec = AppSpec {
            setup: Some(|s: &mut State, waker| s.plugins.set_waker(waker)),
            ..AppSpec::without_init("Test", (900.0, 700.0), view)
        };
        let mut state = State::new(launch);
        std::fs::remove_dir_all(folder).ok();
        let boot = Boot {
            me: "UME".into(),
            team: Team {
                id: HACK_CLUB.into(),
                name: "Hack Club".into(),
                ..Team::default()
            },
            users: users(),
            channels: channels(),
            ..Boot::default()
        };
        let boot = Event::Boot(Box::new(boot));
        state.store_mut().apply(boot.clone(), Instant::now());
        for Bundled { id, .. } in plugin_ui::BUNDLED {
            let on = plugins.iter().find(|(plugin, _)| plugin == id);
            if let Some(Value::Object(options)) = on.map(|(_, options)| options) {
                let options = options.clone().into_iter().collect();
                state.plugins.settings.options.insert((*id).into(), options);
            }
            state.plugins.set_enabled(id, on.is_some());
        }
        state.plugins.notice(&boot);
        DRAW.set(|_| Vec::new());
        let mut test = Self {
            rt: App::new_with(spec, move || state).headless_runtime((900.0, 700.0), Env::default()),
            now: 0.0,
            step: 5.0,
        };
        test.run();
        test
    }

    fn one(plugin: &str, options: Value) -> Self {
        Self::new(&[(plugin, options)])
    }

    fn s(&mut self) -> &mut State {
        &mut self.rt.state
    }

    fn plugins(&self) -> &Plugins {
        &self.rt.state.plugins
    }

    fn plugins_mut(&mut self) -> &mut Plugins {
        &mut self.rt.state.plugins
    }

    /// Lets timers and promises of plugins run, then draws.
    fn run(&mut self) {
        self.now += self.step;
        let mut tx = Tx::default();
        for _ in 0..4 {
            self.rt.state.plugins.poll(self.now, &mut tx);
        }
        self.rt.invalidate();
        self.rt.frame(1.0 / 60.0);
        for plugin in &self.plugins().list {
            assert_eq!(plugin.error().or(plugin.trouble()), None, "{}", plugin.id);
        }
    }

    fn draw(&mut self, draw: Draw) -> String {
        DRAW.set(draw);
        self.run();
        self.words()
    }

    /// The text that the window shows.
    fn words(&self) -> String {
        let texts = self.rt.elements().into_iter().filter_map(|it| it.text);
        texts
            .map(|text| text.to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The actions that plugins asked for. Dialogs open at once.
    fn actions(&mut self) -> Vec<Action> {
        let mut out = Vec::new();
        for (plugin, action) in self.rt.state.plugins.take_actions() {
            match action {
                Action::Modal(modal) => {
                    self.rt.state.overlay = Some(Overlay::Plugin { plugin, modal });
                }
                Action::CloseModal => self.rt.state.overlay = None,
                action => out.push(action),
            }
        }
        self.run();
        out
    }

    /// Chooses a line of the menu that a plugin opened, and gives what the plugin does then.
    fn choose(&mut self, label: &str) -> Vec<Action> {
        let actions = self.rt.state.plugins.take_actions();
        let menu = actions
            .into_iter()
            .find_map(|(plugin, action)| match action {
                Action::Menu(choices) => Some((plugin, choices)),
                _ => None,
            });
        let (plugin, choices) = menu.expect("a menu");
        let choice = choices.iter().find(|choice| choice.label == label);
        let mut tx = Tx::default();
        let choice = choice.expect("this line");
        self.plugins().choose(&plugin, choice, &mut tx);
        self.run();
        self.actions()
    }

    /// Answers each waiting request and returns `(method or URL, parameters or body)` of them.
    fn answer(&mut self, answer: impl Fn(&str) -> Result<Value, String>) -> Vec<String> {
        let mut asked = Vec::new();
        for _ in 0..8 {
            let actions = self.actions();
            if actions.is_empty() {
                break;
            }
            for action in actions {
                let (request, what) = match action {
                    Action::Slack {
                        request,
                        method,
                        params,
                    } => (request, format!("{method} {params:?}")),
                    Action::Fetch { request, fetch } => (request, fetch.url),
                    _ => continue,
                };
                let result = answer(&what);
                asked.push(what);
                self.plugins().finish(request, result);
            }
            self.run();
        }
        asked
    }

    /// Starts a plugin again with this in its storage.
    fn store(&mut self, plugin: &str, key: &str, value: Value) {
        let mut storage = self.rt.state.shared.storage.borrow_mut();
        let data = storage.data.entry(plugin).or_insert_with(|| json!({}));
        data[key] = value;
        drop(storage);
        self.plugins_mut().restart(plugin);
        self.run();
    }

    fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.run();
    }

    fn entries(&self, place: Place, target: Target<'_>) -> Vec<Entry> {
        self.plugins().entries(place, target)
    }

    fn press(&mut self, entry: &Entry, target: Target<'_>) {
        let mut tx = Tx::default();
        self.plugins()
            .run(&entry.plugin, &entry.item, target, &mut tx);
        self.run();
    }

    fn user(&self, id: &str) -> Arc<User> {
        self.rt.state.store().user(id).unwrap().clone()
    }

    fn channel(&self, id: &str) -> Channel {
        self.rt.state.store().channel(id).unwrap().clone()
    }

    fn sent(&self, text: &str) -> Outcome {
        self.plugins()
            .before_send(&open("CGEN"), Default::default(), text)
    }
}

fn open(channel: &str) -> Open {
    Open {
        channel: Some(channel.into()),
        thread: None,
    }
}

fn message(fields: Value) -> Message {
    let mut value = json!({"ts": "1700000000.000100", "user": "UADA", "text": "hi"});
    for (key, field) in fields.as_object().unwrap() {
        value[key] = field.clone();
    }
    Message::from_json(&value).unwrap()
}

fn id(name: &str) -> Id {
    name.into()
}

fn send(text: &str) -> Outcome {
    Outcome::Send(text.into())
}

#[test]
fn every_plugin_starts_and_describes_itself() {
    let all: Vec<_> = plugin_ui::BUNDLED
        .iter()
        .map(|plugin| (plugin.id, json!({})))
        .collect();
    let mut test = Test::new(&all);
    let types = include_str!("../../../plugins/taut.d.ts");
    for plugin in &test.plugins().list {
        let meta = &plugin.meta;
        assert!(plugin.is_running(), "{}", plugin.id);
        assert!(!meta.description.is_empty(), "{}", plugin.id);
        assert!(!meta.authors.is_empty(), "{}", plugin.id);
        assert!(
            types.contains(&format!("'{}'", meta.category)),
            "{}",
            plugin.id
        );
        for option in &meta.options {
            assert!(!option.help.is_empty(), "{} {}", plugin.id, option.key);
            if let OptKind::Choice(choices) = &option.kind {
                let known = choices.iter().any(|(value, _)| *value == option.default);
                assert!(known, "{} {}", plugin.id, option.key);
            }
        }
    }
    // Each hook runs more often than a plugin may fail.
    for _ in 0..4 {
        let text = "a message <https://example.com?utm_source=x|link>";
        let odd = message(json!({"user": null, "bot_id": "B1", "text": text}));
        for message in [message(json!({})), odd] {
            test.plugins().decorate(&id("CGEN"), &message);
            test.plugins().message_text(&id("CGEN"), &message);
            test.plugins().allow_notification(&id("CGEN"), &message);
        }
        test.plugins().member_name(&test.user("UADA"));
        test.plugins().member_tags(&test.user("UADA"));
        for channel in channels() {
            test.plugins().channel_name(&channel);
            test.plugins().channel_blur(&channel);
            test.plugins().channel_tags(&channel);
            test.plugins().channel_count(&channel);
        }
        test.sent("hello there");
        test.draw(|s| {
            let ada = s.store().user("UADA").unwrap().clone();
            let general = s.store().channel("CGEN").unwrap().clone();
            let mut out = s.plugins.member_profile::<State>(&ada);
            out.extend(s.plugins.channel_header::<State>(&general));
            out.extend(s.plugins.composer_banner::<State>(&open("CGEN"), "words"));
            out.extend(s.plugins.composer_replace::<State>(&open("CGEN")));
            out.extend(s.plugins.thread_header::<State>(&open("CGEN")));
            out.extend(s.plugins.window_overlay::<State>());
            for plugin in &s.plugins.list {
                out.extend(s.plugins.settings_panel::<State>(plugin));
            }
            out
        });
    }
}

#[test]
fn nicknames_rename_people_and_are_kept() {
    let mut test = Test::one("Nicknames", json!({}));
    let ada = test.user("UADA");
    let entry = test
        .entries(Place::MemberMenu, Target::User(&ada))
        .remove(0);
    assert_eq!(entry.label, "Set nickname…");
    test.press(&entry, Target::User(&ada));
    test.actions();
    let Some(Overlay::Plugin { plugin, modal }) = &test.rt.state.overlay else {
        panic!("no dialog")
    };
    assert_eq!(modal.title, "Set nickname for ada");
    let (plugin, submit) = (plugin.clone(), modal.on_submit.clone().unwrap());
    assert!(test.words().contains("Leave blank"));
    test.click("nickname");
    test.rt.key(rune::KeyEvent {
        key: rune::Key::Text("Countess".into()),
        mods: rune::Mods::default(),
    });
    test.run();
    test.plugins().submit(&plugin, &submit, &mut Tx::default());
    test.actions();
    assert!(test.s().overlay.is_none(), "saving closes the dialog");
    assert_eq!(&*test.rt.state.user_name("UADA"), "Countess");
    assert_eq!(&*test.rt.state.user_name("UBOB"), "bob");
    let entries = test.entries(Place::MemberMenu, Target::User(&ada));
    assert_eq!(entries[0].label, "Edit nickname…");
    test.s().plugins.restart("Nicknames");
    assert_eq!(&*test.rt.state.user_name("UADA"), "Countess");
    let panel = test.draw(|s| {
        s.plugins
            .settings_panel::<State>(s.plugins.get("Nicknames").unwrap())
    });
    assert!(
        panel.contains("ada") && panel.contains("Countess"),
        "{panel}"
    );
}

#[test]
fn who_reacted_counts_the_people_it_leaves_out() {
    let mut test = Test::one("WhoReacted", json!({"maxAvatars": 2}));
    let words = test.draw(|s| {
        let reaction = json!({"name": "wave", "count": 3, "users": ["UADA", "UBOB", "UCAT"]});
        let message = message(json!({"reactions": [reaction]}));
        s.plugins.reaction_extra::<State>(&message.reactions[0])
    });
    assert_eq!(words, "+1");
}

#[test]
fn silent_typing_belongs_to_one_conversation() {
    let mut test = Test::one("SilentTyping", json!({}));
    let here = open("CGEN");
    assert!(test.plugins().allow_typing(&here));
    let entry = test
        .entries(Place::ComposerButton, Target::Open(&here))
        .remove(0);
    assert_eq!((entry.icon.as_deref(), entry.active), (Some("bell"), false));
    test.press(&entry, Target::Open(&here));
    assert!(!test.plugins().allow_typing(&here));
    assert!(test.plugins().allow_typing(&open("DADA")));
    let entry = test
        .entries(Place::ComposerButton, Target::Open(&here))
        .remove(0);
    assert_eq!(
        (entry.icon.as_deref(), entry.active),
        (Some("bell-off"), true)
    );
}

#[test]
fn pronouns_show_on_one_line() {
    let test = Test::one("UserPronouns", json!({}));
    let tags = |user: &str| {
        let message = message(json!({"user": user}));
        test.plugins().decorate(&id("CGEN"), &message).tags
    };
    assert_eq!(tags("UADA")[0].text, "she/ her");
    assert!(tags("UBOB").is_empty());
}

#[test]
fn copy_reacted_copies_one_reaction_and_asks_about_more() {
    let mut test = Test::one(
        "CopyReacted",
        json!({"format": "handles", "separator": "comma"}),
    );
    let channel = id("CGEN");
    let one =
        message(json!({"reactions": [{"name": "wave", "count": 2, "users": ["UADA", "UBOB"]}]}));
    let target = Target::Message(&channel, &one);
    let entry = test.entries(Place::ReactionButton, target).remove(0);
    test.press(&entry, target);
    let actions = test.choose("Everyone (2)");
    assert!(matches!(&actions[0], Action::Copy(text) if text == "@ada, @bob"));
    assert!(matches!(&actions[1], Action::Toast(text) if text == "Copied 2 people"));

    let two = message(json!({"reactions": [
        {"name": "wave", "count": 2, "users": ["UADA", "UBOB"]},
        {"name": "tada", "count": 5, "users": ["UCAT"]},
    ]}));
    let target = Target::Message(&channel, &two);
    test.press(&entry, target);
    // Slack left people out, so the plugin asks for all of them. An organization can refuse that.
    let asked = test.choose("(5)");
    let [Action::Slack { request, .. }] = &asked[..] else {
        panic!("one request")
    };
    let refused = Err("enterprise_is_restricted".to_owned());
    test.plugins().finish(*request, refused);
    test.run();
    let short = |action: &Action| matches!(action, Action::Toast(text) if text.starts_with("Copied 1 person. Slack did not"));
    assert!(test.actions().iter().any(short));
    test.press(&entry, target);
    let asked = test.choose("(5)");
    let [
        Action::Slack {
            request, method, ..
        },
    ] = &asked[..]
    else {
        panic!("one request")
    };
    assert_eq!(method, "reactions.get");
    let full = json!({"name": "tada", "count": 5, "users": ["UCAT", "UADA"]});
    let full = json!({"message": {"reactions": [full]}});
    test.plugins().finish(*request, Ok(full));
    test.run();
    let both = |action: &Action| matches!(action, Action::Copy(text) if text == "@cat, @ada");
    assert!(test.actions().iter().any(both));
}

#[test]
fn invisible_forward_hides_only_leading_slack_links() {
    let test = Test::one("InvisibleForward", json!({}));
    let link = "https://hackclub.slack.com/archives/C1/p1700000000000100";
    assert_eq!(
        test.sent(&format!("{link} look")),
        send(&format!("<{link}|\u{2060}>look"))
    );
    assert_eq!(
        test.sent(&format!("<{link}>")),
        send(&format!("<{link}|\u{2060}>"))
    );
    assert_eq!(
        test.sent("<https://a.example|.> x"),
        send("<https://a.example|\u{2060}>x")
    );
    for same in [
        &format!("look {link}"),
        "https://a.example hi",
        "https://slack.com.evil.example/archives/x",
    ] {
        assert_eq!(test.sent(same), send(same));
    }
}

#[test]
fn quick_join_is_for_channels_the_user_is_not_in() {
    let mut test = Test::one("QuickJoin", json!({}));
    let outside = test.channel("COUT");
    let entry = test
        .entries(Place::ChannelMenu, Target::Channel(&outside))
        .remove(0);
    test.press(&entry, Target::Channel(&outside));
    assert!(matches!(&test.actions()[0], Action::Join(channel) if *channel == id("COUT")));
    for known in ["CGEN", "CPRIV", "DADA"] {
        let channel = test.channel(known);
        assert!(
            test.entries(Place::ChannelMenu, Target::Channel(&channel))
                .is_empty()
        );
    }
}

#[test]
fn anonymized_files_keep_their_type() {
    let test = Test::one("AnonymizeFilenames", json!({}));
    let name = test.plugins().upload_name("IMG_2024.tar.gz");
    assert!(name.ends_with(".gz") && name.len() == 10, "{name}");
    assert_ne!(name, test.plugins().upload_name("IMG_2024.tar.gz"));
    assert_eq!(test.plugins().upload_name("Makefile").len(), 7);
}

#[test]
fn censorship_masks_the_chosen_words() {
    let options = json!({"terms": ["job"], "style": "hashtags", "keepFirstLetter": true});
    let test = Test::one("Censorship", options);
    let rules = test.plugins().text_rules();
    assert_eq!(rules[0].apply("a Job, not jobs"), "a J##, not jobs");
    let options = json!({"terms": ["job"], "style": "custom", "replacement": "owo"});
    let test = Test::one("Censorship", options);
    assert_eq!(test.plugins().text_rules()[0].apply("a Job"), "a owo");
}

#[test]
fn slackbots_command_notices_stay_quiet() {
    let mut test = Test::one("ShutUpSlackbot", json!({}));
    let text = "Your workspace has been using `/dice` to kick off certain actions with Old. \
        Recently, New was installed to Hack Club with the same command. \
        Now, when people enter `/dice`, it'll run the action set up by New. \
        You can learn more about <https://slack.com/help/articles/201259356-Slash-commands-in-Slack|managing app installation settings> in the Help Center.";
    let notice = message(json!({"user": "USLACKBOT", "text": text}));
    let dm = id("DBOT");
    assert!(!test.plugins().allow_notification(&dm, &notice));
    let other =
        message(json!({"user": "USLACKBOT", "text": text.replace("up by New", "up by Else")}));
    assert!(test.plugins().allow_notification(&dm, &other));
    assert!(test.plugins().allow_notification(&id("CGEN"), &notice));

    // The DM is read again only where nothing else waits in it.
    test.s().store_mut().apply(
        Event::Message {
            channel: dm.clone(),
            message: notice.clone().into(),
        },
        Instant::now(),
    );
    test.plugins_mut().notice(&Event::Message {
        channel: dm,
        message: notice.into(),
    });
    let answer =
        json!({"messages": [{"ts": "1700000000.000100", "user": "USLACKBOT", "text": text}]});
    let asked = test.answer(move |_| Ok(answer.clone()));
    assert!(asked[0].starts_with("conversations.history"), "{asked:?}");
}

#[test]
fn slackbot_says_which_answers_are_custom() {
    let test = Test::one("BringBackSlackbot", json!({}));
    let custom = message(json!({"user": "USLACKBOT", "subtype": "slackbot_response"}));
    let shown = test.plugins().decorate(&id("CGEN"), &custom);
    assert_eq!(shown.note.as_deref(), Some("Custom response"));
    assert_eq!(
        test.plugins()
            .decorate(&id("CGEN"), &message(json!({})))
            .note,
        None
    );
}

#[test]
fn links_lose_their_trackers() {
    let mut test = Test::one(
        "ClearURLs",
        json!({"extraRules": ["ref_*", "si@*.youtube.com"]}),
    );
    let clean = |test: &Test, text: &str| {
        ruck_plugins::rules::clean_links(text, &test.plugins().link_rules()).into_owned()
    };
    assert_eq!(
        clean(&test, "https://a.example/?ref_src=1&q=2"),
        "https://a.example/?q=2"
    );
    assert_eq!(
        clean(&test, "https://youtube.com/watch?v=1&si=2"),
        "https://youtube.com/watch?v=1"
    );
    assert_eq!(
        clean(&test, "https://a.example/?si=2"),
        "https://a.example/?si=2"
    );
    let rules = json!({"providers": {"globalRules": {"urlPattern": ".*", "rules": ["(?:%3F)?utm(?:_[a-z_]*)?"], "exceptions": ["^https?://keep\\.example"]}}});
    let asked = test.answer(move |_| Ok(json!({"status": 200, "body": rules.to_string()})));
    assert_eq!(asked.len(), 1);
    assert_eq!(
        clean(&test, "https://b.example/?utm_source=x&a=1"),
        "https://b.example/?a=1"
    );
    assert_eq!(
        clean(&test, "https://keep.example/?utm_source=x"),
        "https://keep.example/?utm_source=x"
    );
}

#[test]
fn music_players_wait_for_a_click() {
    let test = Test::one("ClickToLoad", json!({"soundcloud": false}));
    let held = |url: &str| {
        let player = json!({"from_url": url, "title": "Song", "audio_html": format!("<iframe src=\"{url}\"></iframe>")});
        let message = message(json!({"attachments": [player]}));
        test.plugins().decorate(&id("CGEN"), &message).hold_previews
    };
    assert_eq!(
        held("https://open.spotify.com/embed/track/1").as_deref(),
        Some("Load Spotify")
    );
    assert_eq!(held("https://w.soundcloud.com/player/1"), None);
    assert_eq!(
        held("https://www.other.example/1").as_deref(),
        Some("Load other.example")
    );
}

#[test]
fn many_people_who_type_fit_on_the_line() {
    let mut test = Test::one("BetterTypingIndicator", json!({}));
    let two = test.draw(|s| {
        let people = [
            ("UADA".into(), "ada".to_owned()),
            ("UBOB".into(), "bob".to_owned()),
        ];
        s.plugins
            .typing_view::<State>(&people)
            .into_iter()
            .collect()
    });
    assert_eq!(
        two.split_whitespace().collect::<Vec<_>>().join(" "),
        "ada and bob are typing"
    );
    let many = test.draw(|s| {
        let people: Vec<_> = (0..40)
            .map(|at| (format!("U{at}").into(), format!("person {at}")))
            .collect();
        s.plugins
            .typing_view::<State>(&people)
            .into_iter()
            .collect()
    });
    assert!(
        many.contains("person 0") && many.contains("others") && !many.contains("person 30"),
        "{many}"
    );
}

#[test]
fn haiku_warning_shows_before_orpheus_does() {
    let mut test = Test::one("HaikuWarning", json!({"warning": "both", "bannerDelay": 0}));
    let haiku = "an old silent pond a frog jumps into the pond splash silence again";
    assert_eq!(test.sent(haiku), send(haiku), "nothing is known yet");
    let mut words = ["again 2", "old 1", "silent 2", "silence 2", "into 2"];
    words.sort_unstable();
    let filler: String = (0..100_000).map(|at| format!("zz{at:06} 1\n")).collect();
    let dictionary = format!("{}\n{filler}", words.join("\n"));
    let asked = test.answer(move |_| Ok(json!({"status": 200, "body": dictionary})));
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert!(matches!(test.sent(haiku), Outcome::Ask { .. }));
    assert_eq!(
        test.sent("just a short message"),
        send("just a short message")
    );
}

#[test]
fn relayed_messages_show_their_sender() {
    let mut test = Test::one("ShowRealUser", json!({}));
    let relay = |more: Value| {
        let mut fields = json!({"bot_id": "B08G06U6SJG", "user": "UAPP"});
        for (key, value) in more.as_object().unwrap() {
            fields[key] = value.clone();
        }
        message(fields)
    };
    let known = relay(
        json!({"metadata": {"event_type": "x", "event_payload": {"source_user_id": "UBOB"}}}),
    );
    let shown = |test: &Test, message: &Message| test.plugins().decorate(&id("CGEN"), message).user;
    assert_eq!(shown(&test, &known), Some(id("UBOB")));
    let fresh = relay(json!({}));
    assert_eq!(shown(&test, &fresh), None);
    let bare = relay(json!({"metadata": {"event_type": "x"}}));
    assert_eq!(shown(&test, &bare), None);
    let before = test.plugins().epoch();
    let asked = test.answer(|_| {
        Ok(json!({"messages": [{"ts": "1700000000.000100", "metadata": {"event_payload": {"source_user_id": "UADA"}}}]}))
    });
    assert!(asked[0].starts_with("conversations.replies"), "{asked:?}");
    test.run();
    assert!(test.plugins().epoch() > before);
    assert_eq!(shown(&test, &fresh), Some(id("UADA")));
    let other = message(
        json!({"bot_id": "BOTHER", "metadata": {"event_type": "x", "event_payload": {"source_user_id": "UBOB"}}}),
    );
    assert_eq!(shown(&test, &other), None);
}

#[test]
fn a_badge_names_the_app_that_posted() {
    let test = Test::one("ShowSendingBot", json!({}));
    let badge = |fields: Value| test.plugins().decorate(&id("CGEN"), &message(fields));
    let shown = badge(json!({"bot_id": "B1", "bot_profile": {"name": "Poster"}}));
    assert_eq!(shown.badge.unwrap().label, "Poster");
    assert!(
        badge(json!({"bot_id": "B1", "user": "UAPP", "bot_profile": {"name": "Poster"}}))
            .badge
            .is_none()
    );
    let footer =
        json!({"type": "context", "elements": [{"type": "mrkdwn", "text": "Sent using <@UAPP>"}]});
    let shown = badge(
        json!({"app_id": "A1", "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "hi"}}, footer]}),
    );
    assert!(shown.hide_footer);
    assert_eq!(shown.badge.unwrap().user, Some(id("UAPP")));
    assert!(badge(json!({})).badge.is_none());
}

#[test]
fn human_count_leaves_out_apps() {
    let mut test = Test::one("HumanCount", json!({"excludeGuests": true}));
    let general = test.channel("CGEN");
    assert_eq!(test.plugins().channel_count(&general), None);
    let asked = test.answer(|_| Ok(json!({"counts": {"people": 4, "apps": 1, "guests": 1}})));
    assert_eq!(asked.len(), 1);
    assert_eq!(test.plugins().channel_count(&general), Some(3));
    let grown = Channel {
        members: Some(7),
        ..general
    };
    assert_eq!(
        test.plugins().channel_count(&grown),
        Some(5),
        "2 people came"
    );
    assert_eq!(test.plugins().channel_count(&test.channel("DADA")), None);
}

#[test]
fn human_count_learns_who_comes_and_goes_without_a_member_count() {
    let mut test = Test::one("HumanCount", json!({}));
    let general = test.channel("CGEN");
    assert_eq!(test.plugins().channel_count(&general), None);
    let asked = test.answer(|_| Ok(json!({"counts": {"people": 2, "apps": 0, "guests": 0}})));
    assert_eq!(asked.len(), 1);
    let unknown = Channel {
        members: None,
        ..general
    };
    assert_eq!(test.plugins().channel_count(&unknown), Some(2));
    test.plugins_mut().notice(&Event::Joined {
        channel: id("CGEN"),
        user: id("UBOB"),
        joined: true,
    });
    assert_eq!(test.plugins().channel_count(&unknown), None);
    let asked = test.answer(|_| Ok(json!({"counts": {"people": 3, "apps": 0, "guests": 0}})));
    assert_eq!(asked.len(), 1);
    assert_eq!(test.plugins().channel_count(&unknown), Some(3));
}

#[test]
fn last_seen_uses_search_and_what_happens() {
    let mut test = Test::one("LastSeen", json!({}));
    let profile: Draw = |s| {
        let ada = s.store().user("UADA").unwrap().clone();
        s.plugins.member_profile::<State>(&ada)
    };
    assert_eq!(test.draw(profile), "");
    let day = ruck_slack::Ts::now().secs() - 3 * 86_400;
    let asked = test
        .answer(move |_| Ok(json!({"items": [{"messages": [{"ts": format!("{day}.000100")}]}]})));
    assert!(asked[0].contains("from:<@UADA>"), "{asked:?}");
    assert_eq!(test.draw(profile), "Last seen 3 days ago");
    let typing = Event::Typing {
        channel: id("CGEN"),
        user: id("UADA"),
        thread: None,
    };
    test.plugins_mut().notice(&typing);
    assert_eq!(test.draw(profile), "Last seen just now");
}

#[test]
fn markdown_becomes_slacks_markup() {
    let test = Test::one("RealMarkdown", json!({}));
    for (written, sent) in [
        ("**bold** and *italic*", "*bold* and _italic_"),
        ("***both***", "*_both_*"),
        ("~~gone~~ __strong__", "~gone~ *strong*"),
        (
            "[a *b*](https://a.example/x_(y))",
            "<https://a.example/x_(y)|a _b_>",
        ),
        ("snake_case_name 2 * 3 * 4", "snake_case_name 2 * 3 * 4"),
        (
            "`**code**` <@UADA> https://a.example/_x_",
            "`**code**` <@UADA> https://a.example/_x_",
        ),
        ("**open", "**open"),
    ] {
        assert_eq!(test.sent(written), send(sent), "{written}");
    }
    assert!(test.plugins().flag("composer.markdown"));
}

#[test]
fn slim_message_box_hides_the_chosen_buttons() {
    let test = Test::one("SlimMessageBox", json!({"showEmojiPicker": false}));
    assert!(test.plugins().flag("composer.slim"));
    let hidden = test.plugins().setting("composer.hidden").unwrap().to_json();
    assert_eq!(hidden, json!(["emoji", "mention", "video", "slash"]));
}

#[test]
fn streamer_mode_blurs_what_is_private() {
    let mut test = Test::one("StreamerMode", json!({"blur": 6}));
    let blur = |test: &Test, channel: &str| {
        let blur = test.plugins().channel_blur(&test.channel(channel));
        (blur.name, blur.text)
    };
    let here = open("CGEN");
    assert_eq!(blur(&test, "CPRIV"), (0.0, 0.0));
    let entry = test
        .entries(Place::WindowButton, Target::Open(&here))
        .remove(0);
    let before = test.plugins().epoch();
    test.press(&entry, Target::Open(&here));
    assert!(test.plugins().epoch() > before);
    assert_eq!(blur(&test, "CPRIV"), (6.0, 6.0));
    assert_eq!(blur(&test, "DADA").1, 6.0);
    assert_eq!(blur(&test, "CGEN"), (0.0, 0.0));
    assert!(
        !test
            .plugins()
            .allow_notification(&id("DADA"), &message(json!({})))
    );
    assert!(test.plugins().flag("vip.hidden"));
    let keys = ruck_plugins::Shortcut {
        key: "p".into(),
        command: true,
        shift: true,
        alt: false,
    };
    assert!(test.plugins().press_shortcut(&keys, &mut Tx::default()));
    assert_eq!(blur(&test, "CPRIV"), (0.0, 0.0));
}

#[test]
fn hack_club_plugins_stop_in_other_workspaces() {
    let mut test = Test::one("IdvStatus", json!({}));
    let red = |test: &Test| {
        test.plugins()
            .decorate(&id("CGEN"), &message(json!({})))
            .underline
    };
    assert_eq!(red(&test), None);
    let asked = test.answer(|_| Ok(json!({"status": 200, "body": "{\"result\":\"not_found\"}"})));
    assert_eq!(
        asked,
        ["https://identity.hackclub.com/api/external/check?slack_id=UADA"]
    );
    test.run();
    assert_eq!(red(&test).as_deref(), Some("#e01e5a"));
    test.plugins_mut().set_workspace("T_OTHER");
    assert_eq!(red(&test), None);
    assert!(!test.plugins().get("IdvStatus").unwrap().is_running());
}

#[test]
fn thread_jump_moves_through_a_long_thread() {
    let mut test = Test::one("ThreadJump", json!({"step": 2}));
    let root = message(
        json!({"ts": "100.000000", "thread_ts": "100.000000", "reply_count": 80, "latest_reply": "180.000000"}),
    );
    test.s().store_mut().open(&id("CGEN"));
    test.s().store_mut().apply(
        Event::Message {
            channel: id("CGEN"),
            message: root.into(),
        },
        Instant::now(),
    );
    test.draw(|s| {
        let open = Open {
            channel: Some("CGEN".into()),
            thread: ruck_slack::Ts::parse("100.000000"),
        };
        s.plugins.thread_header::<State>(&open)
    });
    let button = test
        .rt
        .elements()
        .into_iter()
        .find(|it| it.label.as_deref() == Some("Jump in thread"));
    let place = button.expect("no jump button").rect;
    let (x, y) = (place[0] + 4.0, place[1] + 4.0);
    test.rt.pointer_down(x, y);
    test.rt.pointer_up(x, y);
    test.run();
    test.actions();
    assert!(test.words().contains("Bottom"), "{}", test.words());
}

#[test]
fn a_restricted_channel_asks_admins_first() {
    let mut test = Test::one("RestrictedChannelWarning", json!({}));
    assert_eq!(
        test.draw(|s| s
            .plugins
            .composer_replace::<State>(&open("CGEN"))
            .into_iter()
            .collect()),
        ""
    );
    let limited = json!({"id": "CGEN", "name": "general", "is_channel": true, "is_member": true,
        "properties": {"posting_restricted_to": {"type": ["admin"], "user": []}}});
    let channel = Channel::from_json(&limited).unwrap();
    test.s()
        .store_mut()
        .apply(Event::Channel(Box::new(channel)), Instant::now());
    let words = test.draw(|s| {
        s.plugins
            .composer_replace::<State>(&open("CGEN"))
            .into_iter()
            .collect()
    });
    assert!(
        words.contains("Only certain people can post") && words.contains("Post anyway"),
        "{words}"
    );
    // The notice stays in its box where the conversation is narrow.
    test.draw(|s| {
        let notice = s.plugins.composer_replace::<State>(&open("CGEN"));
        vec![col().w(300.0).children(notice)]
    });
    for part in test.rt.elements().iter().filter(|it| it.text.is_some()) {
        let [x, _, wide, _] = part.rect;
        assert!(
            x >= 0.0 && x + wide <= 300.0,
            "{:?} {:?}",
            part.text,
            part.rect
        );
    }
}

#[test]
fn admin_tools_open_in_the_order_chosen() {
    let options = json!({"tools": ["joe", "unknown", "HCB https://hcb.example/{id}"]});
    let mut test = Test::one("AdminBackend", options);
    let ada = test.user("UADA");
    let entries = test.entries(Place::MemberMenu, Target::User(&ada));
    let labels: Vec<_> = entries.iter().map(|entry| entry.label.as_str()).collect();
    assert_eq!(labels, ["Open in Joe", "Open in HCB"]);
    let bot = test.user("UAPP");
    assert!(
        test.entries(Place::MemberMenu, Target::User(&bot))
            .is_empty()
    );
    test.press(&entries[1], Target::User(&ada));
    assert!(
        matches!(&test.actions()[0], Action::OpenUrl(url) if url == "https://hcb.example/UADA")
    );
}

#[test]
fn the_cat_runs_to_the_pointer() {
    let mut test = Test::one("Oneko", json!({"speed": 50}));
    test.s().shared.pointer.set([400.0, 300.0]);
    test.draw(|s| s.plugins.window_overlay::<State>());
    let at = |test: &Test| {
        test.rt
            .elements()
            .into_iter()
            .map(|it| it.rect)
            .find(|rect| rect[2] == 32.0)
    };
    let start = at(&test).expect("no cat");
    for _ in 0..40 {
        test.run();
    }
    let end = at(&test).expect("no cat");
    assert!(
        end[0] > start[0] + 100.0 && end[1] > start[1] + 100.0,
        "{start:?} {end:?}"
    );
}

#[test]
fn plugins_reach_the_real_window() {
    let mut window = crate::testing::Window::new();
    let blurs = |window: &mut crate::testing::Window| {
        window.frame();
        let elements = window.rt.elements();
        elements.iter().filter(|it| it.backdrop_blur > 0.0).count()
    };
    let has = |window: &mut crate::testing::Window, label: &str| {
        let elements = window.rt.elements();
        elements.iter().any(|it| it.label.as_deref() == Some(label))
    };
    assert_eq!(blurs(&mut window), 0);
    assert!(has(&mut window, "Mention someone"));

    window.run(|s, _| {
        s.plugins.set_enabled("StreamerMode", true);
        s.plugins.set_enabled("SlimMessageBox", true);
    });
    assert!(!has(&mut window, "Mention someone"));
    assert_eq!(blurs(&mut window), 0);
    // The button at the top of the window turns it on.
    window.click("plugin-button-0");
    assert!(blurs(&mut window) > 0);
    window.click("plugin-button-0");
    // The blur fades away.
    for _ in 0..60 {
        window.frame();
    }
    assert_eq!(blurs(&mut window), 0);
}

/// Every day from midnight to midnight, so a window is always on.
fn always() -> Value {
    let days = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];
    json!([{"days": days, "start": "00:00", "end": "00:00"}])
}

#[test]
fn office_hours_undo_only_what_they_set() {
    let status =
        std::cell::RefCell::new(json!({"status_text": "Reading", "status_emoji": ":book:"}));
    let slack = |what: &str| {
        if what.starts_with("users.profile.set") {
            let start = what.find('{').unwrap();
            let end = what.rfind('}').unwrap();
            // The parameters print as a Rust string.
            let set: String = serde_json::from_str(&format!("\"{}\"", &what[start..=end])).unwrap();
            *status.borrow_mut() = serde_json::from_str(&set).unwrap();
        }
        Ok(match what.split(' ').next().unwrap() {
            "users.profile.get" => json!({"profile": *status.borrow()}),
            "dnd.info" => json!({"snooze_enabled": false}),
            _ => json!({}),
        })
    };
    let mut test = Test::one("OfficeHours", json!({"pauseNotifications": true}));
    assert!(test.answer(slack).is_empty(), "no schedule, no requests");

    test.store("OfficeHours", "outOfOffice", always());
    let asked = test.answer(slack);
    let names: Vec<_> = asked
        .iter()
        .map(|it| it.split(' ').next().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "users.profile.get",
            "users.profile.get",
            "users.profile.set",
            "dnd.info",
            "dnd.setSnooze"
        ]
    );
    assert_eq!(status.borrow()["status_text"], "Out of office");
    assert_eq!(status.borrow()["status_emoji"], ":no_entry:");
    assert_eq!(status.borrow()["status_text_canonical"], "Out of office");
    let left =
        status.borrow()["status_expiration"].as_i64().unwrap() - ruck_slack::Ts::now().secs();
    assert!((6 * 86_400..=8 * 86_400).contains(&left), "{left}");

    test.store("OfficeHours", "outOfOffice", json!([]));
    test.answer(slack);
    assert_eq!(status.borrow()["status_text"], "Reading");
    assert_eq!(status.borrow()["status_emoji"], ":book:");
    assert_eq!(status.borrow()["status_text_canonical"], "");
}

/// Slack's client has the token of the organization there, so a method that it never calls can be
/// refused.
#[test]
fn plugins_call_what_works_in_an_organization() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugins");
    let mut checked = 0;
    for file in std::fs::read_dir(folder).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_none_or(|kind| kind != "tsx") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        for method in ruck_mock::refused_in_an_organization() {
            // Without this answer, the plugin copies the names that Slack gave with the message.
            let handled = path.ends_with("CopyReacted.tsx") && method == "reactions.get";
            let calls = source.contains(&format!("'{method}'"));
            assert!(!calls || handled, "{}: {method}", path.display());
        }
        checked += 1;
    }
    assert!(checked > 30);
}

#[test]
fn office_hours_leave_a_status_that_someone_set() {
    let mut test = Test::one("OfficeHours", json!({}));
    test.store("OfficeHours", "outOfOffice", always());
    let own = json!({"status_text": "Out of office", "status_text_canonical": "Out of office"});
    let asked = test.answer(move |_| Ok(json!({"profile": own})));
    assert_eq!(asked.len(), 1, "{asked:?}");
}

#[test]
fn private_channels_get_names_from_flaron() {
    let mut test = Test::one("PrivateChannel", json!({}));
    assert_eq!(&*test.rt.state.channel_name("C0HIDDEN01"), "C0HIDDEN01");
    assert_eq!(&*test.rt.state.channel_name("C0PUBLIC01"), "C0PUBLIC01");
    let flaron = |url: &str| {
        let body = if url.ends_with("/cid/C0HIDDEN01") {
            json!({"id": "C0HIDDEN01", "name": "hidden-lair"})
        } else if url.ends_with("/cname/moon") {
            json!({"id": "C0HIDDEN02", "name": "moon-base"})
        } else {
            json!({"id": "C0PUBLIC01", "name": "public", "created": 1})
        };
        Ok(json!({"status": 200, "body": body.to_string()}))
    };
    test.run();
    let asked = test.answer(flaron);
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert_eq!(&*test.rt.state.channel_name("C0HIDDEN01"), "hidden-lair");
    assert_eq!(&*test.rt.state.channel_name("C0PUBLIC01"), "C0PUBLIC01");
    let found = test.plugins().find_channels("lair");
    assert_eq!(found, [(id("C0HIDDEN01"), "hidden-lair".to_owned())]);
    // The name lookup waits until the typing stops.
    assert!(test.plugins().find_channels("moon").is_empty());
    test.run();
    test.answer(flaron);
    let found = test.plugins().find_channels("moon");
    assert_eq!(found, [(id("C0HIDDEN02"), "moon-base".to_owned())]);
}

#[test]
fn at_channel_pings_where_the_user_cannot() {
    let mut test = Test::one("NativeAtChannel", json!({}));
    let ping = "<!channel> cake";
    assert_eq!(test.sent(ping), send(ping), "nobody asked Slack yet");
    test.plugins().emit_open(&open("CGEN"));
    let asked = test.answer(|_| Ok(json!({"ok": true, "allowed": []})));
    assert!(asked[0].starts_with("permissions/info"), "{asked:?}");

    assert_eq!(test.sent("no ping"), send("no ping"));
    assert_eq!(test.sent(ping), Outcome::Taken);
    let asked = test.answer(|_| Ok(json!({})));
    let [command] = &asked[..] else {
        panic!("{asked:?}")
    };
    assert!(command.starts_with("chat.command"), "{command}");
    for part in ["/channel", "A08FPGU02A2", "rich_text", "broadcast"] {
        assert!(command.contains(part), "{part}: {command}");
    }
    // at-channel says no, so the text comes back.
    let no = message(json!({
        "bot_id": "B08G06U6SJG", "is_ephemeral": true, "text": ":tw_warning: You can't do that"
    }));
    test.plugins_mut().notice(&Event::Message {
        channel: id("CGEN"),
        message: no.into(),
    });
    let back = test.actions();
    assert!(
        back.iter()
            .any(|it| matches!(it, Action::Fill(_, text) if text == ping))
    );
}

#[test]
fn owl_mode_never_speaks_as_the_user() {
    let mut test = Test::one("OwlMode", json!({}));
    test.step = 0.1;
    let root = message(json!({
        "ts": "100.000000", "thread_ts": "100.000000", "user": "UAPP", "bot_id": "BOWL",
        "app_id": "A0C5L27PB9P", "text": "42: I like cake"
    }));
    test.s().store_mut().open(&id("CGEN"));
    test.s().store_mut().apply(
        Event::Message {
            channel: id("CGEN"),
            message: root.clone().into(),
        },
        Instant::now(),
    );
    let thread = Open {
        channel: Some("CGEN".into()),
        thread: ruck_slack::Ts::parse("100.000000"),
    };
    let write = |test: &Test, text: &str| {
        test.plugins()
            .before_send(&thread, Default::default(), text)
    };
    assert_eq!(write(&test, "hi"), send("hi"), "not the user's confession");

    let key = "a".repeat(64);
    test.store("OwlMode", "confessions:UME", json!({"42": {"key": key}}));
    assert!(!test.plugins().allow_typing(&thread));
    assert!(!test.plugins().allow_draft(&thread));
    assert_eq!(write(&test, "it is me"), Outcome::Taken);
    assert!(test.plugins().takes_reaction(&id("CGEN"), &root, "wave"));

    let action = |name: &str| json!({"type": "message_action", "action_id": name, "name": name});
    let actions = [action("Reply anonymously"), action("React anonymously")];
    let commands = json!({"app_actions": [{"app_id": "A0C5L27PB9P", "actions": actions}]});
    let asked = test.answer(move |_| Ok(commands.clone()));
    let runs: Vec<_> = asked
        .iter()
        .filter(|it| it.starts_with("apps.actions.v2.execute"))
        .collect();
    assert_eq!(runs.len(), 2, "{asked:?}");
    for run in runs {
        let mark = run.split("web-").nth(1).unwrap();
        let mark: String = mark.chars().take_while(char::is_ascii_digit).collect();
        test.plugins_mut().notice(&Event::View {
            token: Some(format!("web-{mark}")),
            over: None,
            id: format!("V{mark}"),
            view: None,
        });
    }
    test.run();
    let asked = test.answer(|_| Ok(json!({})));
    assert_eq!(asked.len(), 2, "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|it| it.starts_with("views.submit") && it.contains(&key))
    );
    assert!(asked[0].contains("it is me") && asked[1].contains("wave"));

    // What owl cannot do must not go out as the user.
    let files = ruck_plugins::Outgoing {
        files: 1,
        ..Default::default()
    };
    let refused = test.plugins().before_send(&thread, files, "look");
    assert_eq!(refused, Outcome::Cancel);
    assert_eq!(write(&test, "<@UADA> hi"), Outcome::Cancel);
}

/// Prints what plugins cost: `cargo test --profile fast -p ruck -- --ignored plugins_are_quick --nocapture`.
#[test]
#[ignore = "a measurement"]
fn plugins_are_quick() {
    let time = |count: u32, mut work: Box<dyn FnMut(u32)>| {
        let start = Instant::now();
        (0..count).for_each(&mut *work);
        start.elapsed() / count
    };
    let shared = || std::rc::Rc::new(ruck_plugins::Shared::new(std::rc::Rc::default()));
    let load = |ids: &[&str], all: bool| {
        let settings = ruck_plugins::Settings {
            enabled: ids.iter().map(|id| ((*id).to_owned(), true)).collect(),
            ..Default::default()
        };
        let list: Vec<_> = plugin_ui::BUNDLED
            .iter()
            .filter(|plugin| all || ids.contains(&plugin.id))
            .copied()
            .collect();
        time(
            10,
            Box::new(move |_| {
                let shared = shared();
                let options = plugin_ui::options(shared.clone(), std::rc::Rc::default());
                Plugins::new(shared, settings.clone(), &list, None, options);
            }),
        )
    };
    let every: Vec<&str> = plugin_ui::BUNDLED.iter().map(|plugin| plugin.id).collect();
    println!("start, defaults: {:?}", load(&[], true));
    println!("start, all {} on: {:?}", every.len(), load(&every, true));
    for id in &every {
        println!("  {id}: {:?}", load(&[id], false));
    }

    let on = |id: &&str| *id != "RestrictedChannelWarning";
    let all: Vec<_> = every
        .iter()
        .filter(|id| on(id))
        .map(|id| (*id, json!({})))
        .collect();
    let test = std::rc::Rc::new(Test::new(&all));
    let text = "a *message* with <https://example.com?utm_source=x|a link> for <@UADA>";
    let sent = std::rc::Rc::new(message(json!({"text": text, "reactions": [
        {"name": "wave", "count": 3, "users": ["UADA", "UBOB", "UCAT"]}
    ]})));
    let hook = |name: &str, run: fn(&Test, &Message)| {
        let (test, sent) = (test.clone(), sent.clone());
        let each = time(5000, Box::new(move |_| run(&test, &sent)));
        println!("{name}: {each:?}");
    };
    println!("each hook with all plugins on:");
    hook("decorate", |test, it| {
        test.plugins().decorate(&id("CGEN"), it);
    });
    hook("message_text", |test, it| {
        test.plugins().message_text(&id("CGEN"), it);
    });
    hook("text rules", |test, it| {
        for rule in test.plugins().text_rules() {
            rule.apply(&it.text);
        }
    });
    hook("message_footer", |test, it| {
        test.plugins().message_footer::<State>(&id("CGEN"), it);
    });
    hook("reaction_extra", |test, it| {
        test.plugins().reaction_extra::<State>(&it.reactions[0]);
    });
    hook("message buttons", |test, it| {
        test.entries(Place::MessageAction, Target::Message(&id("CGEN"), it));
    });
    hook("member_name", |test, _| {
        test.plugins().member_name(&test.user("UADA"));
    });
    hook("channel_name", |test, _| {
        test.plugins().channel_name(&test.channel("CGEN"));
    });
    hook("channel_blur", |test, _| {
        test.plugins().channel_blur(&test.channel("CGEN"));
    });
    hook("channel_tags", |test, _| {
        test.plugins().channel_tags(&test.channel("CGEN"));
    });
    hook("channel_count", |test, _| {
        test.plugins().channel_count(&test.channel("CGEN"));
    });
    hook("allow_notification", |test, it| {
        test.plugins().allow_notification(&id("CGEN"), it);
    });
    hook("before_send", |test, _| {
        test.sent("hello there");
    });
    hook("allow_typing", |test, _| {
        test.plugins().allow_typing(&open("CGEN"));
    });
}

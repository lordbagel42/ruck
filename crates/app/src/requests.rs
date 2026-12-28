//! Compares what the app asks of Slack with what Slack's own client asks for the same action.
//!
//! `requests/slack.json` is what `scripts/compare-requests` recorded from Slack's client while it
//! did `scripts/slack-client/acts.mjs`. The acts here do the same things in Ruck, by name.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use rune::{Key, Mods, Tx};
use serde_json::Value;
use taut_mock::Mock;
use taut_slack::engine::{Cmd, Source};
use taut_slack::{Id, Ts, magic};

use crate::menus::{self, Target};
use crate::state::{Page, State, Tab};
use crate::testing::Window;
use crate::{
    composer, details, directory, file_sections, later, notify, profile, search, settings,
};

const SLACK: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/src/requests/slack.json");
const GENERAL: &str = "C0001GENERAL";
/// The first file of the Files page, "Launch plan".
const LIST: &str = "F00000281LIST";

/// The value that a method gets for each of its parameters, over all acts.
type Asked = BTreeMap<String, BTreeMap<String, BTreeSet<String>>>;

/// Methods and parameters that differ, and why. A name can stop early, so that it stands for all
/// that begin so. "Not checked" says that the reason, or that Slack accepts the difference, is a
/// guess: nothing in the code of Slack's client shows it.
const KNOWN: &[(&str, &str)] = &[
    (
        "activity.feed.",
        "Ruck asks for the order by time, which is another mode of Slack’s client, and filters \
         what it has",
    ),
    (
        "bookmarks.list.include_legacy_workflows",
        "Ruck does not show old workflows as tabs. Not checked: what Slack sends for them",
    ),
    (
        "channels/search.",
        "Ruck asks for whole words and ranks what comes. Not checked: what top_channels changes",
    ),
    (
        "chat.postMessage.include_channel_perm_error",
        "Not checked: it seems to add the permission that is missing to an error",
    ),
    (
        "chat.postMessage.reply_broadcast",
        "Not checked: false seems to be the default",
    ),
    (
        "chat.postMessage.ts",
        "Not checked: it is the time of the copy that Slack’s client shows until the message is sent",
    ),
    (
        "chat.postMessage.type",
        "Not checked: it is always the same",
    ),
    (
        "chat.postMessage.xArgs",
        "It is empty for messages that a person writes",
    ),
    (
        "chat.shareMessage.pending_slug_urls",
        "Not checked: it is empty in the record",
    ),
    (
        "chat.shareMessage.skip_dlp_user_warning",
        "Not checked: false seems to be the default",
    ),
    (
        "chat.update.skip_dlp_user_warning",
        "Not checked: false seems to be the default",
    ),
    (
        "client.dms.exclude_bots",
        "Slack’s client sends false where agents show among the direct messages. The record comes \
         from a client without that experiment",
    ),
    (
        "connectInvites.list.",
        "Ruck also asks for requests, as the page for invitations in Slack’s client does",
    ),
    (
        "conversations.history.",
        "Ruck loads more at once and asks for metadata. Slack’s client sends the versions that it \
         has, to get only the others. Not checked: include_free_team_extra_messages, which seems \
         to matter for free workspaces only",
    ),
    (
        "conversations.mark.reason",
        "Not checked: it seems to be for statistics",
    ),
    (
        "conversations.replies.",
        "Ruck loads the whole thread. Slack’s client sends the versions that it has",
    ),
    (
        "files.share.",
        "Seen: Slack’s client sent one text file with words from the box of a channel. It also \
         sent draft_id, broadcast, from_share_modal, skip_dlp_user_warning and an empty unfurl. \
         The names for threads and several files are from the code of Slack’s client, and no act \
         shows them",
    ),
    (
        "conversations.genericInfo",
        "The code of Slack’s client asks for a channel so. No act of the record needs it",
    ),
    (
        "drafts.create.blocks",
        "Other words. The record has the call for a message to send later. Not checked: when \
         Slack’s client saves a draft, because it did not do so in the 3 seconds of the act",
    ),
    (
        "drafts.delete",
        "Not checked: Ruck deletes the saved draft when its message goes out, and the record does \
         not show how Slack’s client does it",
    ),
    (
        "externalTeams/",
        "Ruck asks for the tab of other organizations early. Not checked: when Slack’s client does",
    ),
    (
        "lists.records.list",
        "For an item in Activity, Ruck loads the list and Slack’s client the record",
    ),
    (
        "messages.list.cached_latest_updates",
        "Ruck has no old copies to compare",
    ),
    ("saved.list.limit", "Ruck loads more at once"),
    (
        "search.modules.",
        "Not checked: they seem to be for marked words, advice and statistics, which Ruck does \
         without",
    ),
    (
        "saved.list.include_tombstones",
        "Ruck leaves out messages that are gone. Not checked: that Slack does so without it",
    ),
    (
        "socket temp_channel_sub",
        "It is for the list that Activity loads",
    ),
    (
        "users.info.",
        "Ruck asks at boot whether the user is an admin of the workspace, as Slack's client does",
    ),
    (
        "users/list.",
        "Ruck shows people, apps and bots in one list. The record sorts by name and loads people \
         and apps one after the other",
    ),
    (
        "users.prefs.setNotifications.",
        "Ruck sends the form for one setting. Slack’s client has both forms",
    ),
    (
        "files.collections.update.is_collapsed",
        "The code of Slack’s client saves it so. Not checked: why the record has no request for it",
    ),
    (
        "users.profile.set.profile",
        "Not checked: Slack’s client also sends status_duration, ooo_message and an empty \
         status_text_canonical. The three fields that Ruck sends are in the public API",
    ),
    (
        "users/search.",
        "Ruck asks for whole words and ranks what comes. Not checked: what top_users changes",
    ),
    (
        "workflows.triggers.preview",
        "It asks for many at once. Slack’s client uses it too, for what it loads again",
    ),
];

/// Runs an act by name. `None` says that Ruck has no such act.
fn act(window: &mut Window, name: &str) -> Option<()> {
    let channel = |name: &str| {
        let find = name.to_owned();
        move |s: &State| {
            let store = s.store();
            let found = store.channels().find(|channel| *channel.name == *find);
            found.map(|channel| channel.id.clone()).expect("a channel")
        }
    };
    let open = |window: &mut Window, name: &str| {
        let id = channel(name)(&window.rt.state);
        window.run(|s, tx| s.open_channel(&id, tx));
        window.until("the channel shows", |s| {
            s.store()
                .timeline(&id)
                .is_some_and(|t| !t.messages.is_empty())
        });
        id
    };
    // The message in #general that has these words.
    let find = |window: &Window, words: &str| -> Ts {
        let store = window.rt.state.store();
        let messages = &store.timeline(GENERAL).expect("messages").messages;
        let found = messages.iter().rev().find(|m| m.text.contains(words));
        found.unwrap_or_else(|| panic!("no message {words:?}")).ts
    };
    let menu = |window: &mut Window, target: Target, path: &[&str]| {
        window.run(|s, tx| {
            menus::open(s, target, [400.0, 300.0], tx);
            for label in path {
                menus::pick(s, label, tx);
            }
        });
    };
    let message = |window: &mut Window, words: &str, path: &[&str]| {
        let ts = find(window, words);
        let channel = GENERAL.into();
        menu(window, Target::Message { channel, ts }, path);
        ts
    };
    let write = |window: &mut Window, text: &str| {
        window.run(|s, tx| {
            let spot = composer::current(s).expect("a message box");
            tx.focus(composer::key(&spot), false);
        });
        window.write(text);
    };
    let thread = |window: &mut Window| {
        let channel = open(window, "code");
        let root = {
            let store = window.rt.state.store();
            let messages = &store.timeline(&channel).expect("messages").messages;
            let root = messages.iter().rev().find(|m| m.reply_count > 0);
            root.expect("a thread").ts
        };
        window.run(|s, tx| s.open_thread(&channel, root, tx));
        rest(window);
        let spot = composer::Spot::new(&window.rt.state, &channel, Some(root));
        window.run(|_, tx| tx.focus(composer::key(&spot), false));
        spot
    };
    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::NONE
    };
    // Her ID starts with `W` in an organization.
    let known = window.rt.state.store().user("UADA").is_some();
    let ada: Id = if known { "UADA" } else { "WADA" }.into();
    match name {
        "open-channel" => {
            open(window, "ship");
        }
        "open-dm" => {
            let ada = window.rt.state.direct_with(&[ada]).expect("a DM");
            window.run(|s, tx| s.open_channel(&ada, tx));
        }
        "open-thread" => {
            thread(window);
        }
        "send" => {
            write(window, "A line of mine");
            window.press(Key::Enter);
        }
        "send-rich" => {
            write(window, "Hello @ada");
            rest(window);
            window.press(Key::Tab);
            window.write("and *bold* https://example.com ");
            window.press(Key::Enter);
        }
        "edit" => {
            message(window, "A line of mine", &["Edit message"]);
            rest(window);
            window.write(" with more");
            window.press(Key::Enter);
        }
        "react" | "unreact" => {
            let ts = find(window, "docs sprint");
            window.run(|s, _| s.react(&GENERAL.into(), ts, "rocket"));
        }
        "delete" => {
            message(window, "A line of mine", &["Delete message…"]);
            window.click("confirm-ok");
        }
        "pin" => {
            message(window, "docs sprint", &["Organize", "Pin to channel"]);
        }
        "unpin" => {
            message(window, "docs sprint", &["Organize", "Un-pin from channel"]);
            window.click("unpin-ok");
        }
        "save" => {
            message(window, "docs sprint", &["Add to saved"]);
        }
        "unsave" => {
            message(window, "docs sprint", &["Remove from Saved"]);
        }
        "mark-unread" => {
            message(window, "docs sprint", &["Mark unread"]);
        }
        "follow" => {
            message(window, "docs sprint", &["Get notified about"]);
        }
        "unfollow" => {
            // The act before this one follows the thread.
            message(window, "docs sprint", &["Turn off notifications"]);
        }
        "remind" => {
            message(window, "docs sprint", &["Add a reminder", "In 1 hour"]);
        }
        "reply" => {
            thread(window);
            window.write("A reply of mine");
            window.press(Key::Enter);
        }
        "reply-broadcast" => {
            thread(window);
            window.write("A reply for all");
            window.click("broadcast");
            window.press(Key::Enter);
        }
        "draft" => {
            write(window, "Not finished");
            open(window, "random");
            wait(window, 3000);
        }
        "schedule" => {
            // The words of the act before are still there.
            write(window, "");
            window.press_with(Key::Command('a'), ctrl);
            window.write("Later than now");
            let at = crate::times::now() + 86_400;
            window.run(|s, tx| {
                let spot = composer::current(s).expect("a message box");
                composer::schedule(s, &spot, at, tx);
            });
        }
        "command" => {
            write(window, "/shrug fine");
            window.press(Key::Escape);
            window.press(Key::Enter);
        }
        "me-message" => {
            write(window, "/me waves");
            window.press(Key::Escape);
            window.press(Key::Enter);
        }
        "upload" => {
            window.run(|s, tx| {
                let spot = composer::current(s).expect("a message box");
                let file = (
                    "notes.txt".to_owned(),
                    Source::Bytes(b"some notes"[..].into()),
                );
                composer::upload::attach(s, &spot, vec![file], tx);
            });
            window.write("With a file");
            window.press(Key::Enter);
        }
        "share" => {
            message(window, "docs sprint", &["Forward message…"]);
            rest(window);
            window.write("random");
            rest(window);
            window.press(Key::Enter);
            rest(window);
            window.click("forward-ok");
        }
        "search" => {
            window.run(|s, tx| search::open(s, "printer", tx));
        }
        "search-files" => {
            window.run(|s, tx| search::open_files(s, "printer", tx));
        }
        "switcher" => {
            window.press_with(Key::Command('k'), ctrl);
            window.write("wre");
        }
        "threads" => window.run(State::open_threads),
        "activity" => window.run(|s, tx| s.open_tab(Tab::Activity, tx)),
        "dms" => window.run(|s, tx| s.open_tab(Tab::Dms, tx)),
        "files" => window.run(crate::files::open),
        "later" => window.run(|s, _| later::open(s)),
        "profile" => window.run(|s, tx| s.open_profile(&ada, tx)),
        "channel-details" => details_of(window, details::Tab::About),
        "channel-members" => details_of(window, details::Tab::Members),
        "channel-settings" => details_of(window, details::Tab::Settings),
        "mute" | "unmute" => {
            let id = channel("ship")(&window.rt.state);
            menu(window, Target::Channel(id), &["Edit notifications", "Mute"]);
        }
        "away" => window.run(|s, _| s.send(Cmd::SetAway(true))),
        "status" => {
            window.run(profile::open_status);
            rest(window);
            window.write("Out at sea");
            window.click("status-save");
        }
        "pause" => window.run(|s, tx| {
            menus::show(s, notify::pause_rows(s), [0.0; 2], tx);
            menus::pick(s, "For 30 minutes", tx);
        }),
        "create-channel" => {
            window.run(crate::create::open);
            window.write("new-things");
            window.press(Key::Enter);
        }
        "leave" => {
            let id = channel("ship")(&window.rt.state);
            menu(window, Target::Channel(id), &["Leave channel"]);
        }
        "browse" => window.run(directory::open),
        "preference" => window.run(|s, _| settings::set(s, "messages_theme", "dense")),
        "star-file" => star(window, "Starred"),
        "unstar-file" => star(window, "Remove from Starred"),
        "file-section" => {
            star(window, "Create section");
            window.frame();
            window.write("Papers");
            window.press(Key::Enter);
        }
        "rename-file-section" => {
            file_section(window, "Papers", &["Rename section"]);
            window.press_with(Key::Command('a'), ctrl);
            window.write("Drawings");
            window.press(Key::Enter);
        }
        "sort-file-section" => file_section(window, "Drawings", &["Sort by", "A-Z"]),
        "close-file-section" => {
            files(window);
            let id = file_sections::id(&window.rt.state, "Drawings");
            window.run(|s, _| file_sections::toggle(s, &id));
        }
        "delete-file-section" => {
            file_section(window, "Drawings", &["Delete section"]);
            window.click("confirm-ok");
        }
        "org-chart" => window.run(|s, tx| directory::open_org_chart(s, &"U0ME".into(), tx)),
        _ => return None,
    }
    Some(())
}

fn files(window: &mut Window) {
    window.run(|s, tx| s.open_tab(Tab::Files, tx));
    window.until("the files", |s| s.files_page.entry(&LIST.into()).is_some());
    rest(window);
}

/// Picks something from the menu under the star of the first file.
fn star(window: &mut Window, label: &str) {
    files(window);
    window.click(&format!("file-star-{LIST}"));
    window.run(|s, tx| menus::pick(s, label, tx));
}

/// Picks something from the menu of a section of files.
fn file_section(window: &mut Window, name: &str, path: &[&str]) {
    files(window);
    let id = file_sections::id(&window.rt.state, name);
    window.click(&format!("files-more-{id}"));
    window.run(|s, tx| path.iter().for_each(|label| menus::pick(s, label, tx)));
    window.frame();
}

fn details_of(window: &mut Window, tab: details::Tab) {
    window.run(|s, tx| details::open(s, &GENERAL.into(), tab, tx));
}

fn wait(window: &mut Window, ms: u64) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        window.rt.invalidate();
        window.frame();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn rest(window: &mut Window) {
    wait(window, 700);
}

/// Whether this is the ID of somebody in the mock, such as `UADA`.
fn is_person(text: &str) -> bool {
    text.len() > 2 && text.starts_with('U') && text.bytes().all(|c| c.is_ascii_uppercase())
}

fn shape(value: &Value) -> String {
    match value {
        Value::String(text) if is_person(text) => "<user>".to_owned(),
        Value::String(text) => text.clone(),
        Value::Object(fields)
            if !fields.is_empty() && fields.keys().all(|name| is_person(name)) =>
        {
            "{<user>}".to_owned()
        }
        Value::Object(fields) if fields.contains_key("json") => shape(&fields["json"]),
        Value::Object(fields) => {
            let fields: Vec<_> = fields
                .iter()
                .map(|(k, v)| format!("{k}: {}", shape(v)))
                .collect();
            format!("{{{}}}", fields.join(", "))
        }
        Value::Array(items) => {
            // How many there are depends on what the window shows.
            let items: BTreeSet<_> = items.iter().map(shape).collect();
            format!("[{}]", Vec::from_iter(items).join(", "))
        }
        other => other.to_string(),
    }
}

fn add(asked: &mut Asked, request: &Value) {
    let method = request["method"].as_str().unwrap_or_default().to_owned();
    let params = asked.entry(method.clone()).or_default();
    let params_of = request["params"].as_object().into_iter().flatten();
    // The number of a frame on the socket says nothing.
    for (name, value) in
        params_of.filter(|(name, _)| *name != "id" || !method.starts_with("socket"))
    {
        params.entry(name.clone()).or_default().insert(shape(value));
    }
}

/// Ends an act, so that the next one starts in #general.
fn go_back(window: &mut Window) {
    window.run(|s: &mut State, tx: &mut Tx| {
        while s.overlay.is_some() {
            crate::overlay::close(s, tx);
        }
        s.open_pane(None, tx);
        s.open_channel(&GENERAL.into(), tx);
    });
    assert!(matches!(&window.rt.state.page, Page::Channel(_)));
}

fn mock_requests(window: &Window) -> Vec<Value> {
    window.rt.state.mock.as_ref().expect("a mock").requests()
}

/// Does the acts of Slack's record in Ruck, prints what differs, and fails for what [`KNOWN`]
/// does not name. `scripts/compare-requests` runs it.
#[test]
#[ignore = "takes minutes; run scripts/compare-requests after a change of what we send"]
fn requests_are_like_the_ones_of_slacks_client() {
    let slack = std::fs::read_to_string(SLACK).expect("a record");
    let slack: Vec<Value> = serde_json::from_str(&slack).expect("a record");
    // What Slack's client sends at any time.
    let mut all = Asked::new();
    for act in &slack {
        for request in act["requests"].as_array().into_iter().flatten() {
            add(&mut all, request);
        }
    }
    let only = std::env::var("ACTS").unwrap_or_default();
    let mut window = Window::new();
    mock_requests(&window);
    let mut problems = BTreeSet::new();
    let mut unused: BTreeSet<_> = KNOWN.iter().map(|(what, _)| *what).collect();
    let mut problem = |act: &str, what: String| {
        println!("  {what}");
        let end = [" is ", " differs"]
            .iter()
            .filter_map(|end| what.find(end))
            .min();
        let name = &what[..end.unwrap_or(what.len())];
        match KNOWN.iter().find(|(known, _)| name.starts_with(known)) {
            Some((known, _)) => drop(unused.remove(known)),
            None => drop(problems.insert(format!("{act}: {what}"))),
        }
    };
    for act in &slack {
        let name = act["act"].as_str().expect("a name");
        if name == "start" || !only.is_empty() && !only.split(',').any(|one| one == name) {
            continue;
        }
        rest(&mut window);
        mock_requests(&window);
        println!("{name}");
        if self::act(&mut window, name).is_none() {
            println!("  Ruck does not do this here");
            continue;
        }
        rest(&mut window);
        rest(&mut window);
        let (mut ours, mut theirs) = (Asked::new(), Asked::new());
        mock_requests(&window)
            .iter()
            .for_each(|request| add(&mut ours, request));
        let requests = act["requests"].as_array().into_iter().flatten();
        requests.for_each(|request| add(&mut theirs, request));
        for (method, params) in &ours {
            let Some(wanted) = all.get(method) else {
                problem(
                    name,
                    format!("{method} is never asked by Slack: {params:?}"),
                );
                continue;
            };
            // What the same act sends says more than what other acts send.
            let same = theirs.get(method);
            for (param, values) in params {
                let Some(any) = wanted.get(param) else {
                    problem(
                        name,
                        format!("{method}.{param} is never sent by Slack: {values:?}"),
                    );
                    continue;
                };
                let theirs = same.and_then(|same| same.get(param)).unwrap_or(any);
                if theirs.is_disjoint(values) {
                    problem(
                        name,
                        format!("{method}.{param} differs: Ruck {values:?}, Slack {theirs:?}"),
                    );
                }
            }
            for (param, values) in same.into_iter().flatten() {
                if !params.contains_key(param) {
                    problem(
                        name,
                        format!("{method}.{param} is missing: Slack {values:?}"),
                    );
                }
            }
        }
        for method in theirs.keys().filter(|method| !ours.contains_key(*method)) {
            println!("  (only Slack asks {method})");
        }
        go_back(&mut window);
    }
    let problems: Vec<_> = problems.into_iter().collect();
    assert!(
        problems.is_empty(),
        "new differences:\n{}",
        problems.join("\n")
    );
    assert!(
        !only.is_empty() || unused.is_empty(),
        "these differences are gone, so KNOWN can let go of them: {unused:?}"
    );
}

/// The start of a window on a mock, with every request it made until it rests.
fn start(organization: bool) -> (Window, Mock, Vec<Value>) {
    let mock = Mock::start(&taut_mock::Options {
        chatter: false,
        enterprise: organization,
        ..taut_mock::Options::default()
    })
    .expect("a mock");
    mock.requests();
    let mut session = crate::connection::test_session(&mock);
    // Then only the token of the organization is there, and nothing can be asked with another one.
    session.workspace = None;
    if organization {
        // A bound session, which ends at the first request without a proof.
        let link = magic::Link::find(&mock.sign_in_link()).expect("a link");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let got = runtime.block_on(magic::exchange(&link, Some(&mock.url())));
        session = got.expect("a session").sessions.remove(0);
        session.workspace = None;
        mock.requests();
    }
    let mut window = Window::with_session(session);
    rest(&mut window);
    rest(&mut window);
    let asked = mock.requests();
    (window, mock, asked)
}

#[test]
fn the_start_asks_for_less_than_the_one_of_slacks_client() {
    let slack = std::fs::read_to_string(SLACK).expect("a record");
    let slack: Vec<Value> = serde_json::from_str(&slack).expect("a record");
    let slack = slack.iter().find(|act| act["act"] == "start");
    // The record has each request once, so Slack's client sends at least this many.
    let slack = slack.expect("a start")["requests"].as_array().map(Vec::len);
    let slack = slack.expect("requests");
    for organization in [false, true] {
        let (_window, _mock, asked) = start(organization);
        let mut count = BTreeMap::<&str, u32>::new();
        for request in &asked {
            *count
                .entry(request["method"].as_str().unwrap_or_default())
                .or_default() += 1;
        }
        println!("Ruck {}, Slack at least {slack}: {count:?}", asked.len());
        assert!(asked.len() < slack, "{count:?}");
        // One for each kind of thing. More of the same method is a sign of a loop.
        assert!(count.values().all(|times| *times <= 4), "{count:?}");
    }
}

/// Does all acts in an organization whose token cannot use what [`taut_mock`] refuses it.
#[test]
#[ignore = "takes minutes; run it after a change of what we send"]
fn no_act_needs_what_an_organization_refuses() {
    let slack = std::fs::read_to_string(SLACK).expect("a record");
    let slack: Vec<Value> = serde_json::from_str(&slack).expect("a record");
    let only = std::env::var("ACTS").unwrap_or_default();
    let (mut window, mock, _) = start(true);
    for act in &slack {
        let name = act["act"].as_str().expect("a name");
        if name == "start" || !only.is_empty() && !only.split(',').any(|one| one == name) {
            continue;
        }
        rest(&mut window);
        self::act(&mut window, name);
        rest(&mut window);
        rest(&mut window);
        let refused = taut_slack::report::problems();
        println!("{name}: {refused:?}");
        go_back(&mut window);
    }
    let refused = taut_slack::report::problems();
    let refused = refused.iter().filter(|p| p.code.ends_with("_restricted"));
    assert_eq!(refused.map(|p| &*p.what).collect::<Vec<_>>(), [""; 0]);
    assert_eq!(mock.ended_sessions(), [""; 0]);
}

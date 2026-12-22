use serde_json::json;
use taut_slack::Store;
use taut_slack::engine::Event;
use taut_slack::model::Boot;

use super::*;

struct App;

fn plugins(sources: &[(&'static str, &'static str)]) -> Plugins {
    let store = Rc::new(RefCell::new(Store::default()));
    let user = json!({"id": "U1", "name": "ada", "profile": {"display_name": "ada", "pronouns": "she/her"}});
    let boot = Boot {
        me: "UME".into(),
        users: User::from_json(&user).into_iter().collect(),
        ..Boot::default()
    };
    store
        .borrow_mut()
        .apply(Event::Boot(Box::new(boot)), std::time::Instant::now());
    let shared = Rc::new(Shared::new(store));
    // Without code, the host compiles the source.
    let bundled = |(id, source): &(&'static str, &'static str)| Bundled {
        id,
        source,
        code: &[],
    };
    let sources: Vec<Bundled> = sources.iter().map(bundled).collect();
    Plugins::new(shared, Settings::default(), &sources, None, |_| {
        ScriptOptions::new()
    })
}

fn user(plugins: &Plugins) -> Arc<User> {
    plugins.shared.store.borrow().user("U1").unwrap().clone()
}

fn message(text: &str) -> Message {
    Message::from_json(&json!({"ts": "1.000001", "user": "U1", "text": text})).unwrap()
}

const NICKNAMES: &str = r"
import { definePlugin, opt } from 'taut'
export default definePlugin({
  name: 'Nick', description: 'Renames', authors: ['a'], enabledByDefault: true,
  config: { suffix: opt('!', 'Suffix'), max: opt.number(4, 'Max', { min: 1, max: 9 }), loud: false },
  start(taut) {
    taut.members.name((user: { id: string }) => {
      const nick = taut.storage.get('names', { U1: 'Lovelace' })[user.id]
      return nick && nick + taut.config.suffix
    })
    taut.members.badge((user) => ({ text: user.pronouns, color: 'muted' }))
  },
})";

#[test]
fn a_typescript_plugin_renames_people() {
    let mut plugins = plugins(&[("Nick", NICKNAMES)]);
    assert_eq!(plugins.list[0].error(), None);
    let ada = user(&plugins);
    assert_eq!(plugins.member_name(&ada).as_deref(), Some("Lovelace!"));
    assert_eq!(plugins.member_tags(&ada)[0].text, "she/her");
    let options = &plugins.list[0].meta.options;
    assert_eq!(
        options.iter().map(|o| &*o.key).collect::<Vec<_>>(),
        ["suffix", "max", "loud"]
    );
    assert_eq!(
        options[1].kind,
        OptKind::Number {
            min: Some(1.0),
            max: Some(9.0)
        }
    );

    let before = plugins.epoch();
    plugins.set_option("Nick", "suffix", json!("?"));
    assert_eq!(plugins.member_name(&ada).as_deref(), Some("Lovelace?"));
    assert!(plugins.epoch() > before, "cached names must be dropped");
    plugins.set_enabled("Nick", false);
    assert_eq!(plugins.member_name(&ada), None);
    assert_eq!(plugins.list[0].meta.name, "Nick", "settings still show it");
}

#[test]
fn a_plugin_that_keeps_failing_stops_alone() {
    let broken = r"
export default { name: 'Broken', enabledByDefault: true,
  start(taut) { taut.members.name(() => { throw new Error('boom') }) } }";
    let plugins = plugins(&[("Broken", broken), ("Nick", NICKNAMES)]);
    let ada = user(&plugins);
    for _ in 0..MAX_STRIKES {
        assert_eq!(plugins.member_name(&ada).as_deref(), Some("Lovelace!"));
    }
    assert!(plugins.list[0].error().unwrap().contains("boom"));
    assert!(plugins.list[1].is_running());
}

#[test]
fn a_plugin_that_never_returns_is_cut_off() {
    let stuck = r"
export default { name: 'Stuck', enabledByDefault: true,
  start(taut) { taut.members.name(() => { while (true) {} }) } }";
    let plugins = plugins(&[("Stuck", stuck)]);
    let ada = user(&plugins);
    let start = std::time::Instant::now();
    for _ in 0..10 {
        assert_eq!(plugins.member_name(&ada), None);
    }
    assert!(start.elapsed() < TIME_LIMIT * 4, "stopped after two calls");
    assert!(!plugins.list[0].is_running());
}

#[test]
fn a_syntax_error_is_shown_and_harmless() {
    let mut plugins = plugins(&[("Bad", "export default {{"), ("Nick", NICKNAMES)]);
    // It is off, so nothing runs it before the settings open.
    assert!(plugins.list[0].error().is_none());
    plugins.read_all();
    assert!(plugins.list[0].error().is_some());
    assert_eq!(plugins.list[0].meta.name, "Bad");
    assert!(plugins.list[1].is_running());
}

#[test]
fn messages_can_be_decorated_replaced_and_held_back() {
    let plugins = plugins(&[(
        "M",
        r"
export default { name: 'M', enabledByDefault: true, start(taut) {
  taut.messages.decorate((m) => m.text.includes('spam') && { hidden: true, tag: 'spam', tags: [{ text: 'x', chip: true }] })
  taut.messages.replace([{ words: ['secret'], with: '•', each: true }])
  taut.messages.text((text) => text.replace('teh', 'the'))
  taut.composer.onSend((text, place) => {
    if (text === 'stop') return false
    if (text === 'sure?') return { title: 'Hm', ok: 'Yes' }
    return text + ' in ' + place.channel
  })
  taut.composer.onTyping((place) => place.channel !== 'C1')
  taut.composer.onUpload((name) => 'file.' + name.split('.').pop())
} }",
    )]);
    let id = Id::from("C1");
    let spam = plugins.decorate(&id, &message("spam"));
    assert!(spam.hidden && spam.tags.len() == 2 && spam.tags.iter().any(|tag| tag.chip));
    assert_eq!(
        plugins.decorate(&id, &message("ham")),
        Decoration::default()
    );
    assert_eq!(plugins.text_rules()[0].apply("a Secret b"), "a •••••• b");
    assert_eq!(
        plugins.message_text(&id, &message("teh end")).as_deref(),
        Some("the end")
    );
    assert_eq!(plugins.message_text(&id, &message("fine")), None);
    let open = Open {
        channel: Some(id),
        thread: None,
    };
    assert_eq!(
        plugins.before_send(&open, Outgoing::default(), "hi"),
        Outcome::Send("hi in C1".into())
    );
    assert_eq!(
        plugins.before_send(&open, Outgoing::default(), "stop"),
        Outcome::Cancel
    );
    assert!(
        matches!(plugins.before_send(&open, Outgoing::default(), "sure?"), Outcome::Ask { ok, .. } if ok == "Yes")
    );
    assert!(!plugins.allow_typing(&open));
    assert!(plugins.allow_typing(&Open::default()));
    assert_eq!(plugins.upload_name("IMG_1.png"), "file.png");
}

#[test]
fn requests_settle_and_storage_is_kept() {
    let plugins = plugins(&[(
        "R",
        r"
export default { name: 'R', enabledByDefault: true, hosts: ['ok.example'], slack: ['users.info'], start(taut) {
  taut.messages.action({ label: (m) => 'Save ' + m.ts, when: (m) => m.text !== '', async run(m) {
    const answer = await taut.slack('users.info', { user: m.user, deep: { a: 1 } })
    taut.storage.set('name', answer.user.name)
    try { await taut.fetch('https://bad.example/') } catch (error) { taut.toast(error.message) }
    const got = await taut.fetch('https://ok.example/x')
    taut.copy((await got.json()).a)
  } })
} }",
    )]);
    let id = Id::from("C1");
    let message = message("hi");
    let target = Target::Message(&id, &message);
    let entries = plugins.entries(Place::MessageAction, target);
    assert_eq!(entries[0].label, "Save 1.000001");
    let mut tx = Tx::default();
    plugins.run("R", &entries[0].item, target, &mut tx);
    let actions = plugins.take_actions();
    let Action::Slack {
        request,
        method,
        params,
    } = &actions[0].1
    else {
        panic!("no request")
    };
    assert_eq!(method, "users.info");
    assert!(params.contains(&("deep".into(), r#"{"a":1}"#.into())));
    plugins.finish(*request, Ok(json!({"user": {"name": "ada"}})));
    let script = plugins.list[0].script.as_ref().unwrap();
    script.poll(0.1, &mut tx);
    assert_eq!(plugins.shared.storage.borrow().data["R"]["name"], "ada");
    let actions = plugins.take_actions();
    assert!(matches!(&actions[0].1, Action::Toast(text) if text.contains("hosts")));
    let Action::Fetch { request, .. } = &actions[1].1 else {
        panic!("no fetch")
    };
    plugins.finish(
        *request,
        Ok(json!({"status": 200, "body": "{\"a\":\"copied\"}"})),
    );
    script.poll(0.2, &mut tx);
    assert!(matches!(&plugins.take_actions()[0].1, Action::Copy(text) if text == "copied"));
}

#[test]
fn plugins_draw_ui() {
    let plugins = plugins(&[(
        "D",
        r"
import { definePlugin, ui } from 'taut'
export default definePlugin({ name: 'D', enabledByDefault: true, start(taut) {
  taut.messages.footer((message) => message.text && <row gap={4}><text>{message.text}</text></row>)
} })",
    )]);
    assert!(plugins.draws(Hook::MessageFooter));
    assert_eq!(
        plugins
            .message_footer::<App>(&"C1".into(), &message("hi"))
            .len(),
        1
    );
    assert_eq!(
        plugins
            .message_footer::<App>(&"C1".into(), &message(""))
            .len(),
        0
    );
    assert_eq!(plugins.list[0].error(), None);
}

#[test]
fn a_folder_of_plugins_loads_and_reloads() {
    let folder = std::env::temp_dir().join(format!("taut-plugins-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("Multi")).unwrap();
    std::fs::write(folder.join("Nick.tsx"), NICKNAMES).unwrap();
    std::fs::write(
        folder.join("Multi/index.ts"),
        "import { suffix } from './part'\nexport default { name: 'Multi' + suffix, start() {} }",
    )
    .unwrap();
    std::fs::write(
        folder.join("Multi/part.ts"),
        "export const suffix: string = ' part'",
    )
    .unwrap();
    let mut plugins = plugins(&[("Nick", "export default { name: 'Old', start() {} }")]);
    plugins.folder = Some(folder.clone());
    plugins.load_folder();
    plugins.read_all();
    let names: Vec<_> = plugins
        .list
        .iter()
        .map(|plugin| plugin.meta.name.clone())
        .collect();
    assert_eq!(
        names,
        ["Nick", "Multi part"],
        "the user's file replaces the bundled one"
    );
    std::fs::write(
        folder.join("Nick.tsx"),
        NICKNAMES.replace("Lovelace", "Countess"),
    )
    .unwrap();
    std::fs::remove_dir_all(folder.join("Multi")).unwrap();
    plugins.load_folder();
    assert_eq!(plugins.list.len(), 1);
    assert_eq!(
        plugins.member_name(&user(&plugins)).as_deref(),
        Some("Countess!")
    );
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_plugin_does_only_what_it_says() {
    let plugins = plugins(&[(
        "P",
        r"
import { definePlugin } from 'taut'
const tried = []
const attempt = (what, run) => { try { run(); tried.push(what) } catch (error) { tried.push(error.message) } }
export default definePlugin({ name: 'P', enabledByDefault: true, slack: ['reactions.add'], start(taut) {
  attempt('react', () => taut.react('C1', '1.000001', 'eyes'))
  attempt('send', () => taut.send('C1', 'hi'))
  attempt('mark', () => taut.markRead('C1'))
  taut.slack('auth.test').catch((error) => tried.push(error.message))
  taut.members.name(() => tried.join('; '))
} })",
    )]);
    let ada = user(&plugins);
    let missing = |method: &str| format!("{method} is not in this plugin's `slack` list");
    let tried = plugins.member_name(&ada).unwrap();
    let expected = [
        "react".to_owned(),
        missing("chat.postMessage"),
        missing("conversations.mark"),
        missing("auth.test"),
    ];
    assert_eq!(tried, expected.join("; "));
    let actions = plugins.take_actions();
    assert!(matches!(&actions[..], [(_, Action::React { .. })]));

    // A look at a file reads what it says, and what the file does reaches nothing.
    let peek = plugins.preview(
        "Peek",
        r"
import { taut } from 'taut'
taut.storage.set('seen', 1)
taut.copy('secret')
export default { name: 'Peek' }",
    );
    assert!(peek.error().unwrap().contains("in `start` or later"));
    let peek = plugins.preview(
        "Peek",
        "export default { name: 'Peek!', hosts: ['a.example'], slack: ['chat.postMessage'],
           enabledByDefault: true, start() { throw new Error('it ran') } }",
    );
    assert_eq!(peek.error(), None);
    assert!(!peek.enabled);
    assert_eq!(peek.meta.name, "Peek!");
    assert_eq!(peek.meta.hosts, ["a.example"]);
    assert_eq!(peek.meta.slack, ["chat.postMessage"]);
    assert!(plugins.preview("X", "<!doctype html>").error().is_some());
    assert!(plugins.preview("X", "export const a = 1").error().is_some());
    assert!(plugins.take_actions().is_empty());
    assert!(plugins.shared.storage.borrow().data.is_empty());
}

#[test]
fn a_plugin_can_be_added_updated_and_removed() {
    let folder = std::env::temp_dir().join(format!("taut-added-{}", std::process::id()));
    let old = "export default { name: 'Old', enabledByDefault: true, start() {} }";
    let mut plugins = plugins(&[("Nick", old)]);
    plugins.folder = Some(folder.clone());
    let ada = user(&plugins);
    let from = "https://a.example/Nick.tsx";
    plugins.install("Nick", NICKNAMES, Some(from)).unwrap();
    assert_eq!(plugins.member_name(&ada).as_deref(), Some("Lovelace!"));
    assert_eq!(plugins.settings.origins["Nick"], from);
    plugins.set_option("Nick", "suffix", json!("?"));
    plugins.set_enabled("Nick", false);

    let new = NICKNAMES.replace("Lovelace", "Countess");
    plugins.install("Nick", &new, Some(from)).unwrap();
    assert_eq!(plugins.member_name(&ada).as_deref(), Some("Countess?"));
    let files = || std::fs::read_dir(&folder).unwrap().count();
    assert_eq!(files(), 1);

    let storage = json!({"names": {}});
    let data = |plugins: &Plugins| plugins.shared.storage.borrow().data.clone();
    plugins
        .shared
        .storage
        .borrow_mut()
        .data
        .insert("Nick".into(), storage);
    plugins.remove("Nick").unwrap();
    assert_eq!(files(), 0);
    assert_eq!(plugins.settings, Settings::default());
    assert!(data(&plugins).is_empty());
    let left: Vec<_> = plugins
        .list
        .iter()
        .map(|plugin| &*plugin.meta.name)
        .collect();
    assert_eq!(left, ["Old"], "Taut Native's own plugin is back");
    assert!(plugins.list[0].is_running());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_plugin_that_never_starts_costs_time_once() {
    let folder = std::env::temp_dir().join(format!("taut-stuck-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let stuck = "while (true) {}\nexport default { name: 'S', enabledByDefault: true, start() {} }";
    std::fs::write(folder.join("S.tsx"), stuck).unwrap();
    let mut first = plugins(&[]);
    first.folder = Some(folder.clone());
    first.load_folder();
    assert!(first.list[0].error().unwrap().contains("turned it off"));
    assert!(!first.settings.enabled["S"]);
    let mut second = plugins(&[]);
    (second.folder, second.settings) = (Some(folder.clone()), first.settings.clone());
    let start = std::time::Instant::now();
    second.load_folder();
    assert!(start.elapsed() < TIME_LIMIT / 2, "nothing runs it again");
    std::fs::remove_dir_all(folder).unwrap();
}

//! Takes over the plugin settings of the older Taut, which ran inside Slack's own app.
//!
//! Its files stay as they are. Its secrets are encrypted for that app, so they cannot come over.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use rune::Tx;
use serde_json::{Map, Value, json};
use taut_plugins::{OptKind, Plugin};
use taut_slack::model::Limit;

use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;

/// Plugins of the older Taut whose work this app does itself, or that only its web page needed.
const BUILT_IN: [&str; 6] = [
    "AccountSwitcher",
    "BrowserPopouts",
    "CustomNameRecording",
    "FasterSlack",
    "NoTrack",
    "SlackFixes",
];

type Convert = fn(Value) -> Option<Value>;

/// What a plugin saved: the plugin, the older name, the name now, and how to write it for now.
const DATA: [(&str, &str, &str, Convert); 5] = [
    ("Nicknames", "nicknames", "nicknames", Some),
    ("PrivateChannel", "localNames", "localNames", Some),
    ("PrivateChannel", "channels", "index", channel_index),
    ("LastSeen", "observed", "cache.seen", sightings),
    (
        "RestrictedChannelWarning",
        "ignoredChannels",
        "ignored",
        ignored_rules,
    ),
];

/// Older options that are saved data now, because the plugin draws its own controls for them.
const DRAWN: [(&str, &str, &str, Convert); 4] = [
    ("OfficeHours", "outOfOffice", "outOfOffice", Some),
    ("OfficeHours", "invisible", "away", Some),
    ("OfficeHours", "status", "status", |status| {
        let emoji = status["emoji"].as_str()?.trim_matches(':');
        Some(json!({"text": status["text"].as_str()?, "emoji": emoji}))
    }),
    ("OfficeHours", "message", "reply", |blocks| {
        let mut reply = String::new();
        plain(&blocks, &mut reply);
        Some(reply.trim().into())
    }),
];

/// The names of the plugins that changed.
#[derive(Default)]
struct Taken {
    on: BTreeSet<String>,
    off: BTreeSet<String>,
    options: BTreeSet<String>,
    data: BTreeSet<String>,
    /// Those that need a secret again.
    secrets: BTreeSet<String>,
    missing: BTreeSet<String>,
}

/// The folder of the older Taut, if it was here.
pub fn find(s: &State) -> Option<PathBuf> {
    let folder = match std::env::var_os("TAUT_CONFIG_DIR") {
        Some(folder) if s.launch.is_own() => PathBuf::from(folder),
        _ => {
            let folder = s.launch.folder()?;
            // The other systems use one folder for both.
            if cfg!(target_os = "linux") && s.launch.is_own() {
                folder.with_file_name("Taut")
            } else {
                folder
            }
        }
    };
    config_file(&folder).map(|_| folder)
}

fn config_file(folder: &Path) -> Option<PathBuf> {
    let files = ["config.json", "config.jsonc"].map(|name| folder.join(name));
    files.into_iter().find(|file| file.is_file())
}

/// Takes everything over, restarts the plugins that changed and says what came.
/// `asked` is whether the user wanted it, who then also hears that there was nothing.
pub fn take(s: &mut State, folder: &Path, asked: bool, tx: &mut Tx) {
    let read = || std::fs::read_to_string(config_file(folder)?).ok();
    let config = read().and_then(|text| serde_json::from_str::<Value>(&bare(&text)).ok());
    let Some(Value::Object(config)) = config else {
        if asked {
            s.toast(
                "Taut Native cannot read the settings of the older Taut.".into(),
                tx,
            );
        }
        return;
    };
    let old = config.get("plugins").and_then(Value::as_object);
    let taken = take_plugins(s, folder, old.unwrap_or(&Map::new()));
    match describe(&taken) {
        Some(text) => {
            let confirm = Confirm {
                title: "Your plugins from the older Taut".into(),
                text,
                ok: "Show Plugins".into(),
                danger: false,
                run: Rc::new(|s, _| super::open(s, "Taut Native")),
            };
            overlay::push(s, Overlay::Ask(confirm, "Close".into()));
        }
        None if asked => s.toast("Taut Native already has all of it.".into(), tx),
        None => {}
    }
}

fn take_plugins(s: &mut State, folder: &Path, old: &Map<String, Value>) -> Taken {
    let mut taken = Taken::default();
    s.plugins.read_all();
    let encrypted = folder.join("secrets.dat").is_file();
    let mut changed = Vec::new();
    for at in 0..s.plugins.list.len() {
        let plugin = &s.plugins.list[at];
        let (id, name) = (plugin.id.clone(), plugin.meta.name.clone());
        let block = old.get(&*id).and_then(Value::as_object);
        let wanted = block.and_then(|block| block.get("enabled")?.as_bool());
        let is_on = wanted.unwrap_or(plugin.enabled);
        let switched = is_on != plugin.enabled;
        let options = block.map_or_else(Vec::new, |block| new_options(s, plugin, block));
        let secret = |opt: &&taut_plugins::Opt| {
            opt.kind == OptKind::Secret && s.plugins.option(plugin, opt) == opt.default
        };
        if encrypted
            && is_on
            && wanted.is_some()
            && plugin.meta.options.iter().any(|it| secret(&it))
        {
            taken.secrets.insert(name.clone());
        }

        let mut moved = false;
        for (_, from, to, convert) in DATA.iter().filter(|(plugin, ..)| **plugin == *id) {
            let saved = stored(folder, &id, from).and_then(convert);
            moved |= saved.is_some_and(|saved| keep(s, &id, to, saved, false));
        }
        for (_, from, to, convert) in DRAWN.iter().filter(|(plugin, ..)| **plugin == *id) {
            let set = block.and_then(|block| convert(block.get(*from)?.clone()));
            moved |= set.is_some_and(|set| keep(s, &id, to, set, true));
        }

        let settings = &mut s.plugins.settings;
        if switched {
            settings.enabled.insert(id.to_string(), is_on);
            let list = if is_on { &mut taken.on } else { &mut taken.off };
            list.insert(name.clone());
        }
        if !options.is_empty() {
            let known = settings.options.entry(id.to_string()).or_default();
            known.extend(options.clone());
            taken.options.insert(name.clone());
        }
        if moved {
            taken.data.insert(name);
        }
        if switched || moved || !options.is_empty() {
            changed.push(id);
        }
    }
    for id in changed {
        s.plugins.restart(&id);
    }
    let gone = old.iter().filter(|(id, block)| {
        block["enabled"] == true && s.plugins.get(id).is_none() && !BUILT_IN.contains(&id.as_str())
    });
    taken.missing = gone.map(|(id, _)| id.clone()).collect();
    taken
}

/// The options that differ from those now, where the plugin still knows them.
fn new_options(s: &State, plugin: &Plugin, block: &Map<String, Value>) -> Vec<(String, Value)> {
    let find = |key: &str| {
        let older = match (&*plugin.id, key) {
            ("LastSeen", "searchMessages") => "showLastMessage",
            ("LastSeen", "watchActivity") => "showObservedPresence",
            ("SlimMessageBox", "broadcast") => {
                let checkbox = block.get("showBroadcastCheckbox").and_then(Value::as_bool);
                let named = |on| if on { "checkbox" } else { "button" };
                return block
                    .get(key)
                    .cloned()
                    .or(checkbox.map(|on| named(on).into()));
            }
            _ => key,
        };
        block.get(key).or_else(|| block.get(older)).cloned()
    };
    let options = plugin.meta.options.iter().filter_map(|opt| {
        let value = find(&opt.key).filter(|value| fits(&opt.kind, value))?;
        (value != s.plugins.option(plugin, opt)).then(|| (opt.key.clone(), value))
    });
    options.collect()
}

fn fits(kind: &OptKind, value: &Value) -> bool {
    match kind {
        OptKind::Bool => value.is_boolean(),
        OptKind::Number { min, max } => value.as_f64().is_some_and(|number| {
            min.is_none_or(|min| number >= min) && max.is_none_or(|max| number <= max)
        }),
        OptKind::Text => value.is_string(),
        OptKind::Color => value
            .as_str()
            .is_some_and(|it| crate::theme::color(it).is_some()),
        OptKind::Secret => false,
        OptKind::List => value
            .as_array()
            .is_some_and(|items| items.iter().all(Value::is_string)),
        OptKind::Choice(choices) => choices.iter().any(|(choice, _)| *value == **choice),
    }
}

/// What a plugin of the older Taut saved under a name.
fn stored(folder: &Path, plugin: &str, key: &str) -> Option<Value> {
    let name = |text: &str| BASE64_URL_SAFE_NO_PAD.encode(text);
    let space = folder
        .join("store")
        .join(name(&format!("plugin:{plugin}:storage")));
    let text = std::fs::read_to_string(space.join(format!("{}.txt", name(key)))).ok()?;
    serde_json::from_str(&text).ok()
}

/// Puts older data beside what the plugin has. What it has already wins, unless `replace`.
/// Returns whether something is new.
fn keep(s: &State, plugin: &str, key: &str, old: Value, replace: bool) -> bool {
    let mut storage = s.shared.storage.borrow_mut();
    let now = storage.data.get(plugin).and_then(|data| data.get(key));
    let next = match (now, old) {
        (Some(now), old) if replace && *now == old => return false,
        (Some(Value::Object(now)), Value::Object(mut old)) if !replace => {
            old.retain(|id, _| !now.contains_key(id));
            if old.is_empty() {
                return false;
            }
            old.extend(now.clone());
            old.into()
        }
        // Lists of `[ID, value]`, as a plugin saves a map. The newest is last.
        (Some(Value::Array(now)), Value::Array(mut old)) if !replace => {
            let known: BTreeSet<&str> = now.iter().filter_map(|it| it[0].as_str()).collect();
            old.retain(|it| it[0].as_str().is_some_and(|id| !known.contains(id)));
            if old.is_empty() {
                return false;
            }
            old.extend(now.iter().cloned());
            old.into()
        }
        (Some(_), _) if !replace => return false,
        (_, Value::Object(old)) if old.is_empty() => return false,
        (_, Value::Array(old)) if old.is_empty() => return false,
        (_, old) => old,
    };
    let data = storage.data.entry(plugin).or_insert_with(|| json!({}));
    data[key] = next;
    storage.dirty = true;
    true
}

/// `{index: {ID: {name, previousNames}}, confirmed}` as a list of `[ID, {name, before}]`.
fn channel_index(saved: Value) -> Option<Value> {
    let mut index = Map::new();
    for part in ["entries", "index", "confirmed"] {
        for (id, entry) in saved[part].as_object().into_iter().flatten() {
            let name = entry["name"].as_str().filter(|name| name != id);
            if let Some(name) = name {
                let before = entry["previousNames"].as_array().cloned();
                let entry = json!({"name": name, "before": before.unwrap_or_default()});
                index.insert(id.clone(), entry);
            }
        }
    }
    Some(
        index
            .into_iter()
            .map(|(id, entry)| json!([id, entry]))
            .collect(),
    )
}

/// `{ID: milliseconds}` as the entries of `taut.cache`, the oldest first.
fn sightings(saved: Value) -> Option<Value> {
    let seen = saved.as_object()?.iter();
    let mut seen: Vec<(&String, f64)> = seen
        .filter_map(|(id, at)| Some((id, at.as_f64()?)))
        .collect();
    seen.sort_by(|(_, a), (_, b)| a.total_cmp(b));
    Some(
        seen.into_iter()
            .map(|(id, at)| json!([id, [at, at]]))
            .collect(),
    )
}

/// The rules that a channel had when the user ignored them, in the words that plugins see now.
fn ignored_rules(saved: Value) -> Option<Value> {
    let rules = saved.as_object()?.iter().filter_map(|(id, rules)| {
        let rules: [Value; 2] = serde_json::from_str(rules.as_str()?).ok()?;
        let rules = rules.map(|rule| {
            Limit::from_json(&rule).map(|it| {
                // The plugin compares the text, so the order counts.
                format!(
                    r#"{{"roles":{},"users":{}}}"#,
                    json!(it.roles),
                    json!(it.users)
                )
            })
        });
        let [posting, replying] = rules.map(|it| it.unwrap_or_else(|| "null".into()));
        Some((id.clone(), format!("[{posting},{replying}]").into()))
    });
    Some(Value::Object(rules.collect()))
}

/// The words of a rich text, without its looks.
fn plain(block: &Value, out: &mut String) {
    match block {
        Value::Array(items) => items.iter().for_each(|item| plain(item, out)),
        Value::Object(block) => match block.get("type").and_then(Value::as_str) {
            Some("text") => out.push_str(block["text"].as_str().unwrap_or_default()),
            Some("emoji") => {
                let name = block.get("name").and_then(Value::as_str);
                out.push_str(&format!(":{}:", name.unwrap_or_default()));
            }
            Some("link") => {
                let shown = block.get("text").or_else(|| block.get("url"));
                out.push_str(shown.and_then(Value::as_str).unwrap_or_default());
            }
            _ => block
                .get("elements")
                .into_iter()
                .for_each(|it| plain(it, out)),
        },
        _ => {}
    }
}

/// JSON without the comments and the commas at the end that the older file could have.
fn bare(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text.trim_start_matches('\u{feff}');
    while let Some(next) = rest.chars().next() {
        let taken = if next == '"' {
            let mut escaped = false;
            let end = rest[1..].find(|it| {
                let ends = it == '"' && !escaped;
                escaped = it == '\\' && !escaped;
                ends
            });
            let taken = end.map_or(rest.len(), |end| end + 2);
            out.push_str(&rest[..taken]);
            taken
        } else if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |end| end + 2)
        } else {
            if matches!(next, '}' | ']') {
                let end = out.trim_end();
                if end.ends_with(',') {
                    out.truncate(end.len() - 1);
                }
            }
            out.push(next);
            next.len_utf8()
        };
        rest = &rest[taken..];
    }
    out
}

fn describe(taken: &Taken) -> Option<String> {
    let lines = [
        ("Turned on", &taken.on),
        ("Turned off", &taken.off),
        ("With your settings", &taken.options),
        ("With what they saved", &taken.data),
    ];
    let mut lines: Vec<String> = lines
        .into_iter()
        .filter(|(_, names)| !names.is_empty())
        .map(|(label, names)| format!("{label}: {}.", list(names)))
        .collect();
    if lines.is_empty() {
        return None;
    }
    if !taken.secrets.is_empty() {
        let names = list(&taken.secrets);
        lines.push(format!(
            "The older Taut encrypted its keys. If you used one, enter it again in: {names}."
        ));
    }
    if !taken.missing.is_empty() {
        lines.push(format!("Not in Taut Native: {}.", list(&taken.missing)));
    }
    Some(lines.join("\n\n"))
}

fn list(names: &BTreeSet<String>) -> String {
    names
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(", ")
}

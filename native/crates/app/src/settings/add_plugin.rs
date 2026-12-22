//! Adds a plugin from a file or from the web, and updates one. The user sees what the plugin may do
//! before it runs.

use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc;

use reqwest::Url;
use rune::{El, FileDialogOptions, TextEdit, Tx, col, el, row, text};
use taut_plugins::{Meta, Origin, Plugin};
use taut_slack::client::Fetch;

use super::{heading, words};
use crate::icons::Icon;
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The largest plugin of Taut has 40 KB.
const MOST: usize = 1 << 20;
/// More lines than this do not fit on a page that people read.
const LINES: usize = 400;

/// The page, while it is open.
#[derive(Default)]
pub struct Ui {
    address: TextEdit,
    step: Step,
    error: Option<String>,
}

#[derive(Default)]
enum Step {
    #[default]
    Ask,
    Loading(Source, mpsc::Receiver<Result<String, String>>),
    Review(Box<Review>),
}

struct Review {
    /// It only told about itself. It does not run.
    plugin: Plugin,
    /// Its address on the web.
    origin: Option<String>,
    shows_code: bool,
}

/// Where a plugin is on the web.
#[derive(Clone, Debug, PartialEq)]
struct Source {
    /// The ID of the plugin that gets a new version. Else the name of the file says it.
    id: Option<String>,
    name: String,
    url: String,
    /// The hosts that may answer.
    hosts: Vec<String>,
}

impl Source {
    /// Reads what the user wrote. A page of GitHub leads to its file.
    fn parse(address: &str) -> Option<Self> {
        let address = address.trim();
        let full = if address.contains("://") {
            address.to_owned()
        } else {
            format!("https://{address}")
        };
        let mut url = Url::parse(&full).ok()?;
        let host = url.host_str()?.to_owned();
        let here = matches!(host.as_str(), "localhost" | "127.0.0.1");
        if url.scheme() != "https" && !(url.scheme() == "http" && here) {
            return None;
        }
        let parts: Vec<String> = url.path_segments()?.map(str::to_owned).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let mut hosts = vec![host.clone()];
        match (host.as_str(), &parts[..]) {
            ("github.com", [owner, repo, "blob" | "raw", file @ ..]) => {
                let path = format!("{owner}/{repo}/{}", file.join("/"));
                url = Url::parse("https://raw.githubusercontent.com").ok()?;
                url.set_path(&path);
                hosts = vec!["raw.githubusercontent.com".to_owned()];
            }
            ("gist.github.com", [owner, gist]) => {
                url.set_path(&format!("{owner}/{gist}/raw"));
                hosts.push("gist.githubusercontent.com".to_owned());
            }
            _ => {}
        }
        Some(Self {
            id: None,
            name: (*parts.last()?).to_owned(),
            url: url.into(),
            hosts,
        })
    }
}

/// `My Plugin.tsx` as `MyPlugin`, which is safe as the name of a file.
fn id_of(name: &str) -> String {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let safe = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    let id: String = stem.chars().filter(safe).take(60).collect();
    // The plugin folder leaves out files that start with this.
    id.trim_start_matches('_').to_owned()
}

fn go(s: &mut State, ui: Option<Ui>) {
    s.settings.plugins.adding = ui;
}

pub fn open(s: &mut State, tx: &mut Tx) {
    if s.plugins.folder().is_none() {
        return s.toast(super::plugins::NO_FOLDER.into(), tx);
    }
    tx.instant();
    go(s, Some(Ui::default()));
    tx.focus_when_shown("plugin-address", false);
}

/// Goes back to the question, with the reason.
fn fail(s: &mut State, error: String) {
    if let Some(ui) = &mut s.settings.plugins.adding {
        ui.step = Step::Ask;
        ui.error = Some(error);
    }
}

fn pick(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a plugin".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, _| match answer {
        Ok(paths) => {
            if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                read(s, &path);
            }
        }
        Err(error) => fail(s, format!("The file picker did not open: {error}")),
    });
}

pub(super) fn read(s: &mut State, path: &Path) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let size = std::fs::metadata(path).map(|about| about.len());
    if size.is_ok_and(|size| size > MOST as u64) {
        return fail(s, format!("{name} is too large for a plugin."));
    }
    match std::fs::read_to_string(path) {
        Ok(source) => look(s, None, &name, &source, None),
        Err(error) => fail(s, format!("Taut Native cannot read {name}: {error}")),
    }
}

pub(super) fn get(s: &mut State, tx: &mut Tx) {
    let Some(ui) = &s.settings.plugins.adding else {
        return;
    };
    match Source::parse(&ui.address.text) {
        Some(source) => load(s, source, tx),
        None => fail(s, "This is not an https:// address.".to_owned()),
    }
}

/// Looks for a new version of a plugin that came from the web.
pub fn update(s: &mut State, id: &str, tx: &mut Tx) {
    let origin = s.plugins.settings.origins.get(id);
    if let Some(source) = origin.and_then(|origin| Source::parse(origin)) {
        go(s, Some(Ui::default()));
        let id = Some(id.to_owned());
        load(s, Source { id, ..source }, tx);
    }
}

fn load(s: &mut State, source: Source, tx: &mut Tx) {
    let engine = s.engine.as_ref();
    let Some((client, threads)) =
        engine.and_then(|engine| Some((engine.client().clone(), engine.spawner()?)))
    else {
        return s.toast("Taut Native is not connected.".into(), tx);
    };
    let (give, take) = mpsc::channel();
    let waker = s.waker.clone();
    let fetch = Fetch {
        url: source.url.clone(),
        method: "GET".to_owned(),
        headers: Vec::new(),
        body: None,
        hosts: source.hosts.clone(),
    };
    threads.spawn(async move {
        let answer = match client.fetch(fetch).await {
            Ok(answer) if answer.status != 200 => {
                Err(format!("The server answered with {}.", answer.status))
            }
            Ok(answer) if answer.body.len() > MOST => {
                Err("The file is too large for a plugin.".to_owned())
            }
            Ok(answer) => Ok(answer.body),
            Err(error) => Err(format!("The file did not load: {error}.")),
        };
        give.send(answer).ok();
        if let Some(waker) = waker {
            waker();
        }
    });
    if let Some(ui) = &mut s.settings.plugins.adding {
        ui.error = None;
        ui.step = Step::Loading(source, take);
    }
}

/// Takes a file that came from the web. Returns whether it did.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    let Some(ui) = &mut s.settings.plugins.adding else {
        return false;
    };
    let Step::Loading(from, answer) = &ui.step else {
        return false;
    };
    let answer = match answer.try_recv() {
        Ok(answer) => answer,
        Err(mpsc::TryRecvError::Empty) => return false,
        Err(_) => Err("Taut Native lost the connection.".to_owned()),
    };
    let from = from.clone();
    let old = from.id.as_ref().and_then(|id| s.plugins.get(id));
    let old = old.map(|plugin| (plugin.meta.name.clone(), plugin.source().map(str::to_owned)));
    match (answer, old) {
        (Ok(new), Some((name, Some(old)))) if new == old => {
            go(s, None);
            s.toast(format!("{name} is up to date"), tx);
        }
        (Ok(new), _) => look(s, from.id, &from.name, &new, Some(from.url)),
        (Err(error), Some(_)) => {
            go(s, None);
            s.toast(error, tx);
        }
        (Err(error), None) => fail(s, error),
    }
    true
}

/// Reads what the plugin says about itself, and shows it.
fn look(s: &mut State, id: Option<String>, name: &str, source: &str, origin: Option<String>) {
    let id = id.unwrap_or_else(|| id_of(name));
    let mut plugin = s.plugins.preview(&id, source);
    if let Some(error) = plugin.error() {
        let error = error.lines().next().unwrap_or_default().to_owned();
        return fail(
            s,
            format!("Taut Native cannot run this file as a plugin. {error}"),
        );
    }
    if matches!(&*id, "" | "raw" | "index" | "init") {
        let better = id_of(&plugin.meta.name);
        if better.is_empty() {
            return fail(s, "The file and the plugin need a name.".to_owned());
        }
        plugin.id = Rc::from(better);
    }
    let review = Review {
        plugin,
        origin,
        shows_code: false,
    };
    if let Some(ui) = &mut s.settings.plugins.adding {
        ui.error = None;
        ui.step = Step::Review(Box::new(review));
    }
}

fn add(s: &mut State, tx: &mut Tx) {
    let Some(Ui {
        step: Step::Review(review),
        ..
    }) = s.settings.plugins.adding.take()
    else {
        return;
    };
    let (id, source) = (review.plugin.id.clone(), review.plugin.source());
    let known = is_users(s.plugins.get(&id));
    let done = s
        .plugins
        .install(&id, source.unwrap_or_default(), review.origin.as_deref());
    match done {
        Ok(()) => {
            tx.instant();
            let done = if known { "Updated" } else { "Added" };
            s.toast(format!("{done} {}", review.plugin.meta.name), tx);
            s.settings.plugins.show(id);
        }
        Err(error) => {
            go(s, Some(Ui::default()));
            fail(s, format!("Taut Native cannot save the plugin: {error}"));
        }
    }
}

fn is_users(plugin: Option<&Plugin>) -> bool {
    plugin.is_some_and(|plugin| plugin.origin != Origin::Bundled)
}

/// A plugin for the scene and for a test.
pub const EXAMPLE: &str = "import { definePlugin } from 'taut'

export default definePlugin({
  name: 'Deadlines',
  description: 'Shows dates',
  authors: ['ada'],
  hosts: ['dates.example'],
  slack: ['reactions.add'],
  start() {},
})
";

/// The page for a snapshot, with or without a plugin.
pub fn scene(s: &mut State, shows_plugin: bool) {
    super::open(s, "Taut Native");
    go(s, Some(Ui::default()));
    if shows_plugin {
        let url = "https://raw.githubusercontent.com/ada/plugins/main/Deadlines.tsx";
        look(s, None, "Deadlines.tsx", EXAMPLE, Some(url.to_owned()));
    }
}

// ---- the page ----

pub fn view(s: &State, ui: &Ui) -> Vec<El> {
    let mut out = vec![super::plugins::back(|s| go(s, None))];
    match &ui.step {
        Step::Review(review) => out.extend(self::review(s, review)),
        Step::Loading(..) => out.push(
            text("Loading the plugin…")
                .font(theme::BODY)
                .color(theme::muted()),
        ),
        Step::Ask => out.extend(ask(ui)),
    }
    out
}

fn ask(ui: &Ui) -> Vec<El> {
    let field = ui::field(
        &ui.address,
        "plugin-address",
        "Address of the plugin",
        "https://github.com/ada/plugins/blob/main/Deadlines.tsx",
    )
    .border(1.0, theme::input_edge())
    .on_edit(|s: &mut State| {
        let ui = &mut s.settings.plugins.adding;
        &mut ui.get_or_insert_default().address
    })
    .on_submit(get);
    let look = ui::button("plugin-get", "Continue", Look::Primary).on_press(get);
    let error = ui.error.as_ref().map(|error| {
        text(error.clone())
            .role("alert")
            .font(theme::BODY)
            .color(theme::danger())
            .w_full()
            .wrap_anywhere()
            .pt(10.0)
    });
    vec![
        heading("Add a plugin", theme::PREFS_TITLE).pb(6.0),
        words(
            "A plugin is one file, written in TypeScript or JavaScript. Taut Native shows what it can do before it runs.",
            theme::body(),
            false,
        )
        .pb(16.0),
        heading("From the web", theme::BODY_BOLD).pb(6.0),
        row()
            .w_full()
            .gap(8.0)
            .child(el().grow(1.0).shrink().child(field))
            .child(look),
        col().w_full().children(error),
        heading("From this computer", theme::BODY_BOLD)
            .pt(20.0)
            .pb(6.0),
        ui::button("plugin-pick", "Choose a File", Look::Plain)
            .self_start()
            .on_press(pick),
    ]
}

fn review(s: &State, review: &Review) -> Vec<El> {
    let (plugin, meta) = (&review.plugin, &review.plugin.meta);
    let old = s.plugins.get(&plugin.id);
    let users = is_users(old);
    let line = |content: String| {
        text(content)
            .font(theme::BODY)
            .color(theme::body())
            .w_full()
            .wrap_anywhere()
    };
    let title = if users {
        format!("Update {}?", meta.name)
    } else {
        format!("Add {}?", meta.name)
    };
    let mut out = vec![heading(&title, theme::PREFS_TITLE).pb(4.0)];
    let from = match &review.origin {
        Some(origin) => format!("From {origin}"),
        None => "From this computer".to_owned(),
    };
    out.push(
        text(from)
            .font(theme::LABEL)
            .color(theme::muted())
            .w_full()
            .wrap_anywhere()
            .pb(8.0),
    );
    if !meta.description.is_empty() {
        out.push(line(super::plain(&super::plugins::links(&meta.description))).pb(8.0));
    }
    if let Some(old) = old.filter(|_| !users) {
        let name = &old.meta.name;
        out.push(
            line(format!(
                "It takes the place of {name}, which comes with Taut Native."
            ))
            .pb(8.0),
        );
    }
    out.push(abilities(meta, old.filter(|_| users).map(|old| &old.meta)));
    out.push(
        line("Add it only if you trust its author. Taut Native did not check it.".to_owned())
            .pt(12.0),
    );
    let code = plugin.source().unwrap_or_default();
    let shows = review.shows_code;
    let label = if shows {
        "Hide the Code"
    } else {
        "Show the Code"
    };
    out.push(
        row()
            .gap(8.0)
            .pt(16.0)
            .child(
                ui::button(
                    "plugin-add",
                    if users { "Update" } else { "Add and Turn On" },
                    Look::Primary,
                )
                .on_press(add),
            )
            .child(
                ui::button("plugin-code", label, Look::Plain).on_press(move |s: &mut State| {
                    let ui = s.settings.plugins.adding.as_mut();
                    if let Some(Step::Review(review)) = ui.map(|ui| &mut ui.step) {
                        review.shows_code = !shows;
                    }
                }),
            )
            .child(
                ui::button("plugin-cancel", "Cancel", Look::Plain)
                    .on_press(|s: &mut State| go(s, None)),
            ),
    );
    if shows {
        let mut shown: String = code.lines().take(LINES).collect::<Vec<_>>().join("\n");
        let more = code.lines().count().saturating_sub(LINES);
        if more > 0 {
            shown += &format!("\n\n{more} more lines");
        }
        out.push(
            text(shown)
                .key("plugin-source")
                .font(theme::CODE)
                .color(theme::body())
                .w_full()
                .mt(16.0)
                .padding(12.0)
                .radius(8.0)
                .fill(theme::surface())
                .wrap_anywhere()
                .selectable(true),
        );
    }
    out
}

/// What the common methods do, for people who do not know their names.
fn meaning(method: &str) -> Option<&'static str> {
    Some(match method {
        "chat.postMessage" => "sends messages as you",
        "chat.update" => "changes your messages",
        "chat.delete" => "deletes your messages",
        "chat.command" => "runs slash commands as you",
        "apps.actions.v2.execute" | "views.submit" => "presses buttons of apps as you",
        "conversations.history" | "conversations.replies" => "reads messages",
        "conversations.join" => "joins channels as you",
        "conversations.mark" => "marks conversations as read",
        "presence.set" => "sets you active or away",
        "reactions.add" => "reacts as you",
        "search.modules.messages" => "searches your messages",
        "users.info" | "users.profile.get" => "reads profiles",
        "users.profile.set" => "changes your profile and status",
        _ => return None,
    })
}

/// What a plugin can do. All of this holds, because Taut refuses the rest. Next to an `old`
/// version, what is new has a mark.
pub fn abilities(meta: &Meta, old: Option<&Meta>) -> El {
    let entry = |icon: Icon, content: String, new: bool| {
        let new = new.then(|| {
            text("NEW")
                .font(theme::LABEL_BLACK)
                .color(theme::danger())
                .pt(2.0)
        });
        row()
            .w_full()
            .gap(10.0)
            .child(icon.el(16.0, theme::muted()).mt(3.0))
            .child(
                text(content)
                    .font(theme::BODY)
                    .color(theme::body())
                    .shrink()
                    .wrap_anywhere(),
            )
            .children(new)
    };
    let mut list = vec![entry(
        Icon::Eye,
        "Reads the messages, people and conversations that Taut Native shows".to_owned(),
        false,
    )];
    if meta.hosts.is_empty() {
        let none = "Reaches no website, but can open pages in your browser";
        list.push(entry(Icon::Globe, none.to_owned(), false));
    }
    for host in &meta.hosts {
        let new = old.is_some_and(|old| !old.hosts.contains(host));
        list.push(entry(Icon::Globe, format!("Sends data to {host}"), new));
    }
    if meta.slack.is_empty() {
        let none = "Does nothing in Slack as you";
        list.push(entry(Icon::Lock, none.to_owned(), false));
    }
    for method in &meta.slack {
        let new = old.is_some_and(|old| !old.slack.contains(method));
        let words = match meaning(method) {
            Some(meaning) => format!("Calls Slack’s {method}: {meaning}"),
            None => format!("Calls Slack’s {method} as you"),
        };
        list.push(entry(Icon::Person, words, new));
    }
    let none = "Has no access to your files, your password or your Slack session";
    list.push(entry(Icon::Lock, none.to_owned(), false));
    col()
        .key("plugin-abilities")
        .w_full()
        .gap(6.0)
        .child(heading("What it can do", theme::BODY_BOLD).pt(8.0))
        .children(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_leads_to_the_file() {
        let read = |address: &str| {
            let source = Source::parse(address)?;
            Some((source.url, source.hosts.join(" "), id_of(&source.name)))
        };
        let of = |url: &str, hosts: &str, id: &str| Some((url.into(), hosts.into(), id.into()));
        assert_eq!(
            read(" github.com/ada/plugins/blob/main/a%20b/Dead_lines.tsx "),
            of(
                "https://raw.githubusercontent.com/ada/plugins/main/a%20b/Dead_lines.tsx",
                "raw.githubusercontent.com",
                "Dead_lines"
            )
        );
        assert_eq!(
            read("https://gist.github.com/ada/0123"),
            of(
                "https://gist.github.com/ada/0123/raw",
                "gist.github.com gist.githubusercontent.com",
                "0123"
            )
        );
        assert_eq!(
            read("https://a.example/x/../../_evil.name.ts?v=1"),
            of(
                "https://a.example/_evil.name.ts?v=1",
                "a.example",
                "evilname"
            )
        );
        assert!(read("http://127.0.0.1:80/A.js").is_some());
        for bad in ["http://a.example/A.tsx", "file:///etc/passwd", "", "a b"] {
            assert_eq!(read(bad), None, "{bad}");
        }
    }
}

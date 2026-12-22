//! Taut's own page: the plugins with their switches and options, and the user's plugin folder.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use rune::{Cursor, Cx, El, TextEdit, Tx, col, row, spacer, text};
use serde_json::Value;
use taut_plugins::{Opt, OptKind, Origin, Plugin};

use super::{add_plugin, field, heading, line, old_taut, option, select, small, words};
use crate::icons::Icon;
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The order of the groups. A plugin without one of these is in the last one.
const GROUPS: [&str; 7] = [
    "Messages",
    "Message Box",
    "People",
    "Privacy",
    "App",
    "Fun",
    "Other",
];

#[derive(Clone, Copy, Default, PartialEq)]
enum Filter {
    #[default]
    All,
    On,
    Off,
    HackClub,
    Own,
}

#[derive(Default)]
pub struct Ui {
    query: TextEdit,
    filter: Filter,
    /// The plugin whose settings are open.
    open: Option<Rc<str>>,
    /// The page that adds a plugin.
    pub(super) adding: Option<add_plugin::Ui>,
    /// The folder of the older Taut, once somebody looked for it.
    older: Option<Option<PathBuf>>,
}

impl Ui {
    pub fn close(&mut self) {
        self.open = None;
        self.adding = None;
    }

    /// Shows the settings of one plugin.
    pub(super) fn show(&mut self, id: Rc<str>) {
        self.close();
        self.open = Some(id);
    }
}

/// Takes the plugins of the older Taut over at the first start with a workspace.
pub(super) fn tick(s: &mut State, tx: &mut Tx) -> bool {
    if s.settings.plugins.older.is_none() {
        let folder = old_taut::find(s);
        // Who chose plugins here already can ask for it on this page.
        s.prefs.older_taken |= s.plugins.settings != taut_plugins::Settings::default();
        s.settings.plugins.older = Some(folder);
    }
    if s.prefs.older_taken || s.overlay.is_some() || !s.store().booted {
        return false;
    }
    let Some(Some(folder)) = s.settings.plugins.older.clone() else {
        return false;
    };
    s.prefs.older_taken = true;
    old_taut::take(s, &folder, false, tx);
    true
}

pub fn view(s: &State, _: &mut Cx<State>) -> Vec<El> {
    if let Some(adding) = &s.settings.plugins.adding {
        return add_plugin::view(s, adding);
    }
    let open = s.settings.plugins.open.as_ref();
    match open.and_then(|id| s.plugins.get(id)) {
        Some(plugin) => detail(s, plugin),
        None => list(s),
    }
}

/// Opens the settings of one plugin.
pub fn open(s: &mut State, id: &str) {
    super::open(s, "Taut Native");
    s.settings.plugins.show(Rc::from(id));
}

// ---- the list ----

fn group(plugin: &Plugin) -> &'static str {
    let known = GROUPS.iter().find(|group| **group == plugin.meta.category);
    known.copied().unwrap_or("Other")
}

fn list(s: &State) -> Vec<El> {
    let ui = &s.settings.plugins;
    let mut out = vec![
        heading("Plugins", theme::PREFS_TITLE).pb(6.0),
        words(
            "Plugins change what Taut Native shows and does. You can write your own: Taut Native reads them from [your plugin folder](Folder).",
            theme::body(),
            false,
        )
        .pb(12.0),
        row()
            .w_full()
            .flex_wrap()
            .gap(8.0)
            .pb(14.0)
            .child(
                ui::small_button("plugin-add-page", "Add Plugin", Look::Primary)
                    .on_press(add_plugin::open),
            )
            .child(
                ui::small_button("plugin-folder", "Open Plugin Folder", Look::Plain)
                    .on_press(open_folder),
            )
            .child(ui::small_button("plugin-new", "New Plugin", Look::Plain).on_press(create))
            .child(
                ui::small_button("plugin-reload", "Reload", Look::Plain)
                    .on_press(|s: &mut State| s.plugins.load_folder()),
            )
            .children(ui.older.clone().flatten().map(|folder| {
                ui::small_button("plugin-older", "Import from Older Taut", Look::Plain)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        old_taut::take(s, &folder, true, tx);
                    })
            })),
        ui::field(&ui.query, "plugin-search", "Search plugins", "Search plugins")
            .border(1.0, theme::input_edge())
            .on_edit(|s: &mut State| &mut s.settings.plugins.query),
        filters(s),
    ];
    let shown: Vec<&Plugin> = {
        let query = ui.query.text.to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let here = s
            .plugins
            .list
            .iter()
            .filter(|plugin| s.plugins.runs_here(plugin));
        here.filter(|plugin| {
            let meta = &plugin.meta;
            let fits = match ui.filter {
                Filter::All => true,
                Filter::On => plugin.enabled,
                Filter::Off => !plugin.enabled,
                Filter::HackClub => meta.hack_club_only,
                Filter::Own => plugin.origin != Origin::Bundled,
            };
            let about = [&meta.name, &*plugin.id, &meta.description, group(plugin)];
            let about = about.join(" ").to_lowercase();
            fits && words.iter().all(|word| about.contains(word))
        })
        .collect()
    };
    for name in GROUPS {
        let mut rows: Vec<&&Plugin> = shown
            .iter()
            .filter(|plugin| group(plugin) == name)
            .collect();
        if rows.is_empty() {
            continue;
        }
        rows.sort_by_key(|plugin| plugin.meta.name.to_lowercase());
        out.push(heading(name, theme::BODY_BOLD).pt(16.0).pb(4.0));
        out.extend(rows.into_iter().map(|plugin| entry(plugin)));
    }
    if shown.is_empty() {
        let none = match ui.query.text.trim() {
            "" => "No plugins match this filter.".to_owned(),
            query => format!("No plugins match “{query}”."),
        };
        out.push(text(none).font(theme::BODY).color(theme::muted()).pt(16.0));
    }
    out.push(line());
    out.push(small(&format!("Taut Native {}", env!("CARGO_PKG_VERSION"))));
    out
}

fn filters(s: &State) -> El {
    let own = |plugin: &Plugin| plugin.origin != Origin::Bundled;
    let filters = [
        (Filter::All, "All", true),
        (Filter::On, "Enabled", true),
        (Filter::Off, "Disabled", true),
        (Filter::HackClub, "Hack Club only", s.plugins.is_hack_club()),
        (Filter::Own, "User plugins", s.plugins.list.iter().any(own)),
    ];
    let shown = filters.into_iter().filter(|(.., here)| *here);
    row()
        .gap(8.0)
        .pt(12.0)
        .children(shown.map(|(filter, label, _)| {
            let on = s.settings.plugins.filter == filter;
            ui::pill(format!("filter-{label}"), label, on)
                .on_press(move |s: &mut State| s.settings.plugins.filter = filter)
        }))
}

fn entry(plugin: &Plugin) -> El {
    let (id, on) = (plugin.id.clone(), plugin.enabled);
    let switched = id.clone();
    let label = format!("Enable {}", plugin.meta.name);
    let mark = row()
        .key(format!("switch-{id}"))
        .role("checkbox")
        .label(label)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(28.0, 40.0)
        .pl(4.0)
        .center_y()
        .child(super::mark(on, false, true))
        .on_press(move |s: &mut State| s.plugins.set_enabled(&switched, !on));
    let trouble = plugin.error().or_else(|| plugin.trouble());
    let (about, ink) = match &trouble {
        Some(trouble) => (first_line(trouble), theme::danger()),
        None => (
            super::plain(&links(&plugin.meta.description)),
            theme::muted(),
        ),
    };
    let name = text(plugin.meta.name.clone())
        .font(theme::BODY_BOLD)
        .color(theme::text())
        .truncate();
    let about = text(about)
        .font(theme::LABEL)
        .color(ink)
        .w_full()
        .truncate();
    let warning = trouble.map(|_| Icon::Alert.el(16.0, theme::danger()));
    let main = row()
        .key(format!("plugin-{id}"))
        .role("button")
        .label(plugin.meta.name.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .h(50.0)
        .px(4.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .child(col().grow(1.0).shrink().child(name).child(about))
        .children(warning)
        .child(Icon::Right.el(16.0, theme::faint()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            s.settings.fields.clear();
            s.settings.plugins.open = Some(id.clone());
        });
    row().w_full().center_y().child(mark).child(main)
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or_default().to_owned()
}

/// Slack's `<address|label>` as the links of [`words`].
pub(super) fn links(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, link)) = rest.split_once('<') {
        out.push_str(before);
        let Some((inside, after)) = link.split_once('>') else {
            rest = link;
            break;
        };
        let (target, label) = inside.split_once('|').unwrap_or((inside, inside));
        // A person is a link only where Taut knows them, which `authors` decides.
        if target.starts_with('@') {
            out.push_str(label);
        } else {
            out.push_str(&format!("[{label}]({target})"));
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

// ---- one plugin ----

/// The way back to the list.
pub(super) fn back(run: fn(&mut State)) -> El {
    let link = row()
        .key("plugin-back")
        .role("button")
        .label("Plugins")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .gap(4.0)
        .center_y()
        .pb(10.0)
        .child(Icon::Left.el(16.0, theme::link()))
        .child(text("Plugins").font(theme::BODY).color(theme::link()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            tx.instant();
            run(s);
        });
    row().w_full().child(link).child(spacer())
}

/// What the user can do with a plugin that did not come with Taut.
fn own(s: &State, plugin: &Plugin, path: &Path) -> El {
    let (id, name) = (plugin.id.clone(), plugin.meta.name.clone());
    let update = s.plugins.settings.origins.get(&*id).map(|_| {
        let id = id.clone();
        ui::small_button("plugin-update", "Check for Update", Look::Plain)
            .on_press(move |s: &mut State, tx: &mut Tx| add_plugin::update(s, &id, tx))
    });
    let shown = path.to_owned();
    let open = ui::small_button("plugin-open-file", "Open File", Look::Plain).on_press(
        move |s: &mut State, tx: &mut Tx| {
            if tx.open_path(&shown).is_err() {
                s.toast(format!("The plugin is {}", shown.display()), tx);
            }
        },
    );
    let file = path.display().to_string();
    let remove =
        ui::small_button("plugin-remove", "Remove", Look::Danger).on_press(move |s: &mut State| {
            let id = id.clone();
            overlay::confirm(
                s,
                Confirm {
                    title: format!("Remove {name}?"),
                    text: format!("This deletes {file}, the plugin’s settings and what it saved."),
                    ok: "Remove".into(),
                    danger: true,
                    run: Rc::new(move |s, tx| match s.plugins.remove(&id) {
                        Ok(()) => s.settings.plugins.open = None,
                        Err(error) => s.toast(format!("Taut Native cannot remove it: {error}"), tx),
                    }),
                },
            );
        });
    row()
        .gap(8.0)
        .pt(20.0)
        .children(update)
        .child(open)
        .child(remove)
}

fn detail(s: &State, plugin: &Plugin) -> Vec<El> {
    let (id, on) = (plugin.id.clone(), plugin.enabled);
    let meta = &plugin.meta;
    let mut out = vec![
        back(|s| s.settings.plugins.open = None),
        heading(&meta.name, theme::PREFS_TITLE).pb(4.0),
    ];
    let mut facts = Vec::new();
    if !meta.authors.is_empty() {
        let authors: Vec<String> = meta
            .authors
            .iter()
            .map(|author| person(s, author))
            .collect();
        facts.push(format!("By {}", authors.join(", ")));
    }
    if meta.hack_club_only {
        facts.push("Hack Club only".to_owned());
    }
    if let Origin::User(path) = &plugin.origin {
        facts.push(
            path.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
        );
    }
    if !facts.is_empty() {
        out.push(super::styled(&facts.join(" · "), theme::muted(), theme::LABEL).pb(8.0));
    }
    if !meta.description.is_empty() {
        out.push(words(&links(&meta.description), theme::body(), false).pb(12.0));
    }
    let owner = id.clone();
    out.push(
        option("plugin-enabled", "Enable this plugin", "", on, false)
            .on_press(move |s: &mut State| s.plugins.set_enabled(&owner, !on)),
    );
    if let Some(trouble) = plugin.error().or_else(|| plugin.trouble()) {
        out.push(failure(plugin, &trouble));
    }
    let options: Vec<El> = meta
        .options
        .iter()
        .map(|opt| setting(s, plugin, opt))
        .collect();
    let panel = s.plugins.settings_panel::<State>(plugin);
    if !options.is_empty() || !panel.is_empty() {
        out.push(line());
        out.push(heading("Settings", theme::BODY_BOLD).pb(8.0));
    }
    out.extend(options);
    if !panel.is_empty() {
        out.push(col().key("plugin-panel").w_full().children(panel));
    }
    if let Origin::User(path) = &plugin.origin {
        out.push(line());
        out.push(add_plugin::abilities(meta, None));
        out.push(own(s, plugin, path));
    }
    out
}

/// `<@U123|Name>` as a link to the profile, in the workspace that has the person.
fn person(s: &State, author: &str) -> String {
    let inside = author.trim_start_matches("<@").trim_end_matches('>');
    match inside.split_once('|') {
        Some((id, name)) if s.plugins.is_hack_club() => format!("[{name}](user:{id})"),
        Some((_, name)) => name.to_owned(),
        None => inside.to_owned(),
    }
}

/// Why the plugin failed, with what the user can do.
fn failure(plugin: &Plugin, trouble: &str) -> El {
    let title = if plugin.error().is_some() {
        "This plugin stopped because of an error"
    } else {
        "A part of this plugin failed"
    };
    let id = plugin.id.clone();
    let copied = trouble.to_owned();
    col()
        .key("plugin-error")
        .role("alert")
        .w_full()
        .mt(8.0)
        .padding(14.0)
        .gap(8.0)
        .radius(8.0)
        .border(1.0, theme::danger())
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(Icon::Alert.el(18.0, theme::danger()))
                .child(text(title).font(theme::BODY_BOLD).color(theme::text())),
        )
        .child(
            text(trouble.to_owned())
                .font(theme::CODE)
                .color(theme::muted())
                .w_full()
                .wrap_anywhere()
                .selectable(true),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    ui::small_button("plugin-restart", "Restart", Look::Plain)
                        .on_press(move |s: &mut State| s.plugins.restart(&id)),
                )
                .child(
                    ui::small_button("plugin-copy-error", "Copy Error", Look::Plain)
                        .on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copied.clone())),
                ),
        )
}

/// One option as a control.
fn setting(s: &State, plugin: &Plugin, opt: &Opt) -> El {
    let value = s.plugins.option(plugin, opt);
    let (id, name) = (plugin.id.clone(), opt.key.clone());
    let key = format!("option-{}", opt.key);
    let change = move |s: &mut State, value: Value| s.plugins.set_option(&id, &name, value);
    let shown = match &value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Array(items) => {
            let items = items.iter().map(|item| match item {
                Value::String(text) => text.clone(),
                other => other.to_string(),
            });
            items.collect::<Vec<_>>().join("\n")
        }
        other => other.to_string(),
    };
    let label = &opt.label;
    let control = match &opt.kind {
        OptKind::Bool => {
            let on = value == Value::Bool(true);
            return option(key, label, &links(&opt.help), on, false)
                .on_press(move |s: &mut State| change(s, (!on).into()));
        }
        OptKind::Choice(choices) => {
            let now = choices.iter().find(|(choice, _)| *choice == shown);
            let now = now.map_or(shown.as_str(), |(_, label)| label.as_str());
            let items = choices.iter().map(|(choice, label)| {
                let (choice, change) = (choice.clone(), change.clone());
                let on = choice == shown;
                let pick = move |s: &mut State, _: &mut Tx| change(s, choice.clone().into());
                (label.clone(), on, pick)
            });
            select(&key, 300.0, now, items.collect())
        }
        OptKind::Number { min, max } => {
            let (min, max) = (min.unwrap_or(f64::MIN), max.unwrap_or(f64::MAX));
            let taken = key.clone();
            field(s, &key, label, "", &shown, 1.0, move |s, text, _| {
                if let Ok(number) = text.trim().parse::<f64>() {
                    change(s, number_value(number.clamp(min, max)));
                }
                // Shows the value that counts, also where the text was no number.
                s.settings.fields.remove(&taken);
            })
            .w(160.0)
        }
        OptKind::List => field(s, &key, label, "One on each line", &shown, 4.0, {
            move |s, text, _| {
                let items = text.lines().map(str::trim).filter(|line| !line.is_empty());
                change(s, items.collect::<Vec<_>>().into());
            }
        }),
        OptKind::Color => {
            let swatch = theme::color(&shown).unwrap_or(theme::CLEAR);
            let field = field(s, &key, label, "#rrggbb", &shown, 1.0, move |s, text, _| {
                change(s, text.trim().into());
            });
            row().w_full().gap(8.0).child(field.w(160.0)).child(
                rune::el()
                    .size(36.0, 36.0)
                    .radius(8.0)
                    .border(1.0, theme::input_edge())
                    .fill(swatch),
            )
        }
        OptKind::Secret | OptKind::Text => {
            let field = field(s, &key, label, "", &shown, 1.0, move |s, text, _| {
                change(s, text.into());
            });
            if opt.kind == OptKind::Secret {
                field.secure()
            } else {
                field
            }
        }
    };
    let help = (!opt.help.is_empty()).then(|| small(&links(&opt.help)).pt(4.0));
    col()
        .w_full()
        .pb(14.0)
        .child(words(label, theme::body(), false).pb(4.0))
        .child(control)
        .children(help)
}

/// A whole number without `.0`, as a plugin's author writes it.
fn number_value(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 9e15 {
        (number as i64).into()
    } else {
        number.into()
    }
}

// ---- the folder ----

pub(super) const NO_FOLDER: &str = "This window keeps no files, so it has no plugin folder.";
const TYPES: &str = include_str!("../../../../plugins/taut.d.ts");
const TSCONFIG: &str = include_str!("../../../../plugins/tsconfig.json");
const TEMPLATE: &str = include_str!("template.tsx");

/// Puts the types in the folder, so that an editor checks the user's plugins.
fn prepare(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    // The types belong to this version of Taut. The user may change the other file.
    std::fs::write(folder.join("taut.d.ts"), TYPES)?;
    let config = folder.join("tsconfig.json");
    if !config.exists() {
        std::fs::write(config, TSCONFIG)?;
    }
    Ok(())
}

pub fn open_folder(s: &mut State, tx: &mut Tx) {
    let Some(folder) = s.plugins.folder().map(Path::to_path_buf) else {
        return s.toast(NO_FOLDER.into(), tx);
    };
    if let Err(error) = prepare(&folder) {
        return s.toast(format!("Could not use {}. {error}", folder.display()), tx);
    }
    if tx.open_path(&folder).is_err() {
        s.toast(format!("Your plugins are in {}", folder.display()), tx);
    }
}

/// Writes a new plugin that already does something, and opens its settings.
fn create(s: &mut State, tx: &mut Tx) {
    let Some(folder) = s.plugins.folder().map(Path::to_path_buf) else {
        return s.toast(NO_FOLDER.into(), tx);
    };
    match write_new(&folder) {
        Ok(path) => {
            s.plugins.load_folder();
            let id = path.file_stem().unwrap_or_default().to_string_lossy();
            s.settings.plugins.show(Rc::from(&*id));
            if tx.open_path(&path).is_err() {
                s.toast(format!("The new plugin is {}", path.display()), tx);
            }
        }
        Err(error) => s.toast(format!("Could not write a plugin. {error}"), tx),
    }
}

pub fn write_new(folder: &Path) -> std::io::Result<PathBuf> {
    prepare(folder)?;
    let names = std::iter::once("MyPlugin".to_owned()).chain((2..).map(|n| format!("MyPlugin{n}")));
    for name in names {
        let path = folder.join(format!("{name}.tsx"));
        if path.exists() {
            continue;
        }
        std::fs::write(&path, TEMPLATE.replace("My plugin", &spaced(&name)))?;
        return Ok(path);
    }
    unreachable!("there is always another number")
}

/// `MyPlugin2` as `My plugin 2`.
fn spaced(name: &str) -> String {
    let number = name.trim_start_matches("MyPlugin");
    format!("My plugin {number}").trim_end().to_owned()
}

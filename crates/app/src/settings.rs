//! The Preferences dialog: Slack's pages, and Ruck's own pages after them.
//!
//! The pages are lists of [`Part`]s in `settings/pages.rs`. A part names the setting it changes by
//! Slack's name. The store has the value, and Slack keeps it for the user's other apps.

mod accounts;
mod add_plugin;
mod appearance;
mod custom_theme;
mod devices;
mod effects;
mod email;
mod old_taut;
mod pages;
mod plugins;
pub mod report;
mod ruck;
mod verbosity;
pub mod welcome;

use std::borrow::Cow;

use rune::{
    Align, Color, Cursor, Cx, El, IntoMemoKey, Link, Side, Span, TextEdit, Tx, col, el, rich, row,
    text, text_input,
};
use rustc_hash::FxHashMap;
use taut_slack::engine::Event;
use taut_slack::{Id, Store};

use crate::icons::Icon;
use crate::menus::{self, Row};
use crate::overlay::{self, Overlay};
use crate::own_theme::Theme;
use crate::persist::Prefs;
use crate::state::State;
use crate::{profile, theme, ui};

pub use accounts::{Window as Account, window as account_view};
pub use add_plugin::scene as add_plugin_scene;
pub use appearance::backdrop;
pub use custom_theme::{import_view, pick_view as color_view};
pub use devices::{follow as use_devices, scene as test_devices, shows as shows_devices};
pub use effects::sync;
pub use pages::{DAYS, rail, set_zone, shows_tab, zone_select};
pub use plugins::open as open_plugin;
pub use ruck::{scene as custom_privacy, span};
pub use verbosity::sync_view;

/// Slack's size, where the window has room for it.
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 700.0;
const TABS: f32 = 221.0;

#[derive(Default)]
pub struct Ui {
    /// The title of the open page. Empty for the first one.
    page: &'static str,
    /// The text fields that someone edited, by their keys.
    fields: FxHashMap<String, TextEdit>,
    plugins: plugins::Ui,
    custom: custom_theme::Ui,
    devices: devices::Ui,
    /// Whether the phone has a rule of its own for notifications. None until the user says.
    overrides: Option<bool>,
    /// The workspaces that get the same words for a screen reader.
    targets: Vec<Id>,
    /// The user's accounts at other services, once Slack told them.
    accounts: Option<Vec<accounts::App>>,
    /// Where emails for the user can go.
    addresses: Vec<email::Address>,
    /// The font that the window has now, as in `Prefs::font`.
    font: String,
    /// Whether animated pictures stand still.
    still: bool,
    /// Where a dragged tab of the rail goes.
    rail_over: Option<usize>,
}

/// Opens the dialog at the page with this title. An empty title is the first page.
pub fn open(s: &mut State, page: &'static str) {
    s.settings.fields.clear();
    s.settings.overrides = None;
    open_page(s, page);
    if !matches!(s.overlay, Some(Overlay::Settings)) {
        s.overlay = Some(Overlay::Settings);
    }
}

fn go(s: &mut State, page: &str) {
    if let Some(page) = pages::PAGES.iter().find(|known| known.title == page) {
        open(s, page.title);
    }
}

/// Takes the sidebar's theme from Slack, where the user picked one in another app.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    effects::read_out(s, event, tx);
    if matches!(event, Event::Boot(_)) {
        effects::booted(s, tx);
    }
    let changed = match event {
        Event::Boot(_) => true,
        Event::Pref(name, _) => name == "ia_theme",
        _ => false,
    };
    if changed {
        opened(s);
    }
}

/// Takes the answers that other threads gave. Returns whether something visible changed.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    devices::tick(s) | add_plugin::tick(s, tx) | plugins::tick(s, tx)
}

/// Another workspace is open now, which can have another theme.
pub fn opened(s: &mut State) {
    let saved = s.store().pref_text("ia_theme").to_owned();
    let known = appearance::find(&saved).map(str::to_owned);
    if let Some(theme) = known.or_else(|| Theme::read(&saved).map(|own| own.save())) {
        s.prefs.sidebar_theme = theme;
    }
}

/// One of Slack's settings, on this computer and in Slack.
pub fn set(s: &State, name: &'static str, value: &str) {
    let cmd = s.store_mut().set_pref(name, value);
    s.send(cmd);
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let page = pages::PAGES
        .iter()
        .find(|page| page.title == s.settings.page)
        .unwrap_or(&pages::PAGES[0]);
    let title = row()
        .w_full()
        .h(71.0)
        .pl(28.0)
        .pr(20.0)
        .items_center()
        .justify_between()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Preferences")
                .role("heading")
                .font(theme::HEADING)
                .color(theme::body()),
        )
        .child(
            ui::icon_button("dialog-close", "Close", Icon::Close)
                .size(36.0, 36.0)
                .on_press(overlay::close),
        );
    let tabs = ui::scroller("prefs-tabs").w(TABS).h_full().child(
        col()
            .role("tablist")
            .focus_group()
            .w_full()
            .pl(16.0)
            .py(16.0)
            .gap(5.0)
            .children(pages::PAGES.iter().map(|known| tab(known, page))),
    );
    let panel = ui::scroller(format!("prefs-{}", page.title))
        .role("tabpanel")
        .label(page.title)
        .grow(1.0)
        .h_full()
        .child(
            col()
                .w_full()
                .px(28.0)
                .py(20.0)
                .children((page.view)(s, cx)),
        );
    let window = col()
        .key("prefs")
        .role("dialog")
        .label("Preferences")
        .modal_tx(true, overlay::close)
        .w(WIDTH)
        .shrink()
        .min_h(0.0)
        .h(HEIGHT.min(cx.window_size().1 - 40.0))
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.35))
        .child(title)
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_start()
                .child(tabs)
                .child(panel),
        );
    el().key("prefs-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(20.0)
        .center()
        .fill(theme::scrim())
        .child(window)
}

fn tab(page: &'static pages::Page, open: &pages::Page) -> El {
    let here = page.title == open.title;
    let ink = if here {
        theme::on_color()
    } else {
        theme::text()
    };
    let tab = row()
        .key(format!("prefs-tab-{}", page.title))
        .role("tab")
        .label(page.title)
        .focus_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(28.0)
        .px(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .child(page.icon.el(16.0, ink))
        .child(text(page.title).font(theme::BODY).color(ink));
    let tab = if here {
        tab.fill(theme::accent())
    } else {
        tab.hover_fill(theme::hover())
    };
    tab.on_press(move |s: &mut State, tx: &mut Tx| {
        tx.instant();
        open_page(s, page.title);
    })
}

fn open_page(s: &mut State, title: &'static str) {
    if title == "Plugins" {
        s.plugins.read_all();
    }
    if title == "Messages & media" {
        email::load(s);
    }
    if title == "Connected accounts" {
        accounts::load(s);
    }
    if title == "Language & region" {
        crate::spelling::ask(s);
    }
    if title == "Advanced" {
        crate::desktop::ask(s);
    }
    s.settings.page = title;
    s.settings.plugins.close();
}

// ---- parts ----

/// One line or group of a page. Texts can hold `*bold*`, `~quiet~`, `` `Key` `` and
/// `[links](Page title or address)`.
pub enum Part {
    /// The title of a large group.
    Title(&'static str),
    Head(&'static str),
    /// A link at the right end of the line that comes next, and its address.
    Help(&'static str, &'static str),
    /// Here and in choices, `{team}` is the name of the workspace, and `{email}` the user's address.
    Text(&'static str),
    /// Small and quiet text.
    Note(&'static str),
    Gap(f32),
    Line,
    Check(Check),
    /// The names of the settings, joined with `+`, their values before the user picks, and each
    /// choice with its values.
    Radio(&'static str, &'static str, &'static [Choice]),
    /// The same as a menu, with its width.
    Select(&'static str, &'static str, f32, &'static [Choice]),
    Own(fn(&State, &mut Cx<State>) -> El),
}

/// A value of a setting, its label and a second line.
pub struct Choice(pub &'static str, pub &'static str, pub &'static str);

pub enum Setting {
    /// Slack's name, the value that means on and the one that means off.
    Slack(&'static str, &'static str, &'static str),
    /// A setting that only this app has.
    App(fn(&Prefs) -> bool, fn(&mut Prefs, bool)),
}

pub struct Check {
    pub setting: Setting,
    pub label: &'static str,
    pub note: &'static str,
    /// Whether it is on before the user picks.
    pub default: bool,
    pub indent: bool,
}

/// A checkbox for a setting that is `true` or `false`.
pub const fn check(name: &'static str, default: bool, label: &'static str) -> Part {
    explained(name, default, label, "")
}

pub const fn explained(
    name: &'static str,
    default: bool,
    label: &'static str,
    note: &'static str,
) -> Part {
    Part::Check(Check {
        setting: Setting::Slack(name, "true", "false"),
        label,
        note,
        default,
        indent: false,
    })
}

/// A checkbox that is on where Slack's setting is off.
pub const fn inverse(name: &'static str, label: &'static str, note: &'static str) -> Part {
    Part::Check(Check {
        setting: Setting::Slack(name, "false", "true"),
        label,
        note,
        default: true,
        indent: false,
    })
}

/// Whether the setting has this value. `None` where nobody set it.
fn holds(store: &Store, name: &str, value: &str) -> Option<bool> {
    let now = store.pref(name);
    if now.is_null() {
        return None;
    }
    Some(match value {
        "true" => store.pref_on(name, false),
        "false" => !store.pref_on(name, true),
        value => match now.as_str() {
            Some(text) => text == value,
            None => {
                let number = now.to_string();
                number == value
            }
        },
    })
}

impl Setting {
    fn is_on(&self, s: &State, default: bool) -> bool {
        match self {
            Self::Slack(name, _, off) => {
                holds(&s.store(), name, off).map_or(default, |is_off| !is_off)
            }
            Self::App(get, _) => get(&s.prefs),
        }
    }
}

/// The choice that the setting has now.
fn chosen<'a>(store: &Store, names: &str, default: &str, choices: &'a [Choice]) -> &'a Choice {
    let has = |choice: &&Choice| {
        let mut pairs = names.split('+').zip(choice.0.split('+'));
        pairs.all(|(name, value)| holds(store, name, value) == Some(true))
    };
    let first = choices.iter().find(|choice| choice.0 == default);
    let found = choices.iter().find(has).or(first);
    found.unwrap_or(&choices[0])
}

fn choose(s: &State, names: &'static str, values: &str) {
    for (name, value) in names.split('+').zip(values.split('+')) {
        set(s, name, value);
    }
}

pub fn parts(s: &State, cx: &mut Cx<State>, parts: &'static [Part]) -> Vec<El> {
    parts.iter().map(|part| draw(s, cx, part)).collect()
}

fn draw(s: &State, cx: &mut Cx<State>, part: &'static Part) -> El {
    match part {
        Part::Title(title) => heading(title, theme::PREFS_TITLE).pb(6.0),
        Part::Head(title) => words(title, theme::body(), true).role("heading").pb(4.0),
        Part::Help(label, address) => help(label, address),
        Part::Text(content) => words(&filled(s, content), theme::body(), false).pb(8.0),
        Part::Note(content) => small(content),
        Part::Gap(size) => el().w_full().h(*size),
        Part::Line => line(),
        Part::Check(check) => {
            let on = check.setting.is_on(s, check.default);
            let row = option(check.label, check.label, check.note, on, false);
            let row = if check.indent { row.pl(24.0) } else { row };
            row.on_press(move |s: &mut State, _: &mut Tx| match &check.setting {
                Setting::Slack(name, yes, no) => set(s, name, if on { no } else { yes }),
                Setting::App(_, change) => change(&mut s.prefs, !on),
            })
        }
        Part::Radio(names, default, choices) => radio(s, names, default, choices),
        Part::Select(names, default, width, choices) => {
            let now = chosen(&s.store(), names, default, choices);
            let items = choices.iter().map(|choice| {
                let set = move |s: &mut State, _: &mut Tx| choose(s, names, choice.0);
                (choice.1.to_owned(), choice.0 == now.0, set)
            });
            select(names, *width, now.1, items.collect())
        }
        Part::Own(view) => view(s, cx),
    }
}

fn radio(s: &State, names: &'static str, default: &str, choices: &'static [Choice]) -> El {
    let now = chosen(&s.store(), names, default, choices).0;
    col()
        .w_full()
        .role("radiogroup")
        .children(choices.iter().map(|choice| {
            let on = choice.0 == now;
            let key = format!("{names}-{}", choice.0);
            option(&key, &filled(s, choice.1), &filled(s, choice.2), on, true)
                .on_press(move |s: &mut State, _: &mut Tx| choose(s, names, choice.0))
        }))
}

/// A text of a page with the user's own names.
fn filled<'a>(s: &State, content: &'a str) -> Cow<'a, str> {
    if !content.contains('{') {
        return content.into();
    }
    let store = s.store();
    let me = store.user(&store.me);
    let email = me.map(|me| me.email.clone()).unwrap_or_default();
    let content = if email.is_empty() {
        content.replace(" *({email})*", "")
    } else {
        content.replace("{email}", &email)
    };
    content.replace("{team}", &store.team.name).into()
}

/// A link that lies over the right end of the next line.
fn help(label: &'static str, address: &'static str) -> El {
    let link = row()
        .key(label)
        .role("link")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .gap(4.0)
        .center_y()
        .child(text(label).font(theme::PREFS).color(theme::link()))
        .child(Icon::Help.el(20.0, theme::link()))
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(address, tx))
        .pin(None, Some(0.0), Some(0.0), None);
    el().w_full().h(0.0).child(link)
}

fn heading(title: &str, font: rune::TextStyle) -> El {
    text(title)
        .role("heading")
        .font(font)
        .color(theme::body())
        .w_full()
        .wrap()
}

/// Small text under a field or an option.
fn small(content: &str) -> El {
    styled(content, theme::faint(), theme::LABEL).pb(4.0)
}

fn line() -> El {
    el().w_full().h(1.0).my(20.0).fill(theme::border())
}

/// A menu of choices. Each one has its label, whether it is the current one and what it does.
fn select<F: Fn(&mut State, &mut Tx) + Clone + 'static>(
    key: &str,
    width: f32,
    value: &str,
    items: Vec<(String, bool, F)>,
) -> El {
    let anchor = key.to_owned();
    let field = ui::select(key, value).w(width).max_w_full();
    field.on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = items.iter().map(|(label, on, run)| {
            let mut item = menus::Item::plain(label.clone(), run.clone());
            item.active = *on;
            Row::from(item)
        });
        menus::show(s, rows.collect(), [0.0, 0.0], tx);
        menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
        if width > menus::WIDTH {
            menus::width(s, width);
        }
        if let Some(at) = items.iter().position(|(_, on, _)| *on) {
            menus::start_at(s, at, tx);
        }
    })
}

/// A checkbox or radio button with its label. Add `on_press`.
pub fn option(key: impl IntoMemoKey, label: &str, note: &str, on: bool, radio: bool) -> El {
    let mark = mark(on, radio, true).mt(5.0);
    let mut words = col()
        .grow(1.0)
        .shrink()
        .child(self::words(label, theme::body(), false));
    if !note.is_empty() {
        words = words.child(self::words(note, theme::muted(), false));
    }
    row()
        .key(key)
        .role(if radio { "radio" } else { "checkbox" })
        .label(plain(label))
        .description(plain(note))
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .pb(4.0)
        .gap(12.0)
        .items_start()
        .child(mark)
        .child(words)
}

/// An [`option`] with a checkbox that the user cannot change now.
fn option_off(key: impl IntoMemoKey, label: &str, on: bool) -> El {
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(on)
        .disabled(true)
        .w_full()
        .pb(4.0)
        .gap(12.0)
        .items_start()
        .child(mark(on, false, false).mt(5.0))
        .child(words(label, theme::muted(), false).grow(1.0).shrink())
}

/// The box of a checkbox or the circle of a radio button, as Chromium draws them in Slack.
pub fn mark(on: bool, radio: bool, enabled: bool) -> El {
    let light = theme::is_light();
    let color = |rgb| theme::color(rgb).unwrap_or(theme::text());
    let (accent, page, edge) = match (light, enabled) {
        (_, false) => (color("#757575"), color("#3b3b3b"), color("#6b6b6b")),
        (true, true) => (color("#0075ff"), color("#ffffff"), color("#767676")),
        (false, true) => (color("#99c8ff"), color("#3b3b3b"), color("#858585")),
    };
    let shape = el()
        .size(13.0, 13.0)
        .center()
        .radius(if radio { 6.5 } else { 2.5 });
    match (on, radio) {
        (false, _) => shape.fill(page).border(1.0, edge),
        (true, false) => shape.fill(accent).child(Icon::Check.el(12.0, page)),
        (true, true) => shape
            .fill(page)
            .border(1.0, accent)
            .child(el().size(7.0, 7.0).radius(3.5).fill(accent)),
    }
}

/// Text with marks for bold, quiet, keys and links. See [`Part`].
fn words(content: &str, color: Color, bold: bool) -> El {
    let font = if bold {
        theme::PREFS_BOLD
    } else {
        theme::PREFS
    };
    styled(content, color, font)
}

pub fn styled(content: &str, color: Color, font: rune::TextStyle) -> El {
    let mut out = String::with_capacity(content.len());
    let mut spans = Vec::new();
    let mut links = Vec::new();
    let mut rest = content;
    while let Some(at) = rest.find(['*', '~', '`', '[']) {
        out.push_str(&rest[..at]);
        // Three of them are the mark for code, as text.
        if let Some(after) = rest[at..].strip_prefix("```") {
            out.push_str("```");
            rest = after;
            continue;
        }
        let mark = rest.as_bytes()[at];
        let close = if mark == b'[' { ']' } else { mark as char };
        rest = &rest[at + 1..];
        let Some((inside, after)) = rest.split_once(close) else {
            out.push(mark as char);
            continue;
        };
        let start = out.len();
        match mark {
            b'`' => {
                out.push_str("\u{2009}\u{2009}");
                let start = out.len();
                out.push_str(inside);
                let mut span = Span::new(start, out.len())
                    .size(theme::LABEL.size)
                    .color(theme::text());
                span.bg = Some(theme::surface());
                span.bg_pad = 4.0;
                spans.push(span);
                out.push_str("\u{2009}\u{2009}");
            }
            _ => {
                out.push_str(inside);
                let span = Span::new(start, out.len());
                spans.push(match mark {
                    b'*' => span.weight(700.0),
                    b'~' => span.color(theme::muted()),
                    _ => span.color(theme::link()),
                });
            }
        }
        rest = after;
        if mark == b'['
            && let Some((target, after)) =
                rest.strip_prefix('(').and_then(|rest| rest.split_once(')'))
        {
            links.push(Link::new(start..out.len(), target.to_owned()));
            rest = after;
        }
    }
    out.push_str(rest);
    let mut element = rich(out, spans).font(font).color(color).w_full().wrap();
    if !links.is_empty() {
        for link in links {
            element = element.link(link);
        }
        element = element.on_link(|s: &mut State, target, tx| follow(s, target, tx));
    }
    element
}

/// The text of [`words`] for a screen reader.
fn plain(content: &str) -> String {
    let mut out = String::new();
    let mut hidden = false;
    let mut last = ' ';
    for c in content.chars() {
        match c {
            '(' if last == ']' => hidden = true,
            ')' if hidden => hidden = false,
            '*' | '~' | '`' | '[' | ']' => {}
            _ if hidden => {}
            c => out.push(c),
        }
        last = c;
    }
    out
}

fn follow(s: &mut State, target: &str, tx: &mut Tx) {
    match target {
        "Profile" => {
            overlay::close(s, tx);
            let me = s.store().me.clone();
            s.open_profile(&me, tx);
        }
        "Status" => profile::open_status(s, tx),
        "Shortcuts" => {
            overlay::close(s, tx);
            s.enter_card(false);
            s.open_pane(Some(crate::state::Pane::Shortcuts), tx);
        }
        "Folder" => plugins::open_folder(s, tx),
        address if address.contains("://") => s.open_url(address, tx),
        target => match target.strip_prefix("user:") {
            Some(user) => {
                overlay::close(s, tx);
                s.open_profile(&Id::new(user), tx);
            }
            None => go(s, target),
        },
    }
}

/// The text of a field: what the user typed, or what the setting has.
fn field_text(s: &State, key: &str, value: &str) -> TextEdit {
    let edited = s.settings.fields.get(key).cloned();
    edited.unwrap_or_else(|| TextEdit::new(value))
}

/// A text field that gives its text to `done` when the user leaves it or presses Enter.
fn field(
    s: &State,
    key: &str,
    label: &str,
    hint: &str,
    value: &str,
    lines: f32,
    done: impl Fn(&mut State, String, &mut Tx) + Clone + 'static,
) -> El {
    let edit = field_text(s, key, value);
    let input = text_input(&edit, theme::BODY)
        .key(key)
        .label(label)
        .color(theme::text())
        .placeholder(hint, theme::faint())
        .w_full()
        .px(12.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, 0.0, theme::link());
    let input = if lines > 1.0 {
        input
            .py(8.0)
            .h(lines * theme::BODY.line_height + 16.0)
            .return_inserts_newline(true)
    } else {
        input.h(36.0).single_line().align_y(Align::Center)
    };
    let (owner, start) = (key.to_owned(), value.to_owned());
    let taken = owner.clone();
    let finish = move |s: &mut State, tx: &mut Tx| {
        if let Some(edit) = s.settings.fields.get(&taken)
            && edit.text != start
        {
            done(s, edit.text.clone(), tx);
        }
    };
    let input = input
        .on_edit(move |s: &mut State| {
            let first = edit.clone();
            s.settings
                .fields
                .entry(owner.clone())
                .or_insert_with(|| first)
        })
        .on_focus_lost(finish.clone());
    if lines > 1.0 {
        input
    } else {
        input.on_submit(finish)
    }
}

#[cfg(test)]
mod tests;

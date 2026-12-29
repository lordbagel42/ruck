//! Suggestions while the user types `@`, `#`, `:` or `/`.

use std::borrow::Cow;
use std::cell::Cell;
use std::rc::Rc;

use ruck_slack::body::{Broadcast, Inline, Style};
use ruck_slack::engine::Cmd;
use ruck_slack::model::{AppAction, Command};
use ruck_slack::store::rank;
use ruck_slack::{Id, emoji};
use rune::{Align, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, text};
use rustc_hash::FxHashMap;

use super::{Spot, actions, draft};
use crate::icons::Icon;
use crate::messages::body;
use crate::state::State;
use crate::{blocks, canvas, theme, ui};

const LIMIT: usize = 30;
/// How long the user must rest before the network is asked, in seconds.
const REST: f64 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    People,
    Channels,
    Emoji,
    Commands,
}

#[derive(Clone, Debug, PartialEq)]
enum Choice {
    /// A mention, channel or emoji, which becomes a pill.
    Item(Inline),
    /// A slash command.
    Command(Command),
    /// A shortcut of an app, which runs at once.
    Action(AppAction),
    /// A shortcut of Slack's own.
    Own(actions::Shortcut),
}

/// People who matter more here, with a higher number for those who matter most.
type Near = Rc<FxHashMap<Id, u8>>;

/// Where the list goes. To read the caret makes the page draw twice for each key, so this keeps
/// the place while the message box does not move and the words before the caret do not change.
#[derive(Clone, Copy)]
struct Place {
    trigger: [f32; 4],
    message_box: [f32; 4],
    /// How much text was before the caret. The caret is from the frame before, so the second
    /// look at the same text is the right one.
    typed: usize,
    settled: bool,
}

impl Place {
    /// Whether this place was worked out for the same box and the same words, and still lies
    /// over the field it belongs to. The caret it was read from can be one of the text before,
    /// so a place must not outlive the words or the line it was read from.
    fn holds(&self, message_box: [f32; 4], field: [f32; 4], typed: usize) -> bool {
        if self.message_box != message_box || self.typed != typed {
            return false;
        }
        let (left, top) = (field[0], field[1]);
        let (right, bottom) = (left + field[2].max(0.0), top + field[3].max(0.0));
        let [x, y, ..] = self.trigger;
        (top..=bottom).contains(&y) && x >= left - 24.0 && x <= right
    }
}

/// The field that the list belongs to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Field {
    /// A message box.
    Box(Spot),
    /// A paragraph or cell of a canvas.
    Canvas(canvas::Spot),
}

impl Field {
    /// The conversation whose people come first.
    fn channel(&self) -> &str {
        match self {
            Self::Box(spot) => &spot.channel,
            Self::Canvas(_) => "",
        }
    }

    fn is_canvas(&self) -> bool {
        matches!(self, Self::Canvas(_))
    }

    fn key(&self) -> String {
        match self {
            Self::Box(spot) => super::key(spot),
            Self::Canvas(spot) => spot.key(),
        }
    }

    /// What the list goes over where the caret has no place yet.
    fn box_key(&self) -> String {
        match self {
            Self::Box(spot) => super::box_key(spot),
            Self::Canvas(spot) => spot.key(),
        }
    }

    fn text<'a>(&self, s: &'a State) -> Option<&'a TextEdit> {
        match self {
            Self::Box(spot) => s.composer.text(spot),
            Self::Canvas(spot) => s.canvas.edit(spot),
        }
    }

    fn text_mut<'a>(&self, s: &'a mut State) -> Option<&'a mut TextEdit> {
        match self {
            Self::Box(spot) => Some(s.composer.text_mut(spot)),
            Self::Canvas(spot) => s.canvas.edit_mut(spot),
        }
    }

    /// Call before and after a choice changes the text.
    fn changes(&self, s: &mut State) {
        if let Self::Canvas(spot) = self {
            canvas::changes(s, spot);
        }
    }

    fn changed(&self, s: &mut State, tx: &mut Tx) {
        match self {
            Self::Box(spot) => super::changed(s, spot, tx),
            Self::Canvas(spot) => canvas::changed(s, spot, tx),
        }
    }
}

struct Menu {
    field: Field,
    kind: Kind,
    /// Where the `@` is in the text.
    from: usize,
    query: String,
    choices: Vec<Choice>,
    active: usize,
    /// The user went to the active row with a key or the pointer.
    chosen: bool,
    near: Near,
    place: Cell<Option<Place>>,
    /// The names that the choices came from. Newer ones may give better choices.
    version: u64,
}

#[derive(Default)]
pub struct Ui {
    menu: Option<Menu>,
    /// A trigger that the user closed the list of.
    closed: Option<(Field, usize)>,
    /// When to ask the network, and what for.
    ask: Option<(f64, Kind, String)>,
    asked: String,
    commands_asked: bool,
}

impl Ui {
    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.menu.as_ref().map_or(0, |menu| menu.choices.len())
    }

    pub fn close(&mut self) {
        self.menu = None;
        self.ask = None;
    }
}

/// Finds the trigger before the caret, and what follows it.
fn trigger(text: &str, caret: usize) -> Option<(Kind, usize, &str)> {
    let line = text[..caret].rfind('\n').map_or(0, |at| at + 1);
    if line == 0 && text.starts_with('/') && !text[..caret].contains(' ') {
        return Some((Kind::Commands, 0, &text[1..caret]));
    }
    // A name can have a space in it, so this looks past some words.
    let mut spaces = 0;
    for (at, c) in text[line..caret].char_indices().rev() {
        let at = line + at;
        let kind = match c {
            '@' => Kind::People,
            '#' => Kind::Channels,
            ':' => Kind::Emoji,
            c if c.is_whitespace() => {
                spaces += 1;
                if spaces > 2 {
                    return None;
                }
                continue;
            }
            _ => continue,
        };
        let query = &text[at + 1..caret];
        let before = text[..at].chars().next_back();
        let starts = before.is_none_or(|c| !c.is_alphanumeric() && c != ':' && c != '/');
        let fits = match kind {
            Kind::Emoji => query.chars().count() >= 2 && spaces == 0,
            Kind::Channels => spaces == 0,
            _ => !query.starts_with(' ') && query.len() < 40,
        };
        return (starts && fits).then_some((kind, at, query));
    }
    None
}

/// The text or the caret changed: opens, updates or closes the list.
pub fn update(s: &mut State, field: &Field, tx: &mut Tx) {
    let Some(edit) = field.text(s) else {
        return s.composer.complete.close();
    };
    let caret = edit.focus;
    let found = (edit.anchor == caret && !edit.is_composing() && !super::in_code(edit))
        .then(|| trigger(&edit.text, caret))
        .flatten()
        // In a canvas a slash opens the list of blocks.
        .filter(|(kind, ..)| *kind != Kind::Commands || !field.is_canvas())
        // The trigger must be typed text, not a part of a mention.
        .filter(|(_, at, _)| !edit.pills().any(|(range, _)| range.contains(at)));
    let Some((kind, from, query)) = found else {
        s.composer.complete.close();
        s.composer.complete.closed = None;
        return;
    };
    let query = query.to_owned();
    let ui = &mut s.composer.complete;
    if ui
        .closed
        .as_ref()
        .is_some_and(|(at, trigger)| at == field && *trigger == from)
    {
        return;
    }
    if kind == Kind::Commands && !ui.commands_asked {
        ui.commands_asked = true;
        s.send(Cmd::Commands);
    }
    let same = s.composer.complete.menu.as_ref();
    let same = same.filter(|menu| menu.field == *field && menu.from == from && menu.kind == kind);
    let place = Cell::new(same.and_then(|menu| menu.place.get()));
    // The people who are near stay the same while the user writes one name.
    let near = match same {
        Some(menu) => menu.near.clone(),
        None if kind == Kind::People => Rc::new(near(s, field.channel())),
        None => Near::default(),
    };
    let choices = find(s, field, kind, &query, &near);
    let version = s.store().names_version;
    let ui = &mut s.composer.complete;
    let asks =
        matches!(kind, Kind::People | Kind::Channels | Kind::Emoji) && query.chars().count() >= 2;
    if asks && query != ui.asked {
        let due = tx.clock() + REST;
        ui.ask = Some((due, kind, query.clone()));
        tx.wake_at(due);
    }
    let menu = Menu {
        field: field.clone(),
        kind,
        from,
        query,
        choices,
        active: 0,
        chosen: false,
        near,
        place,
        version,
    };
    ui.menu = Some(menu);
}

/// Asks the network once the user rests, and shows what it found. Returns whether the list changed.
pub fn tick(s: &mut State, now: f64) -> bool {
    let ui = &mut s.composer.complete;
    if let Some((_, kind, query)) = ui.ask.take_if(|(due, ..)| *due <= now) {
        ui.asked.clone_from(&query);
        s.send(match kind {
            Kind::Channels => Cmd::FindChannels { query },
            Kind::Emoji => Cmd::FindEmoji { query },
            _ => {
                s.send(Cmd::FindGroups {
                    query: query.clone(),
                });
                Cmd::FindUsers { query }
            }
        });
    }
    let version = s.store().names_version;
    let Some(menu) = &s.composer.complete.menu else {
        return false;
    };
    let commands = menu.kind == Kind::Commands && menu.choices.is_empty();
    if menu.version == version && !commands {
        return false;
    }
    let choices = find(s, &menu.field, menu.kind, &menu.query, &menu.near);
    let Some(menu) = &mut s.composer.complete.menu else {
        return false;
    };
    menu.version = version;
    if menu.choices == choices {
        return false;
    }
    // The choice the user is on must not move to someone else.
    let active = menu.choices.get(menu.active).cloned();
    let kept = active.and_then(|active| choices.iter().position(|choice| *choice == active));
    menu.active = kept.filter(|_| menu.chosen).unwrap_or(0);
    menu.chosen &= menu.active > 0;
    menu.choices = choices;
    true
}

/// People who talked here come first, then people the user talks to.
fn near(s: &State, channel: &str) -> FxHashMap<Id, u8> {
    let store = s.store();
    let mut near = FxHashMap::<Id, u8>::default();
    for channel in store.channels() {
        if let Some(user) = channel.user.as_ref().filter(|_| channel.is_open) {
            near.insert(user.clone(), 1);
        }
    }
    for member in store.members(channel).into_iter().flatten() {
        *near.entry(member.clone()).or_default() += 1;
    }
    let recent = store.timeline(channel);
    let recent = recent
        .map(|timeline| &timeline.messages[..])
        .unwrap_or_default();
    for message in recent.iter().rev().take(60) {
        if let Some(user) = &message.user {
            near.insert(user.clone(), 4);
        }
    }
    near.remove(&store.me);
    near
}

fn find(
    s: &State,
    field: &Field,
    kind: Kind,
    query: &str,
    near: &FxHashMap<Id, u8>,
) -> Vec<Choice> {
    let store = s.store();
    let query = query.to_lowercase();
    let style = Style::default();
    match kind {
        Kind::People => {
            let mut out: Vec<Choice> = Vec::new();
            let people = store.find_users(&query, LIMIT, near);
            out.extend(
                people
                    .into_iter()
                    .map(|id| Choice::Item(Inline::User(id, style))),
            );
            // A canvas can name people, but it cannot call them.
            if field.is_canvas() {
                return out;
            }
            let groups = store.usergroups.iter().filter(|group| {
                let names = format!("{}\n{}", group.handle, group.name).to_lowercase();
                rank(&names, &query).is_some()
            });
            let groups = groups.map(|group| {
                Choice::Item(Inline::Usergroup {
                    id: group.id.clone(),
                    handle: Some(group.handle.clone()),
                })
            });
            // Groups and broadcasts reach many people, so they come first only on purpose.
            let at = if query.is_empty() {
                5.min(out.len())
            } else {
                0
            };
            let dm = store
                .channel(field.channel())
                .is_some_and(|channel| channel.is_dm());
            let everyone = [Broadcast::Here, Broadcast::Channel, Broadcast::Everyone];
            let broadcasts = everyone
                .into_iter()
                .filter(|kind| !dm && kind.name().starts_with(&query))
                .map(|kind| Choice::Item(Inline::Broadcast(kind)));
            let extra: Vec<Choice> = groups.take(5).chain(broadcasts).collect();
            out.splice(at..at, extra);
            out
        }
        Kind::Channels => {
            let mut found: Vec<(u8, bool, bool, &str, &Id)> = store
                .channels()
                .filter(|channel| !channel.is_dm() && !channel.is_archived)
                .filter_map(|channel| {
                    let rank = rank(&channel.name, &query)?;
                    let muted = store.is_muted(&channel.id);
                    Some((rank, !channel.is_member, muted, &*channel.name, &channel.id))
                })
                .collect();
            if found.len() > LIMIT {
                found.select_nth_unstable(LIMIT);
                found.truncate(LIMIT);
            }
            found.sort_unstable();
            let item =
                |id: Id, name: Option<String>| Choice::Item(Inline::Channel { id, name, style });
            let mut out: Vec<Choice> = found
                .into_iter()
                .map(|(.., id)| item(id.clone(), None))
                .collect();
            for (id, name) in s.plugins.find_channels(&query) {
                if store.channel(&id).is_none() && out.len() < LIMIT {
                    out.push(item(id, Some(name)));
                }
            }
            out
        }
        Kind::Emoji => {
            let names = crate::emoji_picker::find(&store, &query, LIMIT);
            let tone = store.skin_tone;
            let item = |name: &String| Choice::Item(Inline::Emoji(emoji::with_tone(name, tone)));
            names.iter().map(item).collect()
        }
        Kind::Commands => {
            // Commands first, then the best matches.
            let mut found: Vec<(bool, u8, String, Choice)> = Vec::new();
            for command in actions::commands(s, &query) {
                let name = command.name.clone();
                found.push((false, 0, name, Choice::Command(command)));
            }
            // A thread has no place for them in Slack either.
            let in_thread = matches!(field, Field::Box(spot) if spot.thread.is_some());
            let actions = store.app_actions.iter();
            let actions = actions.filter(|action| !action.on_message && !in_thread);
            for action in actions {
                let name = action.name.to_lowercase();
                let names = format!("{name}\n{}", action.app_name.to_lowercase());
                if let Some(rank) = rank(&names, &query) {
                    found.push((true, rank, name, Choice::Action(action.clone())));
                }
            }
            if let Field::Box(spot) = field {
                for (rank, own) in actions::shortcuts(s, spot, &query) {
                    found.push((true, rank, own.label.to_lowercase(), Choice::Own(own)));
                }
            }
            found.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
            found.into_iter().map(|(.., choice)| choice).collect()
        }
    }
}

/// Handles the keys that move in the list. Returns whether the list took the key.
pub fn on_key(s: &mut State, field: &Field, event: &KeyEvent, tx: &mut Tx) -> bool {
    let ui = &mut s.composer.complete;
    let Some(menu) = ui
        .menu
        .as_mut()
        .filter(|menu| menu.field == *field && !menu.choices.is_empty())
    else {
        return false;
    };
    if event.mods.cmd || event.mods.alt || (event.mods.shift && event.key != Key::Tab) {
        return false;
    }
    let count = menu.choices.len();
    match &event.key {
        // The first one only takes the row that Enter would take anyway.
        Key::Down if !menu.chosen => menu.chosen = true,
        Key::Down => menu.active = (menu.active + 1) % count,
        Key::Up => {
            menu.active = (menu.active + count - 1) % count;
            menu.chosen = true;
        }
        Key::Tab | Key::Enter => {
            // A complete command runs. A list that Enter would change goes first.
            let whole = matches!(&menu.choices[menu.active], Choice::Command(command) if command.name[1..] == menu.query);
            if whole && event.key == Key::Enter {
                ui.close();
                return false;
            }
            let at = menu.active;
            accept(s, at, tx);
            return true;
        }
        Key::Escape => {
            ui.closed = Some((field.clone(), menu.from));
            ui.close();
            return true;
        }
        // The full name of one person and a space make a mention, as in Slack.
        Key::Text(typed) if typed == " " && menu.kind == Kind::People => {
            let query = menu.query.to_lowercase();
            let choices = menu.choices.clone();
            let mut labels = choices.iter().filter_map(|choice| match choice {
                Choice::Item(item) => Some(draft::pill(s, item)?.1[1..].to_lowercase()),
                _ => None,
            });
            let whole = labels.next().is_some_and(|label| label == query)
                && !labels.any(|label| label.starts_with(&query));
            if whole {
                accept(s, 0, tx);
            }
            return whole;
        }
        _ => return false,
    }
    if let Some(menu) = &s.composer.complete.menu {
        tx.scroll_into_view_in("complete-list", format!("choice-{}", menu.active));
    }
    true
}

fn accept(s: &mut State, at: usize, tx: &mut Tx) {
    let Some(menu) = s.composer.complete.menu.take() else {
        return;
    };
    s.composer.complete.ask = None;
    let Some(choice) = menu.choices.get(at) else {
        return;
    };
    if let Choice::Action(_) | Choice::Own(_) = choice {
        if let Some(edit) = menu.field.text_mut(s) {
            let end = edit.focus.max(menu.from);
            edit.set_selection(menu.from, end);
            edit.insert("");
        }
        menu.field.changed(s, tx);
        match (choice, &menu.field) {
            (Choice::Action(action), _) => blocks::run_action(s, action, None, tx),
            (Choice::Own(own), Field::Box(spot)) => own.run(s, spot, tx),
            _ => {}
        }
        return;
    }
    let pill = match choice {
        Choice::Item(item) => draft::pill(s, item),
        _ => None,
    };
    menu.field.changes(s);
    let Some(edit) = menu.field.text_mut(s) else {
        return;
    };
    let end = edit.focus.max(menu.from);
    let space = !edit.text[end..].starts_with(' ');
    edit.undo_group(|edit| {
        match (choice, pill) {
            (_, Some((id, label))) => edit.replace_with_pill(menu.from..end, id, &label),
            (Choice::Command(command), _) => {
                edit.set_selection(0, end);
                edit.insert(&command.name);
            }
            _ => {}
        }
        if space {
            edit.insert(" ");
        }
    });
    menu.field.changed(s, tx);
    tx.focus(menu.field.key(), false);
}

/// The place from the look before, while it still describes the same box, field and words.
fn reuse(
    last: Option<&Place>,
    message_box: [f32; 4],
    field: [f32; 4],
    typed: usize,
) -> Option<[f32; 4]> {
    let place = last?;
    (place.settled && place.holds(message_box, field, typed)).then_some(place.trigger)
}

/// Where the text that the list completes begins, as `[x, y, w, h]` in window points.
fn trigger_place(s: &State, menu: &Menu, cx: &mut Cx<State>) -> Option<[f32; 4]> {
    let message_box = cx.layout(&menu.field.box_key())?;
    let field = cx.layout(&menu.field.key())?;
    let edit = menu.field.text(s)?;
    let last = menu.place.get();
    if let Some(trigger) = reuse(last.as_ref(), message_box, field, edit.focus) {
        return Some(trigger);
    }
    let [x, y, w, h] = cx.caret(&menu.field.key())?;
    // The caret can still be the one of the text from the frame before, so keep the list over
    // the field it belongs to.
    let (left, top) = (field[0], field[1]);
    let (right, bottom) = (left + field[2].max(0.0), top + field[3].max(0.0));
    let (x, y) = (x.clamp(left, right), y.clamp(top, bottom));
    let typed = edit.text.get(menu.from..edit.focus)?;
    let (width, _) = rune::text::measure(typed, &[], theme::BODY, None);
    let trigger = [(x - width - 16.0).max(8.0), y, w, h];
    let same = last.is_some_and(|place| place.holds(message_box, field, edit.focus));
    menu.place.set(Some(Place {
        trigger,
        message_box,
        typed: edit.focus,
        settled: same,
    }));
    Some(trigger)
}

/// The key of the suggestion that Return takes, while the list of this message box is open.
pub fn chosen(s: &State, spot: &Spot) -> Option<String> {
    let menu = s.composer.complete.menu.as_ref()?;
    let here = matches!(&menu.field, Field::Box(field) if field == spot);
    (here && !menu.choices.is_empty()).then(|| format!("choice-{}", menu.active))
}

pub fn view(s: &State, cx: &mut Cx<State>) -> Option<El> {
    let menu = s.composer.complete.menu.as_ref()?;
    if menu.choices.is_empty() {
        return None;
    }
    let height = |choice: Option<&Choice>| match choice {
        Some(Choice::Command(_) | Choice::Action(_) | Choice::Own(_)) => 60.0,
        _ => 32.0,
    };
    let rows = col()
        .key("complete-rows")
        .growth(Default::default())
        .w_full()
        .virtual_rows(
            menu.choices.len(),
            32.0,
            |_: &State, at| Cow::Owned(format!("choice-{at}")),
            |s: &State, at| {
                let menu = s.composer.complete.menu.as_ref();
                let choice = menu.and_then(|menu| Some((menu, menu.choices.get(at)?)));
                choice.map_or_else(el, |(menu, choice)| choice_view(s, menu, at, choice))
            },
        )
        .virtual_row_heights(move |s: &State, at| {
            let menu = s.composer.complete.menu.as_ref();
            height(menu.and_then(|menu| menu.choices.get(at)))
        });
    let tall = if menu.kind == Kind::Commands {
        262.0
    } else {
        220.0
    };
    let list = ui::surface(col())
        .key("complete")
        .role("listbox")
        .label("Suggestions");
    let list = match trigger_place(s, menu, cx) {
        Some(place) => list.anchored_rect_fit(place, Side::Top, Align::Start, 4.0),
        None => list.anchored_fit(menu.field.box_key(), Side::Top, Align::Start, 0.0),
    };
    Some(
        // It moves to the left in a narrow place, and ends with the box.
        list.anchored_flip_align(false)
            .anchored_margin(20.0)
            .min_w(if menu.kind == Kind::Commands {
                501.0
            } else {
                420.0
            })
            .max_w(if menu.kind == Kind::Commands {
                501.0
            } else {
                556.0
            })
            .max_h(tall)
            .min_h(0.0)
            .child(ui::scroller("complete-list").child(col().w_full().py(8.0).child(rows))),
    )
}

fn choice_view(s: &State, menu: &Menu, at: usize, choice: &Choice) -> El {
    let active = at == menu.active;
    let chosen = active && menu.chosen;
    let [ink, faint] = if chosen {
        [theme::white(1.0); 2]
    } else {
        [theme::text(), theme::muted()]
    };
    let store = s.store();
    let name = |label: String| text(label).font(theme::BODY_BOLD).color(ink);
    let soft = |label: String| {
        let label = text(label).font(theme::BODY).color(faint);
        label.shrink().truncate()
    };
    let icon = |icon: Icon| el().size(20.0, 20.0).center().child(icon.el(18.0, faint));
    let mut side = None;
    let line = row()
        .key(format!("choice-{at}"))
        .role("option")
        .a11y_selected(active)
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(32.0)
        .px(16.0)
        .gap(8.0)
        .center_y();
    let two = |line: El, title: String, kind: &str, app: &str, about: &str| {
        // An app has the picture of its bot. Only a few conversations are with bots.
        let bot = store.channels().find_map(|channel| {
            let user = store.user(channel.user.as_ref()?)?;
            (!app.is_empty() && user.is_bot && user.real_name == app).then_some(&**user)
        });
        let mark = match bot {
            Some(bot) => ui::avatar(&s.pictures, Some(bot), 20.0),
            None if app.is_empty() => icon(Icon::Slack),
            None => icon(Icon::Apps),
        };
        let owner = if app.is_empty() {
            "Slack".to_owned()
        } else {
            format!("{kind} · {app}")
        };
        let mut words = owner.clone();
        if !about.is_empty() {
            words.push_str(" · ");
            words.push_str(about);
        }
        line.h(60.0).child(mark.mb(20.0)).child(
            col().shrink().child(name(title).w_full().truncate()).child(
                rune::rich(words, vec![rune::Span::new(0, owner.len()).weight(700.0)])
                    .font(theme::LABEL)
                    .color(faint)
                    .shrink()
                    .truncate(),
            ),
        )
    };
    let line = match choice {
        Choice::Action(action) => two(
            line,
            action.name.clone(),
            "Shortcut",
            &action.app_name,
            &action.description,
        ),
        Choice::Own(own) => two(line, own.label.to_owned(), "", "", ""),
        Choice::Command(command) => {
            let title = format!("{} {}", command.name, command.usage);
            let title = title.trim_end().to_owned();
            two(line, title, "Command", &command.app, &command.description)
        }
        Choice::Item(item) => match item {
            Inline::User(id, _) => {
                let user = store.user(id).cloned();
                let shown = s.user_name(id).to_string();
                let real = user.as_ref().map(|user| user.real_name.clone());
                let real = real.filter(|real| !real.is_empty() && *real != shown);
                let mut status = Vec::new();
                if let Some(user) = &user {
                    if !user.status_emoji.is_empty() {
                        status.push(body::emoji(s, &user.status_emoji, 16.0));
                    }
                    if !user.status_text.is_empty() {
                        status.push(soft(user.status_text.clone()));
                    }
                }
                let members = store.members(menu.field.channel());
                let dm = store
                    .channel(menu.field.channel())
                    .is_some_and(|channel| channel.is_dm());
                if !dm && members.is_some_and(|members| !members.contains(id)) {
                    side = Some("Not in channel");
                }
                line.child(ui::avatar(&s.pictures, user.as_deref(), 20.0))
                    .child(name(shown))
                    .child(ui::presence_dot(store.is_active(id), 9.0))
                    .children(real.map(soft))
                    .children((*id == store.me).then(|| soft("(you)".into())))
                    .children(
                        (!status.is_empty())
                            .then(|| row().ml(4.0).gap(4.0).center_y().shrink().children(status)),
                    )
            }
            Inline::Usergroup { id, .. } => {
                let group = store.usergroup(id);
                let group = group.cloned().unwrap_or_default();
                let count = ui::count(group.count as usize, "member");
                line.child(icon(Icon::People))
                    .child(name(format!("@{}", group.handle)))
                    .child(soft(format!("{} • {count}", group.name)))
            }
            Inline::Broadcast(kind) => {
                let about = match kind {
                    Broadcast::Here => "Notify every online member in this channel.",
                    Broadcast::Channel => "Notify everyone in this channel.",
                    Broadcast::Everyone => "Notify everyone in your workspace.",
                };
                line.child(icon(Icon::Megaphone))
                    .child(name(format!("@{}", kind.name())))
                    .child(soft(about.to_owned()))
            }
            Inline::Channel { id, .. } => {
                let channel = store.channel(id);
                let private = channel
                    .is_some_and(|channel| channel.kind == ruck_slack::model::ChannelKind::Private);
                if channel.is_some_and(|channel| !channel.is_member) {
                    side = Some("Not in channel");
                }
                line.child(icon(if private { Icon::Lock } else { Icon::Hash }))
                    .child(name(s.channel_name(id).to_string()).shrink().truncate())
            }
            Inline::Emoji(shortcode) => {
                let code = format!(":{}:", emoji::split_tone(shortcode).0);
                let query = menu.query.to_lowercase();
                // The letters that the user typed stand out.
                let typed = code.find(&query).map(|from| {
                    let [ink, wash] = if chosen {
                        [theme::hex(0x0b_4c_8c), theme::hex(0xf2_c7_44)]
                    } else {
                        [theme::orange(), theme::mention_wash()]
                    };
                    rune::Span::new(from, from + query.len())
                        .color(ink)
                        .bg(wash, 0.0)
                });
                line.child(
                    el().size(22.0, 22.0)
                        .center()
                        .child(body::emoji(s, shortcode, 20.0)),
                )
                .child(
                    rune::rich(code, typed.into_iter().collect())
                        .font(theme::BODY)
                        .color(ink)
                        .shrink()
                        .truncate(),
                )
            }
            _ => line,
        },
    };
    let line = line
        .child(el().grow(1.0).min_w(16.0))
        .children(side.map(|side| text(side).font(theme::LABEL).color(faint)))
        .children((active && !chosen).then(|| {
            text("Enter")
                .font(theme::LABEL)
                .color(theme::text())
                .ml(8.0)
                .px(4.0)
                .radius(4.0)
                .fill(theme::bg())
        }));
    let line = if chosen {
        line.fill(theme::accent())
    } else if active {
        line.fill(theme::surface())
    } else {
        line
    };
    line.on_pointer_move(move |s: &mut State, _| {
        if let Some(menu) = &mut s.composer.complete.menu {
            menu.active = at;
            menu.chosen = true;
        }
    })
    .on_press(move |s: &mut State, tx: &mut Tx| accept(s, at, tx))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_kept_only_for_the_same_words() {
        let place = Place {
            trigger: [100.0, 20.0, 1.5, 23.0],
            message_box: [0.0, 0.0, 300.0, 40.0],
            typed: 4,
            settled: true,
        };
        let field = [50.0, 10.0, 300.0, 40.0];
        let last = Some(&place);
        assert_eq!(
            reuse(last, place.message_box, field, 4),
            Some(place.trigger)
        );
        assert_eq!(reuse(last, place.message_box, field, 5), None);
        assert_eq!(reuse(last, [0.0, 10.0, 300.0, 40.0], field, 4), None);
        assert_eq!(
            reuse(last, place.message_box, [50.0, 64.0, 300.0, 40.0], 4),
            None
        );
        assert_eq!(reuse(None, place.message_box, field, 4), None);
        let waiting = Place {
            settled: false,
            ..place
        };
        assert_eq!(reuse(Some(&waiting), place.message_box, field, 4), None);
    }

    #[test]
    fn a_trigger_needs_a_word_boundary() {
        let find = |text: &str| {
            trigger(text, text.len()).map(|(kind, at, query)| (kind, at, query.to_owned()))
        };
        assert_eq!(find("hi @ada"), Some((Kind::People, 3, "ada".into())));
        assert_eq!(find("@ada lov"), Some((Kind::People, 0, "ada lov".into())));
        assert_eq!(find("(#gen"), Some((Kind::Channels, 1, "gen".into())));
        assert_eq!(find("a\n:ta"), Some((Kind::Emoji, 2, "ta".into())));
        assert_eq!(find("/rem"), Some((Kind::Commands, 0, "rem".into())));
        for none in [
            "me@host", "a@b.c", "10:30", ":t", "@ ada", "#a b", "x /rem", "/rem a", "a::ta",
            "http://x",
        ] {
            assert_eq!(find(none), None, "{none}");
        }
    }
}

//! Menus for messages, people and conversations. Other views show their own with [`show`].

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use ruck_plugins::{self as plugins, Place};
use ruck_slack::engine::{Cmd, Todo};
use ruck_slack::model::{Channel, Delivery, Message, User};
use ruck_slack::{Id, Ts};
use rune::{Align, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, text, text_input};
use rune_headless::MenuAimTracker;

use crate::icons::Icon;
use crate::overlay::{self, Confirm, Overlay, Run};
use crate::state::{Page, Pane, State};
use crate::{
    blocks, composer, details, emoji_picker, header, messages, profile, search, sections, settings,
    switcher, theme, times,
    ui::{self, Look},
};

/// What the open menu acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Message { channel: Id, ts: Ts },
    User(Id),
    Channel(Id),
}

/// One line of a menu.
pub enum Row {
    Item(Item),
    Line,
    /// A quiet line that names what follows.
    Heading(String),
    /// Anything else, such as the user's picture and status.
    View(fn(&State) -> El),
}

/// Makes the lines of a menu that opens from an item.
pub type More = Rc<dyn Fn(&State) -> Vec<Row>>;

pub struct Item {
    pub label: String,
    pub icon: Option<Icon>,
    /// Shows this emoji in place of the icon.
    pub emoji: String,
    /// The address of the picture of an app. Empty for one without a picture.
    pub app: Option<Box<str>>,
    /// Whose picture it shows.
    pub user: Option<Id>,
    pub danger: bool,
    /// Grey, and does nothing.
    pub off: bool,
    /// The choice that holds now. It shows a check mark.
    pub active: bool,
    /// A second line that explains it.
    pub detail: Option<String>,
    /// The keys that do the same, at the right. One letter also works while the menu is open.
    pub keys: Option<String>,
    pub more: Option<More>,
    /// Leads out of the app. An icon at the right says so.
    pub outside: bool,
    /// The last word of the label, when it is bold.
    pub bold: &'static str,
    /// Shows a switch at the right.
    pub switch: Option<bool>,
    /// Shows a checkbox. The menu stays open, so that the user can change more than one.
    pub tick: Option<bool>,
    /// Shows it small and blue, at the foot of a menu.
    pub link: bool,
    /// Shows the icon large on a plate, for a menu of a few big choices.
    pub plate: bool,
    /// Makes the plate round, with this fill and icon colour.
    pub tint: Option<[rune::Color; 2]>,
    pub run: Run,
}

impl Item {
    pub fn new(
        label: impl Into<String>,
        icon: Icon,
        run: impl Fn(&mut State, &mut Tx) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
            emoji: String::new(),
            app: None,
            user: None,
            danger: false,
            off: false,
            active: false,
            detail: None,
            keys: None,
            more: None,
            outside: false,
            bold: "",
            switch: None,
            tick: None,
            plate: false,
            link: false,
            tint: None,
            run: Rc::new(run),
        }
    }

    /// An item without an icon, for a list of choices.
    pub fn plain(label: impl Into<String>, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self {
            icon: None,
            ..Self::new(label, Icon::Check, run)
        }
    }

    /// An item that opens a second menu.
    pub fn more(label: impl Into<String>, rows: impl Fn(&State) -> Vec<Row> + 'static) -> Self {
        Self {
            more: Some(Rc::new(rows)),
            ..Self::plain(label, |_, _| {})
        }
    }

    pub fn outside(mut self) -> Self {
        self.outside = true;
        self
    }

    pub fn bold(mut self, word: &'static str) -> Self {
        self.bold = word;
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn app(mut self, picture: &str) -> Self {
        self.app = Some(picture.into());
        self
    }

    pub fn emoji(mut self, emoji: &str) -> Self {
        emoji.clone_into(&mut self.emoji);
        self
    }

    pub fn user(mut self, user: Id) -> Self {
        self.user = Some(user);
        self
    }

    pub fn off(mut self, off: bool) -> Self {
        self.off = off;
        self
    }

    pub fn checked(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    pub fn switch(mut self, on: bool) -> Self {
        self.switch = Some(on);
        self
    }

    pub fn tick(mut self, on: bool) -> Self {
        self.tick = Some(on);
        self
    }

    pub fn tint(mut self, tint: [rune::Color; 2]) -> Self {
        self.tint = Some(tint);
        self.plate()
    }

    pub fn link(mut self) -> Self {
        self.link = true;
        self
    }

    pub fn plate(mut self) -> Self {
        self.plate = true;
        self
    }

    fn has_key(&self, key: &str) -> bool {
        let keys = self.keys.as_deref();
        keys.is_some_and(|keys| keys.eq_ignore_ascii_case(key))
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

impl From<Item> for Row {
    fn from(item: Item) -> Self {
        Self::Item(item)
    }
}

/// A menu, or one that opened from an item of the menu before it.
struct Level {
    rows: Vec<Row>,
    /// The row that Enter runs.
    active: Option<usize>,
}

impl Level {
    fn new(rows: Vec<Row>) -> Self {
        Self { rows, active: None }
    }

    /// Moves to the next item in a direction, past lines and around the ends.
    fn step(&mut self, back: bool) {
        let count = self.rows.len();
        let last = count.saturating_sub(1);
        let mut at = self.active.unwrap_or(if back { 0 } else { last });
        for _ in 0..count {
            at = if back {
                (at + count - 1) % count
            } else {
                (at + 1) % count
            };
            if matches!(self.rows[at], Row::Item(_)) {
                self.active = Some(at);
                return;
            }
        }
    }

    fn item(&self) -> Option<&Item> {
        match self.rows.get(self.active?)? {
            Row::Item(item) => Some(item),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Ui {
    pub target: Option<Target>,
    /// Where the menu opens, in window points.
    at: [f32; 2],
    over: bool,
    /// The button that opened it, where there is one.
    anchor: Option<(String, Side, Align)>,
    gap: f32,
    /// How far to the right of its place the menu is.
    shift: f32,
    width: f32,
    levels: Vec<Level>,
    /// Makes the lines of the first menu again after a checkbox changed.
    make: Option<More>,
    /// What the user typed to find an item, and when.
    typed: (String, f64),
    find: Option<Find>,
    /// Keeps an open submenu while the pointer crosses its parent menu toward it.
    aim: Rc<RefCell<MenuAimTracker>>,
}

/// A field over the first menu, which narrows it down.
struct Find {
    edit: TextEdit,
    hint: &'static str,
    /// The words, and the version of the names, that the lines were made for.
    shown: (String, u64),
}

impl Ui {
    /// What the user looks for in the open menu.
    pub fn find(&self) -> &str {
        let find = self.find.as_ref();
        find.map_or("", |find| find.edit.text.trim())
    }

    /// The field, where the menu has one.
    pub fn field(&self) -> Option<&TextEdit> {
        self.find.as_ref().map(|find| &find.edit)
    }

    /// Where the last menu opened, in window points.
    pub fn place(&self) -> [f32; 2] {
        self.at
    }
}

pub const WIDTH: f32 = 300.0;

/// Opens the menu of a message, person or conversation. `at` is in window points.
pub fn open(s: &mut State, target: Target, at: [f32; 2], tx: &mut Tx) {
    let rows = match &target {
        Target::Message { channel, ts } => message(s, channel, *ts, true),
        Target::User(user) => person(s, user),
        Target::Channel(channel) => conversation(s, channel),
    };
    show(s, rows, at, tx);
    s.menus.target = Some(target);
}

/// Opens what the last button over a message offers. The other buttons are beside it, so this
/// leaves them out.
pub fn more_actions(s: &mut State, channel: &Id, ts: Ts, button: String, tx: &mut Tx) {
    let rows = message(s, channel, ts, false);
    show(s, rows, [0.0; 2], tx);
    beside(s, button, Side::Left, Align::Start);
    gap(s, -8.0);
    s.menus.target = Some(Target::Message {
        channel: channel.clone(),
        ts,
    });
}

/// Runs the action of a message that has this key, such as `e` to edit it.
pub fn message_key(s: &mut State, channel: &Id, ts: Ts, key: &str, tx: &mut Tx) -> bool {
    let mut rows = message(s, channel, ts, true);
    let inner = rows.iter().filter_map(|row| match row {
        Row::Item(item)
            if ["Organize", "Add a reminder", "Edit reminder"].contains(&&*item.label) =>
        {
            item.more.clone()
        }
        _ => None,
    });
    let inner: Vec<_> = inner.collect();
    rows.extend(inner.into_iter().flat_map(|more| more(s)));
    let found = rows.into_iter().find_map(|row| match row {
        Row::Item(item) if item.has_key(key) => Some(item),
        _ => None,
    });
    let Some(item) = found else { return false };
    if let Some(more) = item.more {
        let target = Target::Message {
            channel: channel.clone(),
            ts,
        };
        s.menus.target = Some(target.clone());
        let rows = more(s);
        show(s, rows, [0.0; 2], tx);
        s.menus.target = Some(target);
        let spot = messages::hovered_key(s).unwrap_or_default();
        beside(s, spot, Side::Bottom, Align::End);
    } else {
        // No menu is open, so nothing may open where the last one was.
        s.menus.at = [0.0; 2];
        (item.run)(s, tx);
    }
    true
}

/// Opens a menu with these rows.
pub fn show(s: &mut State, rows: Vec<Row>, at: [f32; 2], tx: &mut Tx) {
    if rows.is_empty() {
        return;
    }
    tx.instant();
    s.menus = Ui {
        at,
        gap: 4.0,
        shift: 0.0,
        width: WIDTH,
        levels: vec![Level::new(rows)],
        ..Ui::default()
    };
    overlay::push(s, Overlay::Menu);
}

/// Opens a menu with checkboxes beside a button. `rows` makes it again after every change.
pub fn show_ticks(
    s: &mut State,
    rows: impl Fn(&State) -> Vec<Row> + 'static,
    key: impl Into<String>,
    align: Align,
    tx: &mut Tx,
) {
    let first = rows(s);
    show(s, first, [0.0; 2], tx);
    beside(s, key, Side::Bottom, align);
    s.menus.make = Some(Rc::new(rows));
}

/// Opens such a menu with a field over it. `rows` reads the words from [`Ui::find`].
pub fn show_find(
    s: &mut State,
    rows: impl Fn(&State) -> Vec<Row> + 'static,
    key: impl Into<String>,
    align: Align,
    hint: &'static str,
    tx: &mut Tx,
) {
    s.menus.find = None;
    let first = rows(s);
    // A menu without lines still has its field.
    show(s, vec![Row::Line], [0.0; 2], tx);
    s.menus.levels[0].rows = first;
    s.menus.levels[0].step(false);
    beside(s, key, Side::Bottom, align);
    s.menus.width = 282.0;
    s.menus.make = Some(Rc::new(rows));
    let names = s.store().names_version;
    s.menus.find = Some(Find {
        edit: TextEdit::default(),
        hint,
        shown: (String::new(), names),
    });
    tx.focus_when_shown("menu-find", false);
}

/// Makes the lines again after the user typed or Slack found more names.
pub fn poll(s: &mut State) -> bool {
    let names = s.store().names_version;
    let Some(find) = &mut s.menus.find else {
        return false;
    };
    if find.shown.1 == names && find.shown.0 == find.edit.text {
        return false;
    }
    let typed = find.shown.0 != find.edit.text;
    find.shown = (find.edit.text.clone(), names);
    refresh(s);
    if let Some(level) = s.menus.levels.first_mut() {
        if typed {
            level.active = None;
        }
        // The return key takes the first one that fits.
        if level.active.is_none() {
            level.step(false);
        }
    }
    true
}

/// Makes the lines of every open menu again, and keeps the active ones.
fn refresh(s: &mut State) {
    for depth in 0..s.menus.levels.len() {
        let make = match depth.checked_sub(1) {
            None => s.menus.make.clone(),
            Some(above) => {
                let above = s.menus.levels[above].item();
                above.and_then(|item| item.more.clone())
            }
        };
        if let Some(make) = make {
            let rows = make(s);
            s.menus.levels[depth].rows = rows;
        }
    }
}

/// Puts the menu that just opened beside the button with this key.
pub fn beside(s: &mut State, key: impl Into<String>, side: Side, align: Align) {
    s.menus.anchor = Some((key.into(), side, align));
}

/// Puts the open menu over its point where it has no room below, so that it does not hide what
/// it is about.
pub fn over(s: &mut State) {
    s.menus.over = true;
}

/// Gives the menu that just opened another width.
pub fn width(s: &mut State, width: f32) {
    s.menus.width = width;
}

/// Moves the menu that just opened away from its button.
pub fn gap(s: &mut State, gap: f32) {
    s.menus.gap = gap;
}

/// Moves the menu that just opened to the right.
pub fn shift(s: &mut State, shift: f32) {
    s.menus.shift = shift;
}

/// Starts the menu that just opened at one of its rows.
pub fn start_at(s: &mut State, at: usize, tx: &mut Tx) {
    if let Some(level) = s.menus.levels.last_mut() {
        level.active = Some(at);
        tx.scroll_into_view(row_key(0, at));
    }
}

/// Whether the button with this key has its menu open.
pub fn is_open(s: &State, key: &str) -> bool {
    let anchor = s.menus.anchor.as_ref();
    matches!(s.overlay, Some(Overlay::Menu)) && anchor.is_some_and(|(anchor, ..)| anchor == key)
}

/// Runs the active item of the last menu, or opens the menu that it leads to.
fn run(s: &mut State, tx: &mut Tx) {
    let Some(item) = s.menus.levels.last().and_then(Level::item) else {
        return;
    };
    if item.off {
        return;
    }
    if item.more.is_some() {
        unfold(s);
        if let Some(level) = s.menus.levels.last_mut() {
            level.step(false);
        }
        return;
    }
    let run = item.run.clone();
    if item.tick.is_some() {
        run(s, tx);
        refresh(s);
        return;
    }
    overlay::close(s, tx);
    run(s, tx);
}

/// Runs the item of the last menu whose label starts so, or opens the menu that it leads to.
pub fn pick(s: &mut State, label: &str, tx: &mut Tx) {
    let level = s.menus.levels.last_mut().expect("a menu is open");
    let starts = |row: &Row| matches!(row, Row::Item(item) if item.label.starts_with(label));
    level.active = level.rows.iter().position(starts);
    debug_assert!(level.active.is_some(), "the menu has no {label:?}");
    run(s, tx);
}

/// Opens the menu that the active item of the last menu leads to.
fn unfold(s: &mut State) {
    let last = s.menus.levels.last();
    let more = last
        .and_then(Level::item)
        .and_then(|item| item.more.clone());
    if let Some(more) = more {
        let rows = more(s);
        s.menus.levels.push(Level::new(rows));
    }
}

fn hover(s: &mut State, depth: usize, at: usize) {
    let levels = &mut s.menus.levels;
    if levels
        .get(depth)
        .is_none_or(|level| level.active == Some(at))
    {
        return;
    }
    levels.truncate(depth + 1);
    levels[depth].active = Some(at);
    unfold(s);
}

/// How long to keep an open submenu while the pointer rests on another row of its parent menu,
/// when it is still on its way to the submenu.
fn aim_grace(s: &mut State, depth: usize, at: usize, now: f64) -> Option<Duration> {
    let ui = &mut s.menus;
    if ui
        .levels
        .get(depth)
        .is_none_or(|level| level.active == Some(at))
    {
        return None;
    }
    if ui.levels.len() <= depth + 1 {
        return None;
    }
    let parent = menu_key(depth);
    let sub = menu_key(depth + 1);
    ui.aim.borrow_mut().remaining_grace(&parent, &sub, now)
}

fn menu_key(depth: usize) -> String {
    match depth {
        0 => "menu".into(),
        _ => format!("menu-{depth}"),
    }
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    // The return key can come before the lines follow the last letter.
    poll(s);
    let ui = &mut s.menus;
    let nested = ui.levels.len() > 1;
    let writes = ui.find.is_some();
    let Some(level) = ui.levels.last_mut() else {
        return false;
    };
    match &event.key {
        Key::Down => level.step(false),
        Key::Up => level.step(true),
        Key::Enter => run(s, tx),
        Key::Tab => {}
        // The other keys are for the field.
        _ if writes => return false,
        Key::Home => {
            level.active = None;
            level.step(false);
        }
        Key::End => {
            level.active = None;
            level.step(true);
        }
        Key::Right if level.item().is_some_and(|item| item.more.is_some()) => run(s, tx),
        Key::Left if nested => {
            ui.levels.pop();
        }
        Key::Text(typed) if typed == " " && ui.typed.0.is_empty() => run(s, tx),
        Key::Text(typed) if !event.mods.cmd && !event.mods.alt => {
            let keyed = level
                .rows
                .iter()
                .position(|row| matches!(row, Row::Item(item) if item.has_key(typed)));
            if keyed.is_some() {
                level.active = keyed;
                run(s, tx);
                return true;
            }
            let now = tx.clock();
            if now - ui.typed.1 > 0.8 {
                ui.typed.0.clear();
            }
            ui.typed.0.push_str(&typed.to_lowercase());
            ui.typed.1 = now;
            let found = level.rows.iter().position(|row| {
                matches!(row, Row::Item(item) if item.label.to_lowercase().starts_with(&ui.typed.0))
            });
            level.active = found.or(level.active);
        }
        _ => return false,
    }
    let depth = s.menus.levels.len().saturating_sub(1);
    if let Some(at) = s.menus.levels.last().and_then(|level| level.active) {
        tx.scroll_into_view(row_key(depth, at));
    }
    true
}

fn row_key(depth: usize, at: usize) -> String {
    format!("menu-{depth}-{at}")
}

fn edge_key(depth: usize, at: usize) -> String {
    format!("menu-edge-{depth}-{at}")
}

/// About how high a menu is.
fn height(rows: &[Row]) -> f32 {
    let rows = rows.iter().map(|row| match row {
        Row::Line => 17.0,
        Row::Item(item) if item.detail.is_some() => {
            let detail = item.detail.as_deref().unwrap_or_default();
            // It has a second line where it is wider than the menu.
            let wide = rune::text::measure(detail, &[], theme::LABEL, None).0 > 236.0;
            if wide { 62.0 } else { 44.0 }
        }
        Row::Heading(_) | Row::Item(_) => 28.0,
        Row::View(_) => 60.0,
    });
    rows.sum::<f32>() + 24.0
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let open = &s.menus;
    let aim = open.aim.clone();
    {
        let mut tracker = aim.borrow_mut();
        for depth in 0..open.levels.len() + 3 {
            let sub = (depth + 1 < open.levels.len()).then(|| menu_key(depth + 1));
            tracker.sync_open_submenu(&menu_key(depth), sub.as_deref());
        }
    }
    let depth = open.levels.len().saturating_sub(1);
    let active = open.levels.last().and_then(|level| level.active);
    let active = active.map(|at| row_key(depth, at)).unwrap_or_default();
    let mut levels = open.levels.iter().enumerate().map(|(depth, level)| {
        let list = ui::scroller(format!("menu-list-{depth}"));
        let rows = level.rows.iter().enumerate();
        // In a menu that explains its rows, the icons are larger.
        let large = level
            .rows
            .iter()
            .any(|row| matches!(row, Row::Item(item) if item.detail.is_some() && !item.plate));
        list.children(rows.map(|(at, line)| {
            match line {
                Row::Line => el()
                    .w_full()
                    .py(8.0)
                    .child(el().w_full().h(1.0).fill(theme::border())),
                Row::Heading(title) => text(title.clone())
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .w_full()
                    .h(25.0)
                    .px(24.0)
                    .align_y(Align::Center)
                    .truncate(),
                Row::View(view) => view(s),
                Row::Item(item) => entry(s, item, depth, at, level.active == Some(at), large),
            }
        }))
    });
    // A menu of large choices is a card.
    let card = open.levels.first().is_some_and(|level| {
        let tinted = |row: &Row| matches!(row, Row::Item(item) if item.tint.is_some());
        level.rows.iter().any(tinted)
    });
    let face = || {
        let (corner, above) = if card { (12.0, 0.0) } else { (4.0, 12.0) };
        ui::surface(col())
            .role("menu")
            .radius(corner)
            .py(above)
            .min_h(0.0)
    };
    let tracked = |el: El, depth: usize| {
        let key = menu_key(depth);
        let (layout_aim, layout_key) = (aim.clone(), key.clone());
        let (move_aim, move_key, parent) =
            (aim.clone(), key, (depth > 0).then(|| menu_key(depth - 1)));
        el.on_layout_any(move |rect, tx| {
            layout_aim.borrow_mut().record_layout(&layout_key, rect);
            tx.live_only();
        })
        .on_pointer_move_any(move |p, tx| {
            move_aim.borrow_mut().record_pointer_move(
                &move_key,
                parent.as_deref(),
                [p.window_x, p.window_y],
                tx.clock(),
            );
            tx.live_only();
        })
    };
    let menu = face().key("menu").label("Actions").w(open.width);
    let menu = match &open.anchor {
        Some((key, side, align)) => {
            let place = cx.layout(key).filter(|_| open.shift != 0.0);
            let menu = match place {
                Some([x, y, w, h]) => {
                    menu.anchored_rect_fit([x + open.shift, y, w, h], *side, *align, open.gap)
                }
                None => ui::beside(s, cx, menu, key, *side, *align, open.gap),
            };
            menu.focus_return(key.clone())
        }
        None => {
            // Near the end of the window, the menu goes over its point. Where it has no room there
            // either, it goes up as far as it needs.
            let rows = open.levels.first().map_or(&[][..], |level| &level.rows);
            let most = cx.window_size().1 - height(rows) - 12.0;
            let above = open.at[1] - height(rows) - if open.over { 28.0 } else { 4.0 };
            let top = if open.at[1] <= most {
                open.at[1]
            } else if above >= 8.0 || open.over {
                above.max(8.0)
            } else {
                most.max(8.0)
            };
            menu.anchored_rect_fit([open.at[0], top, 1.0, 1.0], Side::Bottom, Align::Start, 2.0)
        }
    };
    let first = levels.next().map(|list| match &open.find {
        // The field would take the return key for itself.
        Some(find) => col()
            .w_full()
            .min_h(0.0)
            .on_key_preview(on_key)
            .child(finder(find, active))
            .child(list),
        None => list
            .focusable(true)
            .autofocus()
            .no_focus_ring()
            .active_descendant(active)
            .on_key(on_key),
    });
    let menu = tracked(menu.modal_tx(true, overlay::close).children(first), 0);
    let deeper = levels.enumerate().map(|(above, list)| {
        let from = open.levels[above].active.unwrap_or_default();
        let rows = &open.levels[above + 1].rows;
        let wide = |row: &Row| match row {
            Row::Item(item) => {
                let label = rune::text::measure(&item.label, &[], theme::BODY, None).0;
                item.detail.is_some() || (item.icon.is_none() && label > 150.0)
            }
            _ => false,
        };
        let menu = if rows.iter().any(wide) {
            face().w(300.0)
        } else {
            face().min_w(198.0).max_w(360.0)
        };
        // Near the end of the window, it goes up as far as it needs, as Slack's does.
        let high = height(rows);
        let room = cx.window_size().1 - high - 8.0;
        let edge = cx.layout(&edge_key(above, from));
        let menu = match edge.filter(|[_, y, ..]| *y > room) {
            Some([x, _, w, _]) => {
                // As high as the menu. If the menu is a little higher than it should be, it then
                // moves by that, and not by all of its height.
                let place = [x, room.max(8.0), w, high];
                menu.anchored_rect_fit(place, Side::Right, Align::End, 0.0)
            }
            None => menu.anchored_fit(edge_key(above, from), Side::Right, Align::Start, 0.0),
        };
        tracked(
            menu.key(format!("menu-{}", above + 1))
                .label("More actions")
                .child(list),
            above + 1,
        )
    });
    menu.children(deeper)
}

fn finder(find: &Find, active: String) -> El {
    row().w_full().px(22.0).pt(12.0).pb(8.0).child(
        row()
            .grow(1.0)
            .h(38.0)
            .pl(12.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .focus_within_ring(1.0, -1.0, theme::link())
            .child(ui::glow("menu-find"))
            .child(Icon::Search.el(16.0, theme::text()))
            .child(
                text_input(&find.edit, theme::BODY)
                    .key("menu-find")
                    .label(find.hint)
                    .single_line()
                    .placeholder(find.hint, theme::faint())
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .h(34.0)
                    .px(6.0)
                    .align_y(Align::Center)
                    .no_focus_ring()
                    .active_descendant(active)
                    .on_edit(|s: &mut State| {
                        let find = s.menus.find.get_or_insert_with(|| Find {
                            edit: TextEdit::default(),
                            hint: "",
                            shown: Default::default(),
                        });
                        &mut find.edit
                    }),
            ),
    )
}

fn entry(s: &State, item: &Item, depth: usize, at: usize, active: bool, large: bool) -> El {
    let active = active && !item.off;
    let (color, faint) = match (active, item.danger, item.active) {
        _ if item.off => (theme::faint(), theme::faint()),
        (true, ..) => (theme::on_color(), theme::on_color()),
        (false, true, _) => (theme::danger(), theme::faint()),
        (false, false, true) => (theme::link(), theme::link()),
        _ if item.link => (theme::link(), theme::link()),
        (false, false, false) if large => (theme::text(), theme::muted()),
        (false, false, false) => (theme::text(), theme::faint()),
    };
    let mut line = row()
        .key(row_key(depth, at))
        .role(if item.tick.is_some() {
            "menuitemcheckbox"
        } else {
            "menuitem"
        })
        .label(item.label.clone())
        .disabled(item.off)
        .w_full()
        .min_h(28.0)
        .px(if item.tint.is_some() { 16.0 } else { 24.0 })
        .gap(if large { 16.0 } else { 10.0 })
        .center_y()
        .cursor(rune::Cursor::Pointer)
        .hover_delays(Duration::ZERO, Duration::ZERO)
        .on_hover_change(move |s: &mut State, inside: bool, tx: &mut Tx| {
            if !inside {
                return;
            }
            if let Some(delay) = aim_grace(s, depth, at, tx.clock()) {
                tx.defer_hover_enter(delay);
                tx.live_only();
                return;
            }
            hover(s, depth, at);
        })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            hover(s, depth, at);
            s.menus.levels.truncate(depth + 1);
            run(s, tx);
        });
    if active {
        line = line.fill(if item.danger {
            theme::red()
        } else {
            theme::accent()
        });
    }
    if item.active {
        line = line
            .a11y_selected(true)
            .child(
                Icon::Check
                    .el(16.0, color)
                    .pin(Some(4.0), Some(6.0), None, None),
            );
    }
    let faint = if item.tint.is_some() && !active {
        theme::body()
    } else {
        faint
    };
    let quiet = |label: String| text(label).font(theme::LABEL).color(faint);
    if let Some(on) = item.tick {
        line = line
            .checked(on)
            .child(settings::mark(on, false, !item.off).mr(4.0));
    }
    let person = item.user.as_ref().map(|user| {
        let user = s.store().user(user).cloned();
        ui::avatar(&s.pictures, user.as_deref(), 20.0)
    });
    let app = item.app.as_ref();
    line = line
        .children(app.map(|url| blocks::shortcuts::icon(s, url, 20.0)))
        .children(person)
        .children(item.icon.map(|icon| {
            if !item.emoji.is_empty() {
                messages::body::emoji(s, &item.emoji, 18.0)
            } else if item.plate {
                let chrome = s.prefs.chrome();
                let (size, radius, [fill, ink]) = match item.tint {
                    Some(tint) => (40.0, 20.0, tint),
                    None => (36.0, 8.0, [chrome.window, chrome.on_window]),
                };
                el().size(size, size)
                    .my(if item.tint.is_some() { 8.5 } else { 7.0 })
                    .mr(2.0)
                    .radius(radius)
                    .center()
                    .fill(fill)
                    .child(icon.el(20.0, ink))
            } else {
                icon.el(if large { 20.0 } else { 18.0 }, color)
            }
        }))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .py(if item.detail.is_some() { 3.0 } else { 0.0 })
                .child(match item.label.strip_suffix(item.bold) {
                    Some(start) if !item.bold.is_empty() => row()
                        .child(text(start.to_owned()).font(theme::BODY).color(color))
                        .child(text(item.bold).font(theme::BODY_BOLD).color(color)),
                    _ => text(item.label.clone())
                        .font(match item {
                            _ if item.plate => theme::BODY_BOLD,
                            _ if item.link => theme::LABEL,
                            _ => theme::BODY,
                        })
                        .color(color)
                        .shrink()
                        .truncate(),
                })
                .children(item.detail.clone().map(|detail| quiet(detail).wrap())),
        );
    if item.more.is_some() {
        // The first row of the menu that opens from here is as high as this row.
        let edge =
            el().key(edge_key(depth, at))
                .h(1.0)
                .pin(Some(0.0), Some(-13.0), Some(0.0), None);
        line = line
            .children(item.keys.clone().map(quiet))
            .child(Icon::Right.el(14.0, faint))
            .child(edge);
    } else {
        line = line
            .children(item.keys.clone().map(quiet))
            .children(item.outside.then(|| Icon::External.el(16.0, faint)))
            .children(item.switch.map(ui::track));
    }
    line
}

/// Adds the entries that plugins have for this place.
fn plugin_rows<T: Clone + 'static>(
    s: &State,
    rows: &mut Vec<Row>,
    place: Place,
    data: &T,
    target: fn(&T) -> plugins::Target<'_>,
) {
    let entries = s.plugins.entries(place, target(data));
    if entries.is_empty() {
        return;
    }
    rows.push(Row::Line);
    for entry in entries {
        let data = data.clone();
        rows.push(Row::Item(Item {
            label: entry.label.clone(),
            icon: entry.icon.as_deref().and_then(Icon::named),
            emoji: String::new(),
            app: None,
            user: None,
            danger: false,
            off: false,
            active: entry.active,
            detail: None,
            keys: None,
            more: None,
            outside: false,
            bold: "",
            plate: false,
            link: false,
            switch: None,
            tick: None,
            tint: None,
            run: Rc::new(move |s, tx| {
                s.plugins.run(&entry.plugin, &entry.item, target(&data), tx);
            }),
        }));
    }
}

pub fn copy(s: &mut State, text: impl Into<String>, what: &str, tx: &mut Tx) {
    tx.copy(text);
    s.toast(format!("Copied {what}"), tx);
}

/// The address of a conversation or message, which Slack's own clients open.
pub fn link(s: &State, channel: &Id, message: Option<&Message>) -> String {
    let base = s
        .engine
        .as_ref()
        .map_or("", |engine| engine.client().session().base_url.as_str());
    let mut link = format!("{base}/archives/{channel}");
    if let Some(message) = message {
        link.push_str(&format!("/p{:016}", message.ts.0));
        if let Some(root) = message.thread_ts.filter(|_| message.is_reply()) {
            link.push_str(&format!("?thread_ts={root}&cid={channel}"));
        }
    }
    link
}

/// `all` adds what the buttons over a message do.
fn message(s: &State, channel: &Id, ts: Ts, all: bool) -> Vec<Row> {
    let Some(message) = s.store().message(channel, ts).cloned() else {
        return Vec::new();
    };
    let id = channel.clone();
    if message.delivery != Delivery::Sent {
        if message.delivery == Delivery::Sending {
            return Vec::new();
        }
        let again = id.clone();
        return vec![
            Item::new("Try again", Icon::Retry, move |s, _| {
                let cmd = s.store_mut().retry(&again, ts);
                s.send(cmd);
            })
            .into(),
            Item::new("Discard message", Icon::Trash, move |s, _| {
                s.store_mut().discard(&id, ts);
            })
            .danger()
            .into(),
        ];
    }
    let mine = message.user.as_ref() == Some(&s.store().me);
    let admin = s.store().is_admin();
    let root = message.thread_ts.unwrap_or(ts);
    let writable = !message.is_deleted() && !message.ephemeral;
    let mut rows: Vec<Row> = Vec::new();
    if mine && writable && !message.is_system() {
        let at = id.clone();
        let edit = Item::new("Edit message", Icon::Edit, move |s, tx| {
            composer::edit(s, &at, ts, tx);
        });
        rows.extend([edit.keys("E").into(), Row::Line]);
    }
    if all && writable {
        let (react, reply, forward, todo) = (id.clone(), id.clone(), id.clone(), id.clone());
        let open = message.due.is_some();
        rows.extend([
            Item::new("Add reaction…", Icon::AddReaction, move |s, tx| {
                let target = emoji_picker::Target::Reaction {
                    channel: react.clone(),
                    ts,
                };
                // From a menu under the pointer, the picker takes the place of the menu.
                let anchor = match s.menus.place() == [0.0; 2] {
                    true => messages::hovered_key(s).unwrap_or_default(),
                    false => String::new(),
                };
                emoji_picker::open(s, target, anchor, tx);
            })
            .keys("R")
            .into(),
            Item::new("Reply in thread", Icon::Thread, move |s, tx| {
                s.open_thread(&reply, root, tx);
                let spot = composer::Spot::new(s, &reply, Some(root));
                tx.focus_when_shown(composer::key(&spot), false);
            })
            .keys("T")
            .into(),
            Item::new("Forward message…", Icon::Forward, move |s, tx| {
                composer::forward::open(s, &forward, ts, tx);
            })
            .keys("F")
            .into(),
            Item::new(
                if open { "Complete to-do" } else { "Add to-do" },
                if open {
                    Icon::CheckCircle
                } else {
                    Icon::AddTodo
                },
                move |s, tx| messages::turn_todo(s, &todo, ts, tx),
            )
            .keys("A")
            .into(),
            Row::Line,
        ]);
    }
    if !message.ephemeral {
        let (at, reply) = (id.clone(), message.is_reply());
        rows.push(
            Item::new("Mark unread", Icon::Unread, move |s, _| {
                let cmd = if reply {
                    s.store_mut().mark_thread_unread(&at, root, ts)
                } else {
                    s.store_mut().mark_unread(&at, ts)
                };
                s.send(cmd);
            })
            .keys("U")
            .into(),
        );
    }
    if writable {
        let (keep, clear) = (id.clone(), id.clone());
        let (saved, todo) = (message.saved, message.due.is_some());
        let label = match (saved, todo) {
            (_, true) => "Move to Saved",
            (true, _) => "Remove from Saved",
            _ => "Add to saved",
        };
        rows.push(
            Item::new(label, Icon::Bookmark, move |s, _| {
                let cmd = if todo {
                    s.store_mut().set_todo(&keep, ts, Todo::Keep)
                } else {
                    s.store_mut().save_for_later(&keep, ts, !saved)
                };
                s.send(cmd);
            })
            .keys(crate::keys::name("Shift+S"))
            .into(),
        );
        let label = if todo {
            "Edit reminder"
        } else {
            "Add a reminder"
        };
        rows.push(
            Item::more(label, times::reminders)
                .icon(Icon::Reminder)
                .into(),
        );
        if todo {
            rows.push(
                Item::new("Clear to-do", Icon::Eraser, move |s, tx| {
                    let cmd = s.store_mut().set_todo(&clear, ts, Todo::Clear);
                    s.send(cmd);
                    s.toast("To-do cleared".to_owned(), tx);
                })
                .danger()
                .into(),
            );
        }
        let (at, first) = (id.clone(), s.store().message(channel, root).cloned());
        let on = first.is_some_and(|first| first.subscribed);
        let label = if on {
            "Turn off notifications for replies"
        } else {
            "Get notified about new replies"
        };
        rows.push(
            Item::new(
                label,
                if on { Icon::BellOff } else { Icon::Bell },
                move |s, _| {
                    let cmd = s.store_mut().follow(&at, root, !on);
                    s.send(cmd);
                },
            )
            .into(),
        );
    }
    if !rows.is_empty() {
        rows.push(Row::Line);
    }
    if s.page == Page::Search && s.can_part() {
        let pane = match message.thread_ts.filter(|_| message.is_reply()) {
            Some(root) => Pane::Thread {
                channel: id.clone(),
                root,
            },
            None => Pane::Channel(id.clone()),
        };
        rows.extend([window_row(pane, Some(ts)), Row::Line]);
    }
    let (at, linked) = (id.clone(), message.clone());
    rows.push(
        Item::new("Copy link", Icon::Link, move |s, tx| {
            let link = link(s, &at, Some(&linked));
            copy(s, link, "the link", tx);
        })
        .keys("L")
        .into(),
    );
    let copied = message.clone();
    rows.push(
        Item::new("Copy message", Icon::Letter, move |s, tx| {
            let text = messages::body::plain(s, &copied.body);
            copy(s, text, "the message", tx);
        })
        .keys(crate::keys::name("C"))
        .into(),
    );
    rows.push(Row::Line);
    if !message.is_system() {
        let (at, pin) = (id.clone(), writable);
        rows.push(Item::more("Organize", move |s| organize(s, &at, ts, pin)).into());
    }
    let on = Some((id.clone(), ts));
    if writable && !blocks::action_rows(s, &on).is_empty() {
        rows.push(Item::more("Connect to apps", move |s| blocks::shortcuts::rows(s, &on)).into());
    }
    if matches!(rows.last(), Some(Row::Line)) {
        rows.pop();
    }
    if !message.is_system() && (message.ephemeral || (writable && (mine || admin))) {
        rows.push(Row::Line);
        let at = id.clone();
        rows.push(
            Item::plain("Delete message…", move |s, _| {
                confirm_delete(s, &at, ts);
            })
            .keys("delete")
            .danger()
            .into(),
        );
    }
    plugin_rows(
        s,
        &mut rows,
        Place::MessageAction,
        &(id.clone(), message.clone()),
        |(channel, message)| plugins::Target::Message(channel, message),
    );
    let client = s.prefs.open_in;
    if client != crate::persist::OpenIn::Off {
        rows.push(Row::Line);
        let (at, there) = (id.clone(), message.clone());
        rows.push(
            Item::new(
                crate::open_in::label(client),
                Icon::External,
                move |s, tx| {
                    crate::open_in::open(s, &at, &there, tx);
                },
            )
            .into(),
        );
    }
    rows
}

/// Keeps a message in other places.
fn organize(s: &State, channel: &Id, ts: Ts, pin: bool) -> Vec<Row> {
    let store = s.store();
    let pinned = store.message(channel, ts);
    let pinned = pinned.is_some_and(|message| message.pinned_by.is_some());
    let direct = store.channel(channel).is_some_and(Channel::is_dm);
    let mut rows: Vec<Row> = Vec::new();
    if pin {
        let place = match (pinned, direct) {
            (true, false) => "Un-pin from channel",
            (true, true) => "Un-pin from this conversation",
            (false, false) => "Pin to channel",
            (false, true) => "Pin to this conversation",
        };
        let at = channel.clone();
        rows.push(
            Item::new(place, Icon::Pin, move |s, _| {
                if pinned {
                    return overlay::push(s, Overlay::Unpin(at.clone(), ts));
                }
                let cmd = s.store_mut().pin(&at, ts, true);
                s.send(cmd);
            })
            .keys("P")
            .into(),
        );
    }
    let at = channel.clone();
    rows.push(
        Item::new("Add to list…", Icon::CheckList, move |s, tx| {
            crate::lists::keep::open(s, &at, ts, tx);
        })
        .keys("V")
        .into(),
    );
    rows
}

/// What the header of an open thread offers.
pub fn thread(s: &mut State, channel: &Id, root: Ts, button: &str, tx: &mut Tx) {
    let Some(first) = s.store().message(channel, root).cloned() else {
        return;
    };
    let on = first.subscribed;
    let label = if on {
        "Turn off notifications for replies"
    } else {
        "Get notified about new replies"
    };
    let (at, opened, huddle) = (channel.clone(), channel.clone(), channel.clone());
    let split = Pane::Thread {
        channel: channel.clone(),
        root,
    };
    let mut rows = vec![
        Item::plain(label, move |s, _| {
            let cmd = s.store_mut().follow(&at, root, !on);
            s.send(cmd);
        })
        .into(),
        Item::plain("Copy link", move |s, tx| {
            let link = link(s, &opened, Some(&first));
            copy(s, link, "the link", tx);
        })
        .keys("L")
        .into(),
    ];
    if s.store().huddle(channel).is_none() {
        rows.push(
            Item::plain("Start huddle in thread", move |s, tx| {
                crate::huddle::enter_from(s, &huddle, Some(root), tx);
            })
            .into(),
        );
    }
    rows.extend(open_rows(s, split, false));
    show(s, rows, [0.0; 2], tx);
    beside(s, button, Side::Bottom, Align::End);
}

/// Asks, then deletes a message.
pub fn confirm_delete(s: &mut State, channel: &Id, ts: Ts) {
    let channel = channel.clone();
    overlay::confirm(
        s,
        Confirm {
            title: "Delete message".into(),
            text: "Are you sure you want to delete this message? This cannot be undone.".into(),
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                if s.store()
                    .message(&channel, ts)
                    .is_some_and(|message| message.ephemeral)
                {
                    s.store_mut().delete_ephemeral(&channel, ts);
                } else {
                    s.send(Cmd::Delete {
                        channel: channel.clone(),
                        ts,
                    });
                }
            }),
        },
    );
}

/// Asks before it takes a message out of the pins, because everybody in the channel sees them.
pub fn unpin_view(s: &State, channel: &Id, ts: Ts) -> El {
    let message = s.store().message(channel, ts).cloned();
    let quoted = message.map(|message| composer::forward::quoted(s, channel, &message));
    let question = text("Are you sure you want to remove this pinned item?")
        .font(theme::BODY)
        .color(theme::text())
        .w_full()
        .wrap();
    let channel = channel.clone();
    ui::modal(
        "unpin",
        "Remove pinned item",
        520.0,
        std::iter::once(question).chain(quoted).collect(),
        vec![
            ui::button("unpin-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("unpin-ok", "Remove Pinned Item", Look::Primary)
                .autofocus()
                .default_button()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    overlay::close(s, tx);
                    let cmd = s.store_mut().pin(&channel, ts, false);
                    s.send(cmd);
                }),
        ],
        overlay::close,
    )
}

fn person(s: &State, id: &Id) -> Vec<Row> {
    let Some(user) = s.store().user(id).cloned() else {
        return Vec::new();
    };
    let me = *id == s.store().me;
    let hidden = s.store().is_hidden(id);
    let mut rows: Vec<Row> = Vec::new();
    let opened = id.clone();
    rows.push(Item::plain("View profile", move |s, tx| s.open_profile(&opened, tx)).into());
    if !me && !user.deleted {
        let dm = id.clone();
        let label = if hidden {
            "Message".to_owned()
        } else {
            format!("Message {}", user.name())
        };
        rows.push(Item::plain(label, move |s, _| s.send(Cmd::OpenDm(vec![dm.clone()]))).into());
    }
    rows.push(Row::Line);
    if !hidden {
        let name = user.full_name().to_owned();
        rows.push(
            Item::plain("Copy name", move |s, tx| {
                copy(s, name.clone(), "the name", tx);
            })
            .into(),
        );
        rows.push(copy_display_name(&user));
    }
    let linked = id.clone();
    rows.push(
        Item::plain("Copy link", move |s, tx| {
            copy(s, person_link(s, &linked), "the link", tx);
        })
        .into(),
    );
    person_end(s, rows, &user)
}

fn copy_display_name(user: &User) -> Row {
    let name = format!("@{}", user.name());
    Item::plain(format!("Copy display name: {name}"), move |s, tx| {
        copy(s, name.clone(), "the name", tx);
    })
    .into()
}

/// What plugins add for a person, and the way to Slack.
fn person_end(s: &State, mut rows: Vec<Row>, user: &User) -> Vec<Row> {
    plugin_rows(s, &mut rows, Place::MemberMenu, user, |user| {
        plugins::Target::User(user)
    });
    rows.push(Row::Line);
    let id = user.id.clone();
    rows.push(
        Item::plain("Open in Slack", move |s, tx| {
            s.browse(&person_link(s, &id), tx);
        })
        .into(),
    );
    rows
}

/// Opens what the last button of a profile offers.
pub fn profile(s: &mut State, id: &Id, button: &str, tx: &mut Tx) {
    let rows = profile_rows(s, id);
    show(s, rows, [0.0; 2], tx);
    beside(s, button, Side::Bottom, Align::End);
}

fn profile_rows(s: &State, id: &Id) -> Vec<Row> {
    let Some(user) = s.store().user(id).cloned() else {
        return Vec::new();
    };
    let me = *id == s.store().me;
    let hidden = s.store().is_hidden(id);
    let files = id.clone();
    let files = move |s: &mut State, tx: &mut Tx| profile::open_files(s, &files, tx);
    let mut rows: Vec<Row> = Vec::new();
    if !hidden {
        rows.extend([copy_display_name(&user), Row::Line]);
    }
    if me {
        let active = s.store().is_active(id);
        let away = if active {
            "Set yourself away"
        } else {
            "Set yourself active"
        };
        rows.extend([
            Item::plain("View preferences", |s, _| {
                crate::settings::open(s, "Notifications");
            })
            .into(),
            Item::plain("Account settings", |s, tx| {
                let link = format!("{}/account/settings", base(s));
                s.open_url(&link, tx);
            })
            .outside()
            .into(),
            Row::Line,
            Item::plain("View your files", files).into(),
            Item::plain(away, move |s, _| s.send(Cmd::SetAway(active))).into(),
        ]);
    } else {
        if !user.is_bot && !user.deleted {
            let shared = id.clone();
            rows.push(
                Item::plain("Share contact", move |s, tx| {
                    composer::forward::open_contact(s, &shared, tx);
                })
                .into(),
            );
            rows.push(Row::Line);
        }
        rows.push(Item::plain("View files", files).into());
    }
    rows.push(Row::Line);
    let (copied, linked) = (id.clone(), id.clone());
    rows.push(
        Item::plain("Copy member ID", move |s, tx| {
            copy(s, copied.as_str(), "the member ID", tx);
        })
        .into(),
    );
    rows.push(
        Item::plain("Copy link to profile", move |s, tx| {
            copy(s, person_link(s, &linked), "the link", tx);
        })
        .into(),
    );
    if !me && !user.is_bot {
        rows.push(hide_row(s, &user));
    }
    person_end(s, rows, &user)
}

/// Hides a person, or shows them again.
fn hide_row(s: &State, user: &User) -> Row {
    let id = user.id.clone();
    if s.store().is_hidden(&id) {
        return Item::plain("Unhide", move |s, tx| profile::unhide(s, &id, tx)).into();
    }
    Item::plain(format!("Hide {}", user.name()), move |s, _| {
        overlay::push(s, Overlay::Hide(id.clone()));
    })
    .danger()
    .into()
}

pub fn vip_row(s: &State, user: &User) -> Option<Row> {
    let id = user.id.clone();
    if !profile::can_be_vip(s, user) || s.store().is_hidden(&id) {
        return None;
    }
    let on = profile::is_vip(s, &id);
    let label = if on { "Remove from VIP" } else { "Add to VIP" };
    Some(Item::plain(label, move |s, tx| profile::set_vip(s, &id, !on, tx)).into())
}

fn base(s: &State) -> String {
    let engine = s.engine.as_ref();
    let base = engine.map(|engine| engine.client().session().base_url.clone());
    base.unwrap_or_default()
}

fn person_link(s: &State, id: &Id) -> String {
    format!("{}/team/{id}", base(s))
}

/// The name and the addresses of a conversation.
pub fn copies(s: &State, channel: &Channel) -> Row {
    let name = s.channel_name(&channel.id).to_string();
    let mark = if channel.is_dm() { "" } else { "#" };
    let (name, id) = (format!("{mark}{name}"), channel.id.clone());
    Item::more("Copy", move |_| {
        let (name, id, huddle) = (name.clone(), id.clone(), id.clone());
        vec![
            Item::plain("Copy name", move |s, tx| {
                copy(s, name.clone(), "the name", tx);
            })
            .into(),
            Item::plain("Copy link", move |s, tx| {
                let link = link(s, &id, None);
                copy(s, link, "the link", tx);
            })
            .into(),
            Item::plain("Copy huddle link", move |s, tx| {
                let link = crate::huddle::link(s, &huddle);
                copy(s, link, "the link", tx);
            })
            .into(),
        ]
    })
    .into()
}

fn move_row(channel: &Channel) -> Row {
    let id = channel.id.clone();
    let word = if channel.is_dm() {
        "conversation"
    } else {
        "channel"
    };
    Item::more(format!("Move {word}"), move |s| sections::targets(s, &id)).into()
}

/// Turns the sound of a conversation with an app off or on.
fn mute_row(s: &State, id: &Id) -> Row {
    let on = s.store().is_muted(id);
    let id = id.clone();
    let (label, icon) = if on {
        ("Unmute conversation", Icon::BellOff)
    } else {
        ("Mute conversation", Icon::Bell)
    };
    Item::new(label, icon, move |s, _| {
        let cmd = s.store_mut().set_muted(&id, !on);
        s.send(cmd);
    })
    .into()
}

fn details_row(label: &str, id: &Id) -> Row {
    let id = id.clone();
    Item::plain(label, move |s, tx| {
        details::open(s, &id, details::Tab::About, tx);
    })
    .into()
}

fn search_row(label: &str, id: &Id) -> Row {
    let id = id.clone();
    Item::plain(label, move |s, tx| {
        let query = search::scope(s, &id);
        switcher::open_search(s, &query, tx);
    })
    .into()
}

/// What plugins add for a conversation, and the way to Slack.
fn conversation_end(s: &State, rows: &mut Vec<Row>, channel: &Channel) {
    plugin_rows(s, rows, Place::ChannelMenu, channel, |channel| {
        plugins::Target::Channel(channel)
    });
    rows.push(Row::Line);
    let id = channel.id.clone();
    rows.push(
        Item::plain("Open in Slack", move |s, tx| {
            let link = link(s, &id, None);
            s.browse(&link, tx);
        })
        .into(),
    );
}

/// The menu of a conversation in the sidebar.
fn conversation(s: &State, id: &Id) -> Vec<Row> {
    let Some(channel) = s.store().channel(id).cloned() else {
        return Vec::new();
    };
    let user = channel.user.as_ref();
    let user = user.and_then(|user| s.store().user(user).cloned());
    let direct = channel.is_dm();
    let word = if direct { "conversation" } else { "channel" };
    let app = user.as_ref().is_some_and(|user| user.is_bot);
    let thing = if app { "app" } else { word };
    let mut rows = vec![
        details_row(&format!("View {thing} details"), id),
        search_row(&format!("Search in {word}"), id),
        copies(s, &channel),
    ];
    if channel.is_member {
        rows.push(Row::Line);
        if s.store().is_unread(&channel) {
            let id = id.clone();
            rows.push(
                Item::plain("Mark as read", move |s, _| {
                    let cmd = s.store_mut().mark_channel_read(&id);
                    s.send(cmd);
                })
                .into(),
            );
        }
        // The details of a conversation with one person have the button for its sound.
        if user.is_none() {
            let id = id.clone();
            let more = move |s: &State| {
                let mut rows = vec![Row::Heading("Notify you about…".into())];
                rows.extend(header::notify_rows(s, &id));
                rows
            };
            rows.push(Item::more("Edit notifications", more).into());
        }
    }
    let me = s.store().me.clone();
    if let Some(user) = user.filter(|user| user.id != me) {
        rows.extend(vip_row(s, &user));
        rows.push(if app {
            mute_row(s, id)
        } else {
            hide_row(s, &user)
        });
    }
    if channel.is_member {
        if !matches!(rows.last(), Some(Row::Line)) {
            rows.push(Row::Line);
        }
        rows.push(move_row(&channel));
    }
    conversation_end(s, &mut rows, &channel);
    rows.extend(open_rows(s, Pane::Channel(id.clone()), true));
    if direct {
        rows.push(Row::Line);
        let id = id.clone();
        rows.push(
            Item::plain("Close conversation", move |s, _| {
                s.send(Cmd::Leave(id.clone()))
            })
            .danger()
            .into(),
        );
    } else if channel.is_member {
        rows.push(Row::Line);
        rows.push(leave_row(&channel));
    }
    rows
}

/// The other places where something can open. Only the main card offers them, as in Slack.
pub fn open_rows(s: &State, pane: Pane, keys: bool) -> Vec<Row> {
    if !s.can_part() {
        return Vec::new();
    }
    vec![
        Row::Line,
        split_row(pane.clone(), keys),
        window_row(pane, None),
    ]
}

/// Opens something in the split card.
pub fn split_row(pane: Pane, keys: bool) -> Row {
    let item = Item::new("Open in split view", Icon::Split, move |s, tx| {
        s.open_split(pane.clone(), tx);
    });
    let item = if keys {
        item.keys(if crate::keys::MAC {
            "\u{2318}\u{2325} Click"
        } else {
            "Ctrl Alt Click"
        })
    } else {
        item
    };
    item.into()
}

/// Opens something in a window of its own, at a message if there is one.
pub fn window_row(pane: Pane, at: Option<Ts>) -> Row {
    let item = Item::new("Open in new window", Icon::Window, move |s, tx| {
        s.open_window(pane.clone(), at, tx);
    });
    let click = if crate::keys::MAC {
        "\u{2318} Click"
    } else {
        "Ctrl Click"
    };
    item.keys(click).into()
}

fn leave_row(channel: &Channel) -> Row {
    let channel = channel.clone();
    Item::plain("Leave channel", move |s, _| leave(s, &channel))
        .danger()
        .into()
}

/// Opens what the last button of the header over a conversation offers.
pub fn header(s: &mut State, id: &Id, button: &str, tx: &mut Tx) {
    let rows = header_rows(s, id);
    show(s, rows, [0.0; 2], tx);
    beside(s, button, Side::Bottom, Align::End);
    gap(s, -5.0);
}

/// How many rows of the notification menu say when to notify.
const LEVELS: usize = 3;

fn header_rows(s: &State, id: &Id) -> Vec<Row> {
    let Some(channel) = s.store().channel(id).cloned() else {
        return Vec::new();
    };
    let user = channel.user.as_ref();
    let user = user.and_then(|user| s.store().user(user).cloned());
    let mut rows = Vec::new();
    // What has no room in the header.
    let tools = header::tools(s);
    if !tools.huddle {
        let inner = id.clone();
        let mut options = crate::huddle::menu_rows(s, id);
        options.truncate(1);
        let more = move |s: &State| crate::huddle::menu_rows(s, &inner).split_off(1);
        rows.extend(options);
        rows.push(Item::more("More huddle options", more).into());
        rows.push(Row::Line);
    }
    if channel.is_member && !tools.notify {
        let inner = id.clone();
        rows.push(Row::Heading("Notify you about…".into()));
        rows.extend(header::notify_rows(s, id).into_iter().take(LEVELS));
        // The line between the levels and the rest is not needed here.
        let more = move |s: &State| header::notify_rows(s, &inner).split_off(LEVELS + 1);
        rows.push(Item::more("More options", more).into());
        rows.push(Row::Line);
    }
    if !tools.search {
        let word = if channel.is_dm() {
            "conversation"
        } else {
            "channel"
        };
        rows.push(search_row(&format!("Search in {word}"), id));
        rows.push(Row::Line);
    }
    if channel.is_dm() {
        let inner = id.clone();
        let more = move |_: &State| {
            vec![
                details_row("Open conversation details", &inner),
                search_row("Search in conversation", &inner),
            ]
        };
        rows.push(Item::more("Conversation details", more).into());
        if let Some(user) = &user {
            let user = user.id.clone();
            rows.push(
                Item::plain("View full profile", move |s, tx| s.open_profile(&user, tx)).into(),
            );
        }
        rows.push(copies(s, &channel));
        if channel.is_member {
            rows.push(move_row(&channel));
        }
        if let Some(vip) = user.as_ref().and_then(|user| vip_row(s, user)) {
            rows.extend([Row::Line, vip]);
        }
        conversation_end(s, &mut rows, &channel);
        rows.extend(open_rows(s, Pane::Channel(id.clone()), false));
        let person = user.filter(|user| !user.is_bot && user.id != s.store().me);
        rows.extend(
            person
                .map(|user| [Row::Line, hide_row(s, &user)])
                .into_iter()
                .flatten(),
        );
        return rows;
    }
    let inner = id.clone();
    rows.push(
        Item::more("Channel details", move |_| {
            vec![
                details_row("Open channel details", &inner),
                search_row("Search in channel", &inner),
            ]
        })
        .into(),
    );
    rows.push(copies(s, &channel));
    if channel.is_member {
        let id = id.clone();
        rows.extend([
            move_row(&channel),
            Row::Line,
            Item::plain("Add a workflow", crate::workflows::add).into(),
            Item::plain("Edit settings", move |s, tx| {
                details::open(s, &id, details::Tab::Settings, tx);
            })
            .into(),
        ]);
    }
    conversation_end(s, &mut rows, &channel);
    rows.extend(open_rows(s, Pane::Channel(id.clone()), false));
    if channel.is_member {
        rows.extend([Row::Line, leave_row(&channel)]);
    }
    rows
}

/// Leaves a public channel at once. A private one asks first, because only an invitation opens it
/// again.
pub fn leave(s: &mut State, channel: &Channel) {
    let id = channel.id.clone();
    if channel.kind == ruck_slack::model::ChannelKind::Public {
        return s.send(Cmd::Leave(id));
    }
    overlay::confirm(
        s,
        Confirm {
            title: format!("Leave #{}?", channel.name),
            text: "This channel is private. To join it again, someone must invite you.".into(),
            ok: "Leave channel".into(),
            danger: true,
            run: Rc::new(move |s, _| s.send(Cmd::Leave(id.clone()))),
        },
    );
}

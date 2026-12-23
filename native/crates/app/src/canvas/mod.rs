//! Canvases: Slack's documents, as a page, beside a conversation or in a tab of a channel.

mod blocks;
pub mod comments;
mod doc;
mod files;
mod keys;
mod range;
pub mod scenes;
#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::rc::Rc;

use rune::{
    Align, ClipboardContent, Cursor, Cx, El, InputCause, InputPress, KeyEvent, RichStyle,
    ScrollSpec, Side, TextEdit, TextHighlight, TextStyle, Tx, col, el, row, spacer, text,
    text_input,
};
use rustc_hash::{FxHashMap, FxHashSet};
use taut_slack::Id;
use taut_slack::body::Inline;
use taut_slack::canvas::{self, Frame, Kind};
use taut_slack::client::Error;
use taut_slack::engine::{Cmd, Event};

use crate::composer::{self, complete, rules};
use crate::icons::Icon;
use crate::menus::{self, Row};
use crate::messages::{self, body};
use crate::overlay::{self, Confirm};
use crate::state::{Page, Pane, State};
use crate::{documents, file_sections, spelling, theme, ui};

pub use comments::look_at;
use doc::{Cell, Doc, Item, Part};

/// How long the user must rest before the canvas saves, in seconds.
const REST: f64 = 0.8;
/// The widest that text gets.
const WIDTH: f32 = 768.0;
const INDENT: f32 = 28.0;

const TITLE: TextStyle = font(28.0, 700.0, 34.0);
const BIG: TextStyle = font(22.0, 700.0, 30.0);
const MEDIUM: TextStyle = font(18.0, 700.0, 27.0);
const SMALL: TextStyle = font(15.0, 700.0, 22.0);

const fn font(size: f32, weight: f32, line_height: f32) -> TextStyle {
    let mut style = TextStyle::new(size, weight);
    style.line_height = line_height;
    style
}

#[derive(Default)]
pub struct Ui {
    docs: FxHashMap<Id, Doc>,
    failed: FxHashMap<Id, String>,
    asked: FxHashSet<Id>,
    /// Canvases that a view wanted to draw and did not have.
    wanted: RefCell<Vec<Id>>,
    /// The part that had the caret last. The buttons change it.
    last: Option<Spot>,
    /// The open menu for what to put in, and the line that is picked.
    menu: Option<Menu>,
    /// A selection over more than one part.
    range: Option<range::Range>,
    /// Where the pointer went down in a field.
    pressed: Option<(Spot, usize)>,
    carry: Option<blocks::Carry>,
    /// What the user copied here, as text and as blocks.
    copied: Option<(String, Vec<taut_slack::canvas::Block>)>,
    comments: comments::Ui,
    /// The canvas that files are over now.
    over: Option<Id>,
    /// Slack takes no changes from here, so the canvases are only for reading.
    refused: bool,
}

/// One text field of a canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spot {
    canvas: Id,
    part: u64,
    /// The row and column in a table.
    cell: Option<(usize, usize)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    /// Typed: `/` at the start of a line, then a part of a name.
    Slash(usize),
    /// Opened from the button that names the text style.
    Styles,
}

impl Spot {
    fn new(canvas: &Id, part: u64) -> Self {
        Self {
            canvas: canvas.clone(),
            part,
            cell: None,
        }
    }

    /// The key of the text field.
    pub fn key(&self) -> String {
        match self.cell {
            Some((row, column)) => {
                format!("canvas-{}-{}-{row}-{column}", self.canvas, self.part)
            }
            None => format!("canvas-{}-{}", self.canvas, self.part),
        }
    }
}

impl Ui {
    fn part_mut(&mut self, spot: &Spot) -> Option<&mut Part> {
        self.docs.get_mut(&spot.canvas)?.part_mut(spot.part)
    }

    pub fn edit(&self, spot: &Spot) -> Option<&TextEdit> {
        let doc = self.docs.get(&spot.canvas)?;
        let part = &doc.parts[doc.at(spot.part)?];
        match spot.cell {
            Some((row, column)) => Some(&part.cells.get(row)?.get(column)?.edit),
            None => Some(&part.edit),
        }
    }

    pub fn edit_mut(&mut self, spot: &Spot) -> Option<&mut TextEdit> {
        let part = self.part_mut(spot)?;
        match spot.cell {
            Some((row, column)) => Some(&mut part.cells.get_mut(row)?.get_mut(column)?.edit),
            None => Some(&mut part.edit),
        }
    }

    /// The title, once the canvas is loaded.
    pub fn title(&self, canvas: &str) -> Option<&str> {
        self.docs.get(canvas).map(|doc| doc.title.as_str())
    }
}

/// The first canvas that a channel has, for snapshots.
pub fn first(s: &State) -> Id {
    let store = s.store();
    let mut found = store
        .channels()
        .filter_map(|channel| channel.canvas.clone());
    found.next().unwrap_or_default()
}

/// Opens a canvas beside the conversation.
pub fn open(s: &mut State, canvas: &Id, tx: &mut Tx) {
    if s.window_by_keys(Pane::Canvas(canvas.clone()), None, tx) {
        return;
    }
    load(s, canvas);
    s.open_pane(Some(Pane::Canvas(canvas.clone())), tx);
}

/// Opens a canvas as the page.
pub fn open_page(s: &mut State, canvas: &Id, tx: &mut Tx) {
    if s.window_by_keys(Pane::Canvas(canvas.clone()), None, tx) {
        return;
    }
    if s.splits(tx) {
        return open(s, canvas, tx);
    }
    load(s, canvas);
    if s.side_pane() == Some(&Pane::Canvas(canvas.clone())) {
        s.open_pane(None, tx);
    }
    s.go(Page::Canvas(canvas.clone()), tx);
}

/// Asks Slack for the newest version.
pub fn load(s: &mut State, canvas: &Id) {
    s.canvas.asked.insert(canvas.clone());
    s.send(Cmd::Canvas(canvas.clone()));
}

/// Handles what the engine says about canvases.
pub fn landed(s: &mut State, event: &Event) {
    match event {
        Event::Canvas(canvas) => {
            s.canvas.failed.remove(&canvas.id);
            documents::learn(s, &canvas.info);
            comments::want(s, &canvas.id);
            let mut doc = s.canvas.docs.remove(&canvas.id).unwrap_or_default();
            doc.merge(s, (**canvas).clone());
            doc.editable &= !s.canvas.refused;
            s.canvas.docs.insert(canvas.id.clone(), doc);
        }
        Event::CanvasFailed { canvas, error } => {
            s.canvas.failed.insert(canvas.clone(), error.to_string());
            if let Some(doc) = s.canvas.docs.get_mut(canvas) {
                doc.saving = false;
            }
        }
        Event::FileChanged(id) => {
            // Slack also reports the user's own changes, whose answer is on its way.
            let known = s.canvas.docs.get(id);
            if known.is_some_and(|doc| !doc.saving && doc.due.is_none()) {
                s.send(Cmd::Canvas(id.clone()));
            }
        }
        Event::FileGone(id) => {
            s.canvas.docs.remove(id);
            s.canvas
                .failed
                .insert(id.clone(), "Somebody deleted this canvas".to_owned());
        }
        Event::Message { channel, .. } | Event::Deleted { channel, .. } => {
            comments::landed(s, channel);
        }
        _ => {}
    }
}

/// Whether Slack refused a change because it takes none with the token of a person.
pub fn is_refused(what: &str, error: &Error) -> bool {
    let code = Error::Slack("not_allowed_token_type".to_owned());
    what == "change the canvas" && *error == code
}

pub fn refused(s: &mut State, tx: &mut Tx) {
    s.canvas.refused = true;
    let mut changed = None;
    for (id, doc) in &mut s.canvas.docs {
        doc.editable = false;
        if doc.saving {
            changed = Some(id.clone());
        }
    }
    let button = changed.map(|id| {
        let run: overlay::Run = Rc::new(move |s: &mut State, tx: &mut Tx| {
            let url = documents::link(s, &id);
            s.browse(&url, tx);
        });
        ("Open in Slack", run)
    });
    let words = "Slack lets only its own app change canvases. This change is not saved.";
    overlay::toast_with(s, words.to_owned(), button, tx);
}

/// Loads what the views asked for and saves what rests.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    for id in s.canvas.wanted.take() {
        if s.canvas.asked.insert(id.clone()) {
            s.send(Cmd::Canvas(id));
        }
    }
    let mut out = Vec::new();
    for (id, doc) in &mut s.canvas.docs {
        match doc.due {
            Some(due) if due <= now && !doc.saving => {
                doc.due = None;
                let changes = doc.changes();
                if !changes.is_empty() {
                    doc.saving = true;
                    out.push(Cmd::EditCanvas {
                        canvas: id.clone(),
                        changes,
                    });
                }
            }
            Some(due) if due > now => tx.wake_at(due),
            _ => {}
        }
    }
    let changed = !out.is_empty();
    for cmd in out {
        s.send(cmd);
    }
    changed
}

/// Call after each change. The canvas saves when the user rests.
fn touched(s: &mut State, canvas: &Id, tx: &mut Tx) {
    if let Some(doc) = s.canvas.docs.get_mut(canvas) {
        let due = tx.clock() + REST;
        doc.due = Some(due);
        tx.wake_at(due);
    }
}

/// Call before something changes the text of a field.
pub fn changes(s: &mut State, spot: &Spot) {
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        doc.remember();
    }
}

/// Call after something changed the text of a field.
pub fn changed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        doc.watch((spot.part, spot.cell));
    }
    touched(s, &spot.canvas, tx);
}

/// The text of a field changed.
fn typed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let at = (spot.part, spot.cell);
    let over = range::of(s, &spot.canvas).is_some();
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        if over {
            doc.remember_typed(at);
        } else {
            doc.typed(at, tx.clock());
        }
    }
    if over && range::typed(s, spot, tx) {
        return;
    }
    // Many Linux desktops send every character through an input method.
    let by_hand = matches!(
        tx.input_cause(),
        Some(InputCause::Typed | InputCause::ImeCommit)
    );
    let shape = by_hand && spot.cell.is_none() && keys::shape(s, spot, tx);
    if by_hand && !shape {
        let name = s.canvas.edit_mut(spot).and_then(|e| rules::shortcode(e));
        let pill = name.and_then(|(range, name)| {
            let known = taut_slack::emoji::unicode(&name).is_some()
                || s.store().custom_emoji(&name).is_some();
            let pill = known.then(|| composer::draft::pill(s, &Inline::Emoji(name)))??;
            Some((range, pill))
        });
        let code = s
            .canvas
            .part_mut(spot)
            .is_some_and(|part| part.kind == Kind::Code);
        if let Some(edit) = s.canvas.edit_mut(spot).filter(|_| !code) {
            match pill {
                Some((range, (id, label))) => {
                    edit.break_history_group();
                    edit.replace_with_pill(range, id, &label);
                }
                None => rules::marks(edit),
            }
        }
    }
    let slash = spot.cell.is_none() && !found(s, spot).is_empty();
    s.canvas.menu = slash.then_some(Menu::Slash(0));
    changed(s, spot, tx);
    complete::update(s, &complete::Field::Canvas(spot.clone()), tx);
}

/// What the user can put in, with the name and the icon.
const ITEMS: &[(Item, &str, Icon)] = &[
    (Item::Text, "Paragraph", Icon::Text),
    (Item::Big, "Big heading", Icon::Heading1),
    (Item::Medium, "Medium heading", Icon::Heading2),
    (Item::Small, "Small heading", Icon::Heading3),
    (Item::Bullets, "Bulleted list", Icon::BulletList),
    (Item::Numbers, "Ordered list", Icon::NumberList),
    (Item::Checks, "Checklist", Icon::CheckList),
    (Item::Quote, "Quote", Icon::Quote),
    (Item::Code, "Code block", Icon::CodeBlock),
    (Item::Divider, "Divider", Icon::Minus),
    (Item::Table, "Table", Icon::Table),
    (Item::File, "Image or file", Icon::Files),
    (Item::Callout, "Callout", Icon::Callout),
    (Item::TwoColumns, "2 columns", Icon::Columns2),
    (Item::ThreeColumns, "3 columns", Icon::Columns3),
];

/// The items that fit what the user typed after a slash.
fn found(s: &mut State, spot: &Spot) -> Vec<Item> {
    let Some(part) = s.canvas.part_mut(spot) else {
        return Vec::new();
    };
    let Some(query) = part.edit.text.strip_prefix('/') else {
        return Vec::new();
    };
    if part.kind != Kind::Text {
        return Vec::new();
    }
    fitting(&query.to_lowercase(), part.frame)
}

// ---- view ----

/// The canvas with a header, in the side pane.
pub fn pane(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let title = s.canvas.title(id).unwrap_or("Canvas").to_owned();
    let page = id.clone();
    let header = header(s, id, &title, true)
        .child(
            ui::icon_button("canvas-expand", "Open in the main window", Icon::Expand).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.open_pane(None, tx);
                    open_page(s, &page, tx);
                },
            ),
        )
        .children(ui::pane_close(s, "canvas-close"));
    col()
        .key("canvas-pane")
        .role("complementary")
        .label(title)
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(view(s, id, cx))
}

/// The canvas with a header, as the page.
pub fn page(s: &State, id: &Id, cx: &mut Cx<State>) -> Vec<El> {
    let title = s.canvas.title(id).unwrap_or("Canvas").to_owned();
    vec![header(s, id, &title, false), view(s, id, cx)]
}

/// The canvas in a tab of a channel, with its buttons over it.
pub fn tab(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let buttons = ui::surface(row())
        .pin(None, Some(12.0), Some(20.0), None)
        .padding(4.0)
        .gap(2.0)
        .center_y()
        .radius(8.0)
        .children(tools(s, id, true));
    view(s, id, cx).child(buttons)
}

/// The buttons for all of a canvas.
fn tools(s: &State, id: &Id, narrow: bool) -> Vec<El> {
    let (talks, more) = (id.clone(), id.clone());
    let count = comments::count(s, id);
    let label = match count {
        0 => "Comments".to_owned(),
        count => format!("Comments: {}", ui::count(count, "thread")),
    };
    let dot = (count > 0).then(|| {
        el().size(8.0, 8.0)
            .radius(4.0)
            .fill(theme::link())
            .border(1.0, theme::bg())
            .pin(None, Some(4.0), Some(4.0), None)
    });
    let comments = ui::icon_button("canvas-comments", &label, Icon::AddComment)
        .children(dot)
        .on_press(move |s: &mut State, tx: &mut Tx| comments::show_all(s, &talks, tx));
    let edited = (!narrow).then(|| documents::edited(s, id)).flatten();
    edited
        .into_iter()
        .chain([
            comments,
            documents::share::button(s, id),
            ui::icon_button("canvas-more", "More options", Icon::More)
                .on_press(move |s: &mut State, tx: &mut Tx| more_menu(s, &more, tx)),
        ])
        .collect()
}

fn more_menu(s: &mut State, id: &Id, tx: &mut Tx) {
    file_sections::ready(s);
    let gone = id.clone();
    let mut rows = documents::rows(s, id);
    let owned = documents::is_owner(s, id);
    if owned {
        rows.push(Row::Line);
        rows.push(
            menus::Item::new("Delete canvas…", Icon::Trash, move |s, _| {
                delete(s, &gone)
            })
            .danger()
            .into(),
        );
    }
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "canvas-more", Side::Bottom, Align::End);
}

/// The address of a canvas, which Slack's own clients open.
pub fn link(s: &State, id: &Id) -> String {
    documents::link(s, id)
}

fn header(s: &State, id: &Id, title: &str, narrow: bool) -> El {
    let saving = s
        .canvas
        .docs
        .get(id)
        .is_some_and(|doc| doc.saving || doc.due.is_some());
    let back = narrow.then(|| ui::back(s)).flatten();
    let low = narrow && ui::is_low(s);
    row()
        .w_full()
        .h(50.0)
        .pl(if back.is_some() { 16.0 } else { 20.0 })
        .pr(12.0)
        .gap(4.0)
        .center_y()
        .border_sides(
            [0.0, 0.0, if low { 0.0 } else { 1.0 }, 0.0],
            theme::border(),
        )
        .children(back)
        .child(Icon::Canvas.el(20.0, theme::link()))
        .child(el().w(4.0))
        .child(
            text(title.to_owned())
                .role("heading")
                .font(if low { theme::NAME } else { theme::TITLE })
                .color(if low { theme::body() } else { theme::text() })
                .shrink()
                .truncate(),
        )
        .children(saving.then(|| {
            text("Saving…")
                .font(theme::LABEL)
                .color(theme::muted())
                .ml(8.0)
        }))
        .child(spacer())
        .children(tools(s, id, narrow))
}

fn delete(s: &mut State, id: &Id) {
    let gone = id.clone();
    let title = s.canvas.title(id).unwrap_or("this canvas").to_owned();
    overlay::confirm(
        s,
        Confirm {
            title: "Delete this canvas?".into(),
            text: format!("Nobody can open “{title}” after this. You cannot take it back."),
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s: &mut State, tx: &mut Tx| {
                s.send(Cmd::DeleteFile(gone.clone()));
                if s.side_pane() == Some(&Pane::Canvas(gone.clone())) {
                    s.open_pane(None, tx);
                }
                if s.page == Page::Canvas(gone.clone()) {
                    s.leave_page(tx);
                }
            }),
        },
    );
}

/// The canvas alone, for a tab of a channel.
pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let place = el()
        .key(format!("canvas-{id}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::bg());
    let Some(doc) = s.canvas.docs.get(id) else {
        if let Some(error) = s.canvas.failed.get(id) {
            let id = id.clone();
            return place.center().child(
                ui::notice(Icon::Canvas, "This canvas did not open", error).child(
                    ui::button("canvas-retry", "Try again", ui::Look::Plain)
                        .mt(12.0)
                        .on_press(move |s: &mut State| {
                            s.canvas.failed.remove(&id);
                            load(s, &id);
                        }),
                ),
            );
        }
        s.canvas.wanted.borrow_mut().push(id.clone());
        return place.child(ui::loading("Loading the canvas"));
    };
    let place_key = format!("canvas-{id}-scroll");
    let width = cx.layout_size(&place_key).map_or(WIDTH, |[width, _]| width);
    let narrow = width < 560.0;
    let side = if narrow { 24.0 } else { 48.0 };
    let mut page = col()
        .w_full()
        .max_w(WIDTH + side + 48.0)
        .pl(side)
        // The comments stand at the right.
        .pr(48.0)
        .pt(32.0)
        .pb(16.0);
    let edits = doc.editable && !documents::templates::shows(s, id);
    let line = |at: usize, before: Option<&Part>| {
        let block = part_view(s, id, doc, at, before, edits);
        blocks::view(s, id, doc, at, block, edits).mt(space(before, &doc.parts[at]))
    };
    let mut before: Option<&Part> = None;
    let mut at = 0;
    while at < doc.parts.len() {
        let end = match doc.parts[at].frame {
            Some(frame) => at + doc.length(at, |part| part.number == frame.number),
            None => at + 1,
        };
        page = page.child(match doc.parts[at].frame {
            Some(frame) => {
                let below = before.is_some_and(|before| before.is_title);
                boxed(doc, frame, at..end, narrow, &line).mt(if below { 20.0 } else { 12.0 })
            }
            None => line(at, before),
        });
        before = doc.parts.get(end - 1);
        at = end;
    }
    // The rest of the canvas is the title and one line.
    let is_new = edits && doc.parts.len() <= 2 && doc.parts.iter().skip(1).all(Part::is_blank);
    let start = is_new.then(|| {
        let id = id.clone();
        ui::link("canvas-template", "Start with a template")
            .mt(12.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let to = documents::templates::To::Canvas(id.clone());
                documents::templates::open(s, to, tx);
            })
    });
    let page = page.children(start);
    let end = id.clone();
    let page = page.child(
        // The empty room below continues the text.
        el().key("canvas-end")
            .a11y_hidden()
            .w_full()
            .h(160.0)
            .cursor(Cursor::Text)
            .on_press(move |s: &mut State, tx: &mut Tx| keys::write_at_end(s, &end, tx)),
    );
    let place = if edits {
        files::drop_zone(s, place, id)
    } else {
        place
    };
    place
        .child(
            col()
                .key(place_key)
                .w_full()
                .h_full()
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(page),
        )
        .children(edits.then(|| buttons(s, id, width < 560.0)))
        .children(menu(s, id, cx))
}

/// A callout, or a layout with its columns next to each other.
fn boxed(
    doc: &Doc,
    frame: Frame,
    parts: std::ops::Range<usize>,
    narrow: bool,
    line: &dyn Fn(usize, Option<&Part>) -> El,
) -> El {
    let lines = |parts: std::ops::Range<usize>| {
        let first = parts.start;
        parts.map(move |at| line(at, (at > first).then(|| &doc.parts[at - 1])))
    };
    let key = format!("canvas-box-{}", doc.parts[parts.start].key);
    if frame.side == canvas::Side::Callout {
        return col()
            .key(key)
            .role("note")
            .label("Callout")
            .w_full()
            .padding(12.0)
            .radius(12.0)
            .border(1.0, theme::edge())
            .fill(theme::callout())
            .children(lines(parts));
    }
    let mut columns = Vec::new();
    let mut at = parts.start;
    while at < parts.end {
        let here = doc.parts[at].frame;
        let end = at + doc.length(at, |frame| Some(frame) == here);
        columns.push(
            col()
                .key(format!("{key}-{}", columns.len()))
                .role("group")
                .label("Column")
                .grow(1.0)
                .flex_basis(0.0)
                .shrink()
                .children(lines(at..end)),
        );
        at = end;
    }
    let place = if narrow { col() } else { row().items_start() };
    let place = place.key(key).role("group").label("Columns").w_full();
    place
        .gap(if narrow { 12.0 } else { 24.0 })
        .children(columns)
}

/// The room above a part. Slack uses the larger of the two margins that meet.
fn space(before: Option<&Part>, part: &Part) -> f32 {
    let Some(before) = before else { return 0.0 };
    let below = match before.kind {
        Kind::Heading(_) if before.is_title => 20.0,
        Kind::Heading(1) => 6.0,
        Kind::Heading(_) => 2.0,
        Kind::Quote => 12.0,
        Kind::Text => 4.0,
        Kind::Table(_) | Kind::File(_) | Kind::Card(_) | Kind::Code => 12.0,
        _ => 8.0,
    };
    let above = match part.kind {
        Kind::Heading(1) => 28.0,
        Kind::Heading(2) => 24.0,
        Kind::Heading(_) => 20.0,
        Kind::Text | Kind::Quote => 4.0,
        Kind::Table(_) | Kind::File(_) | Kind::Card(_) | Kind::Code => 12.0,
        _ => 8.0,
    };
    let list = |part: &Part| part.kind.depth().is_some();
    if list(before) && list(part) {
        4.0
    } else if before.kind == Kind::Quote && part.kind == Kind::Quote {
        0.0
    } else {
        f32::max(below, above)
    }
}

fn part_view(s: &State, id: &Id, doc: &Doc, at: usize, before: Option<&Part>, edits: bool) -> El {
    let part = &doc.parts[at];
    let spot = Spot::new(id, part.key);
    let (font, color) = match &part.kind {
        Kind::Heading(_) if part.is_title => (TITLE, theme::text()),
        Kind::Heading(1) => (BIG, theme::text()),
        Kind::Heading(2) => (MEDIUM, theme::text()),
        Kind::Heading(_) => (SMALL, theme::text()),
        Kind::Code => (theme::CODE, theme::text()),
        Kind::Check { done: true, .. } => (theme::BODY, theme::muted()),
        _ => (theme::BODY, theme::text()),
    };
    let write = || {
        let field = field(s, &spot, &part.edit, font, edits)
            .color(color)
            .label(doc::label(part).to_string());
        if matches!(part.kind, Kind::Check { done: true, .. }) {
            field.strikes([(0, part.edit.text.len(), None)])
        } else {
            field
        }
    };
    let item = |mark: El, depth: u8| {
        row()
            .w_full()
            .items_start()
            .pl(f32::from(depth) * INDENT)
            .child(el().w(INDENT).h(22.0).pr(6.0).child(mark.w_full()))
            .child(write().grow(1.0).shrink())
    };
    let marker = |mark: String| {
        text(mark)
            .font(theme::BODY)
            .color(theme::text())
            .align(Align::End)
            .a11y_hidden()
    };
    match &part.kind {
        Kind::Text | Kind::Heading(_) => {
            let empty = part.edit.text.is_empty();
            let hint = if part.is_title {
                "Untitled"
            } else if part.edit.focused || doc.parts.len() < 3 {
                "Write something, or type / for more"
            } else {
                ""
            };
            write()
                .w_full()
                .placeholder(if empty { hint } else { "" }, theme::faint())
        }
        Kind::Bullet { depth } => {
            let mark = ["•", "◦", "▪"][usize::from(*depth) % 3];
            item(marker(mark.to_owned()), *depth)
        }
        Kind::Number { depth, .. } => {
            let number = doc.number(at);
            let mark = match depth % 3 {
                0 => format!("{number}."),
                1 => format!("{}.", body::letters(number)),
                _ => format!("{}.", body::roman(number)),
            };
            item(marker(mark), *depth)
        }
        Kind::Check { depth, done } => {
            let (spot, done) = (spot.clone(), *done);
            let square = el().size(16.0, 16.0).center().radius(3.0);
            let square = if done {
                square
                    .fill(theme::green())
                    .child(Icon::Check.el(12.0, theme::on_color()))
            } else {
                square.border(1.0, theme::input_edge())
            };
            let mark = row()
                .key(format!("{}-check", spot.key()))
                .role("checkbox")
                .label(part.edit.text.clone())
                .checked(done)
                .focusable(true)
                .cursor(Cursor::Pointer)
                .h(22.0)
                .center_y()
                .child(square)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if !edits {
                        return;
                    }
                    changes(s, &spot);
                    if let Some(part) = s.canvas.part_mut(&spot)
                        && let Kind::Check { done, .. } = &mut part.kind
                    {
                        *done = !*done;
                        touched(s, &spot.canvas, tx);
                    }
                });
            item(mark, *depth)
        }
        Kind::Quote => {
            let joined = before.is_some_and(|before| before.kind == Kind::Quote);
            row()
                .w_full()
                .gap(12.0)
                .child(
                    el().w(4.0)
                        .self_stretch()
                        .radius(if joined { 0.0 } else { 3.0 })
                        .fill(theme::muted()),
                )
                .child(write().grow(1.0).shrink())
        }
        Kind::Code => el()
            .w_full()
            .px(12.0)
            .py(8.0)
            .radius(4.0)
            .fill(theme::surface())
            .border(1.0, theme::border())
            .child(write().w_full()),
        Kind::Divider => {
            let gone = spot.clone();
            row()
                .key(spot.key())
                .role("separator")
                .label("Divider")
                .focusable(edits)
                .w_full()
                .h(18.0)
                .center_y()
                .radius(4.0)
                .child(el().w_full().h(1.0).fill(theme::edge()))
                .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
                    keys::on_block_key(s, &gone, event, tx)
                })
        }
        Kind::Table(_) => table(s, &spot, &part.cells, edits),
        Kind::File(file) => match doc.file(file) {
            Some(file) => messages::files::single(s, file),
            None => files::waiting(part),
        },
        Kind::Card(url) => {
            let open = url.clone();
            row()
                .key(spot.key())
                .role("link")
                .label(url.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .gap(12.0)
                .padding(12.0)
                .center_y()
                .radius(12.0)
                .border(1.0, theme::border())
                .hover_fill(theme::hover())
                .child(Icon::Link.el(20.0, theme::muted()))
                .child(
                    text(url.clone())
                        .font(theme::BODY)
                        .color(theme::link())
                        .shrink()
                        .truncate(),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&open, tx))
        }
    }
}

fn table(s: &State, spot: &Spot, cells: &[Vec<Cell>], editable: bool) -> El {
    let out = col().w_full().hover_group().children(
        editable
            .then(|| {
                let columns = cells.first().map_or(1, Vec::len);
                blocks::adders(spot, cells.len(), columns)
            })
            .into_iter()
            .flatten(),
    );
    let mut grid = col()
        .key(spot.key())
        .role("table")
        .w_full()
        .radius(12.0)
        .border(1.0, theme::border())
        .clip_rounded(12.0);
    for (at, line) in cells.iter().enumerate() {
        let mut shown = row().w_full().items_stretch();
        if at > 0 {
            shown = shown.border_sides([1.0, 0.0, 0.0, 0.0], theme::border());
        }
        for (column, cell) in line.iter().enumerate() {
            let spot = Spot {
                cell: Some((at, column)),
                ..spot.clone()
            };
            let font = if at == 0 {
                theme::BODY_BOLD
            } else {
                theme::BODY
            };
            let mut place = el().grow(1.0).flex_basis(0.0).shrink().px(12.0).py(8.0);
            if column > 0 {
                place = place.border_sides([0.0, 0.0, 0.0, 1.0], theme::border());
            }
            shown = shown.child(
                place
                    .child(
                        field(s, &spot, &cell.edit, font, editable)
                            .label("Cell")
                            .color(theme::text())
                            .w_full(),
                    )
                    .children(editable.then(|| blocks::cell_button(s, &spot)).flatten()),
            );
        }
        grid = grid.child(shown);
    }
    out.child(grid)
}

fn field(s: &State, spot: &Spot, edit: &TextEdit, font: TextStyle, editable: bool) -> El {
    let (bound, typed_at, keyed, moved) = (spot.clone(), spot.clone(), spot.clone(), spot.clone());
    let (pressed, pasted) = (spot.clone(), spot.clone());
    let me = s.store().me.to_string();
    let pictures: FxHashMap<String, rune::InlineImage> = edit
        .pills()
        .filter_map(|(_, id)| {
            let name = id.strip_prefix(':')?.trim_end_matches(':');
            Some((id.to_owned(), composer::picture(s, name)?))
        })
        .collect();
    let field = text_input(edit, font)
        .key(spot.key())
        .no_focus_ring()
        .caret(theme::text(), theme::selection())
        .rich_style(RichStyle {
            code_fg: Some(theme::code()),
            code_bg: theme::surface(),
            code_block_bg: theme::surface(),
            link: theme::link(),
            quote_bar: theme::muted(),
            marker: Some(theme::text()),
        })
        .pill_style(move |id| composer::pill_style(id, &me))
        .pill_inline_image(move |id| pictures.get(id).cloned())
        .return_inserts_newline(true)
        .on_input_selection(move |s: &mut State, tx: &mut Tx| {
            if s.canvas.last.as_ref() != Some(&moved) {
                s.canvas.last = Some(moved.clone());
                s.canvas.menu = None;
            }
            range::selected(s, &moved);
            if let Some(doc) = s.canvas.docs.get_mut(&moved.canvas) {
                doc.watch((moved.part, moved.cell));
            }
            complete::update(s, &complete::Field::Canvas(moved.clone()), tx);
        })
        .on_input_press(move |s: &mut State, press: &InputPress, _: &mut Tx| {
            range::pressed(s, &pressed, press)
        });
    let field = spelling::field(s, field, edit, move |s: &mut State| {
        s.canvas.edit_mut(&bound)
    });
    let field = match range::shade(s, spot) {
        Some(range) => field.text_highlight(
            TextHighlight::new(range, theme::selection())
                .pad(0.0)
                .radius(0.0)
                .vpad(0.0),
        ),
        None => field,
    };
    if editable {
        field
            .on_input_change(move |s: &mut State, tx: &mut Tx| typed(s, &typed_at, tx))
            .on_input_key(move |s: &mut State, event, tx: &mut Tx| {
                keys::on_key(s, &keyed, event, tx)
            })
            .on_input_paste(
                move |s: &mut State, content: &ClipboardContent, tx: &mut Tx| {
                    files::paste(s, &pasted, content, tx) || range::paste(s, &pasted, content, tx)
                },
            )
    } else {
        field.read_only(true)
    }
}

/// The buttons that float over the end of the canvas.
fn buttons(s: &State, id: &Id, narrow: bool) -> El {
    let last = s.canvas.last.as_ref().filter(|spot| spot.canvas == *id);
    let doc = s.canvas.docs.get(id);
    let part = last.and_then(|spot| {
        let doc = doc?;
        doc.parts.get(doc.at(spot.part)?)
    });
    let kind = part.map(|part| &part.kind);
    let style = ITEMS[..4]
        .iter()
        .find(|(item, ..)| kind.is_some_and(|kind| item.is(kind)))
        .map_or("Paragraph", |(_, name, _)| *name);
    let line = || el().w(1.0).h(20.0).mx(4.0).fill(theme::border());
    let item = |item: Item, label: &str, icon: Icon| {
        let on = kind.is_some_and(|kind| item.is(kind));
        let id = id.clone();
        composer::tool(format!("canvas-item-{item:?}"), label, icon, on)
            .on_press(move |s: &mut State, tx: &mut Tx| keys::pick(s, &id, item, tx))
    };
    let mark = |mark: rune::Mark, label: &str, icon: Icon| {
        let on = part.is_some_and(|part| part.edit.has_mark(&mark));
        let id = id.clone();
        composer::tool(format!("canvas-mark-{label}"), label, icon, on)
            .on_press(move |s: &mut State, tx: &mut Tx| keys::mark(s, &id, mark.clone(), tx))
    };
    let styles = row()
        .key("canvas-styles")
        .role("button")
        .label("Text style")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(4.0)
        .hover_fill(theme::hover())
        .child(text(style).font(theme::LABEL).color(theme::text()))
        .child(Icon::Down.el(14.0, theme::muted()))
        .on_press(|s: &mut State, _: &mut Tx| {
            s.canvas.menu = (s.canvas.menu != Some(Menu::Styles)).then_some(Menu::Styles);
        });
    let bar = ui::surface(row())
        .key("canvas-buttons")
        .role("toolbar")
        .label("Formatting")
        .padding(4.0)
        .gap(1.0)
        .center_y()
        .radius(8.0)
        .child(styles)
        .child(line())
        .child(mark(rune::Mark::Bold, "Bold", Icon::Bold))
        .child(mark(rune::Mark::Italic, "Italic", Icon::Italic))
        .child(mark(rune::Mark::Strike, "Strikethrough", Icon::Strike))
        .child(mark(rune::Mark::Code, "Code", Icon::Code))
        .child(line())
        .child(item(Item::Bullets, "Bulleted list", Icon::BulletList))
        .child(item(Item::Numbers, "Ordered list", Icon::NumberList))
        .child(item(Item::Checks, "Checklist", Icon::CheckList));
    // In a narrow pane the menu that `/` opens has the rest.
    let bar = if narrow {
        bar
    } else {
        bar.child(line())
            .child(item(Item::Quote, "Quote", Icon::Quote))
            .child(item(Item::Code, "Code block", Icon::CodeBlock))
            .child(item(Item::Divider, "Divider", Icon::Minus))
            .child(item(Item::Table, "Table", Icon::Table))
            .child(item(Item::File, "Image or file", Icon::Files))
            .child(line())
            .child(item(Item::Callout, "Callout", Icon::Callout))
            .child(item(Item::TwoColumns, "2 columns", Icon::Columns2))
    };
    row()
        .pin(Some(0.0), None, Some(0.0), Some(16.0))
        .center()
        .child(bar)
}

/// The menu of what to put in.
fn menu(s: &State, id: &Id, cx: &Cx<State>) -> Option<El> {
    let open = s.canvas.menu?;
    let spot = s.canvas.last.as_ref().filter(|spot| spot.canvas == *id)?;
    let (anchor, side, items, active) = match open {
        Menu::Styles => (
            "canvas-styles".to_owned(),
            Side::Top,
            ITEMS[..4]
                .iter()
                .map(|(item, ..)| *item)
                .collect::<Vec<_>>(),
            None,
        ),
        Menu::Slash(active) => {
            let doc = s.canvas.docs.get(id)?;
            let part = doc.parts.get(doc.at(spot.part)?)?;
            let query = part.edit.text.strip_prefix('/')?.to_lowercase();
            (
                spot.key(),
                Side::Bottom,
                fitting(&query, part.frame),
                Some(active),
            )
        }
    };
    let rows = items.iter().enumerate().map(|(at, item)| {
        let (_, name, icon) = ITEMS.iter().find(|(known, ..)| known == item)?;
        let (item, id) = (*item, id.clone());
        let line = ui::menu_item(format!("canvas-pick-{at}"), Some(*icon), name).on_press(
            move |s: &mut State, tx: &mut Tx| {
                if matches!(s.canvas.menu, Some(Menu::Slash(_))) {
                    keys::cut_slash(s);
                }
                keys::pick(s, &id, item, tx);
            },
        );
        Some(if active == Some(at) {
            line.fill(theme::selected())
        } else {
            line
        })
    });
    let list = ui::surface(col())
        .key("canvas-menu")
        .role("menu")
        .label("Insert")
        .w(240.0)
        .py(8.0)
        .children(rows.flatten());
    let list = ui::beside(s, cx, list, &anchor, side, Align::Start, 6.0);
    Some(if active.is_none() {
        list.modal(true, |s: &mut State| s.canvas.menu = None)
    } else {
        list
    })
}

/// Whether an item can go into this box. A box holds no other box, and no table.
fn goes_in(item: Item, frame: Option<Frame>) -> bool {
    let boxes = [Item::Callout, Item::TwoColumns, Item::ThreeColumns];
    frame.is_none() || !(boxes.contains(&item) || item == Item::Table)
}

/// The items that fit a part of a name.
fn fitting(query: &str, frame: Option<Frame>) -> Vec<Item> {
    let fits = |name: &str| {
        let name = name.to_lowercase();
        name.starts_with(query) || name.split(' ').any(|word| word.starts_with(query))
    };
    let items = ITEMS
        .iter()
        .filter(|(item, name, _)| fits(name) && goes_in(*item, frame));
    items.map(|(item, ..)| *item).collect()
}

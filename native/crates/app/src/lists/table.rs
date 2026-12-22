//! The table of a list.

use rune::{
    Color, Cursor, El, GrowthSpec, Key, KeyEvent, PayloadHoverPhase, PointerPress, Tx, col, el,
    row, text,
};
use taut_slack::Id;
use taut_slack::lists::{Cell, Column, Kind, Section, View};

use super::cells::{self, Place, Spot};
use super::{LEFT, Open, What, add, fields, finish, item, put, section_key, set_cell, views};
use crate::icons::Icon;
use crate::state::State;
use crate::{theme, ui};

const HEADER: f32 = 44.0;
const ROW: f32 = 48.5;
/// The frame at both sides of the rows.
const EDGE: f32 = 4.0;
/// The button that adds a column.
const PLUS: f32 = 44.0;

/// A column as the open view shows it.
pub struct Field {
    pub column: Column,
    pub width: f32,
    pub wrap: bool,
}

/// One line of the table. Sections are places in `Open::sections`.
pub enum Line {
    Group(usize),
    Header(usize),
    Record {
        at: usize,
        section: usize,
        depth: u8,
        first: bool,
        last: bool,
    },
    Add(usize),
}

/// What the pointer drags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dragged {
    Record { list: Id, record: String },
    Column { list: Id, column: String },
}

/// Where the thing would go now: before the item or column with this ID.
#[derive(Default)]
pub struct Drag {
    pub over: Option<String>,
}

pub fn lines(open: &Open, view: &View, sections: &[Section]) -> Vec<Line> {
    let mut out = Vec::new();
    for (section, group) in sections.iter().enumerate() {
        if view.group.is_some() {
            out.push(Line::Group(section));
            if open.folded.contains(&section_key(group)) {
                continue;
            }
        }
        out.push(Line::Header(section));
        let start = out.len();
        for at in &group.records {
            let record = |at: usize, depth: u8| Line::Record {
                at,
                section,
                depth,
                first: false,
                last: false,
            };
            out.push(record(*at, 0));
            let id = &open.list.records[*at].id;
            if open.wide.contains(id) {
                for part in open.list.parts(id) {
                    let found = open.list.records.iter().position(|one| one.id == part.id);
                    out.extend(found.map(|at| record(at, 1)));
                }
            }
        }
        if let Some(Line::Record { first, .. }) = out.get_mut(start) {
            *first = true;
        }
        if let Some(Line::Record { last, .. }) = out.last_mut() {
            *last = true;
        }
        out.push(Line::Add(section));
    }
    out
}

fn total(open: &Open) -> f32 {
    let width: f32 = open.columns.iter().map(|field| field.width).sum();
    width + EDGE * 2.0 + PLUS
}

pub fn view(s: &State, open: &Open) -> El {
    let id = open.list.id.clone();
    let headers = open.lines.iter().enumerate();
    let headers: Vec<usize> = headers
        .filter(|(_, line)| matches!(line, Line::Header(_)))
        .map(|(at, _)| at)
        .collect();
    let (keys, rows, keyed) = (id.clone(), id.clone(), id.clone());
    let lit = s.lists.drag.over.clone();
    col()
        .key(format!("list-{id}-grid"))
        .role("grid")
        .label(open.list.title.clone())
        .focusable(true)
        .no_focus_ring()
        .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| on_key(s, &keyed, event, tx))
        .w(total(open) + LEFT * 2.0)
        .growth(GrowthSpec::default())
        .virtual_rows_key_with(
            open.lines.len(),
            ROW,
            move |s: &State, at, key| {
                if let Some(open) = s.lists.lists.get(&keys) {
                    key(&line_key(open, &open.lines[at]));
                }
            },
            move |s: &State, at| match s.lists.lists.get(&rows) {
                Some(open) => line(s, open, &open.lines[at]),
                None => el(),
            },
        )
        .virtual_rows_version((open.version, lit))
        .virtual_sticky_headers(headers)
}

fn line_key(open: &Open, line: &Line) -> String {
    let section = |at: &usize| section_key(&open.sections[*at]);
    match line {
        Line::Group(at) => format!("list-group-{}", section(at)),
        Line::Header(at) => format!("list-header-{}", section(at)),
        Line::Record { at, .. } => row_key(&open.list.records[*at].id),
        Line::Add(at) => format!("list-add-{}", section(at)),
    }
}

pub fn row_key(record: &str) -> String {
    format!("list-row-{record}")
}

/// The column that the open view groups by.
pub fn grouped(open: &Open) -> Option<&Column> {
    if open.archive.is_some() {
        return None;
    }
    open.list.column(&open.view()?.group.as_ref()?.column)
}

fn section_colors(open: &Open, section: usize) -> cells::Colors {
    match grouped(open) {
        Some(column) => cells::group_colors(column, open.sections[section].value.as_ref()),
        None => cells::colors("gray"),
    }
}

/// The name of a group.
pub fn section_name(s: &State, open: &Open, section: usize) -> String {
    let Some(column) = grouped(open) else {
        return String::new();
    };
    match &open.sections[section].value {
        Some(Cell::Check(_)) => column.name.clone(),
        Some(Cell::Number(stars)) if column.kind == Kind::Rating => {
            format!("{stars} of {}", column.max)
        }
        Some(value) => cells::plain(s, column, value),
        None => format!("No {}", column.name.to_lowercase()),
    }
}

fn line(s: &State, open: &Open, line: &Line) -> El {
    let id = &open.list.id;
    let width = total(open);
    match line {
        Line::Group(section) => {
            let colors = section_colors(open, *section);
            let key = section_key(&open.sections[*section]);
            let is_folded = open.folded.contains(&key);
            let count = open.sections[*section].records.len();
            let list = id.clone();
            let radii = if is_folded {
                [12.0; 4]
            } else {
                [12.0, 12.0, 0.0, 0.0]
            };
            row().pl(LEFT).pt(24.0).child(
                row()
                    .key("fold")
                    .role("button")
                    .label(section_name(s, open, *section))
                    .expanded(!is_folded)
                    .cursor(Cursor::Pointer)
                    .h(HEADER)
                    .pl(14.0)
                    .pr(17.0)
                    .gap(16.0)
                    .center_y()
                    .corners(radii)
                    .fill(colors.lane)
                    .child(if is_folded { Icon::Right } else { Icon::Down }.el(18.0, colors.text))
                    .child(
                        text(section_name(s, open, *section))
                            .font(theme::BODY_BOLD)
                            .color(colors.text),
                    )
                    .child(
                        text(ui::count(count, "item"))
                            .font(theme::BODY)
                            .color(colors.text),
                    )
                    .on_press(move |s: &mut State| {
                        if let Some(open) = s.lists.lists.get_mut(&list)
                            && !open.folded.remove(&key)
                        {
                            open.folded.insert(key.clone());
                        }
                        super::refresh(s, &list);
                    }),
            )
        }
        Line::Header(section) => {
            let colors = section_colors(open, *section);
            let radii = if grouped(open).is_some() {
                [0.0, 8.0, 0.0, 0.0]
            } else {
                [8.0, 8.0, 0.0, 0.0]
            };
            let frozen = open.view().is_some_and(|view| view.frozen);
            let cells = open.columns.iter().enumerate().map(|(at, field)| {
                let cell = header(s, id, field, *section, colors.text);
                let past = open.past.as_ref();
                let is_other = past.is_some_and(|past| past.has_column(&field.column.id));
                let cell = if is_other {
                    cell.fill(theme::changed())
                } else {
                    cell
                };
                if frozen && at == 0 {
                    cell.fill(colors.lane).sticky_left(0.0)
                } else {
                    cell
                }
            });
            let list = id.clone();
            let plus = format!("list-plus-{section}");
            let anchor = plus.clone();
            let add = open.can_edit().then(|| {
                ui::plain_button(plus, "Add a field")
                    .size(32.0, 32.0)
                    .ml(4.0)
                    .hover_fill(theme::hover())
                    .child(Icon::Plus.el(18.0, colors.text))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        fields::add(s, &list, fields::Place::End, &anchor, tx);
                    })
            });
            row().pl(LEFT).fill(theme::bg()).child(
                row()
                    .role("row")
                    .w(width)
                    .h(HEADER)
                    .px(EDGE)
                    .center_y()
                    .corners(radii)
                    .fill(colors.lane)
                    .children(cells)
                    .children(add),
            )
        }
        Line::Record {
            at,
            section,
            depth,
            first,
            last,
        } => record(s, open, *at, *section, *depth, [*first, *last]),
        Line::Add(section) => {
            let colors = section_colors(open, *section);
            let (list, value) = (id.clone(), open.sections[*section].value.clone());
            let ends = Dropped::end(id, open, *section);
            let place = row()
                .w(width)
                .h(if open.can_edit() { 44.0 } else { 8.0 })
                .px(EDGE)
                .corners([0.0, 0.0, 8.0, 8.0])
                .fill(colors.lane);
            let place = if open.can_edit() {
                place.child(
                    row()
                        .key("add")
                        .role("button")
                        .label("Add item")
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .grow(1.0)
                        .h_full()
                        .pl(16.0)
                        .gap(10.0)
                        .center_y()
                        .child(Icon::Plus.el(16.0, colors.text))
                        .child(text("Add item").font(theme::LABEL_BOLD).color(colors.text))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            add(s, &list, value.clone(), None, tx);
                        }),
                )
            } else {
                place
            };
            row().pl(LEFT).child(droppable(place, ends))
        }
    }
}

fn header(s: &State, id: &Id, field: &Field, section: usize, color: Color) -> El {
    let column = &field.column;
    let key = format!("list-header-{section}-{}", column.id);
    let (list, name, anchor) = (id.clone(), column.id.clone(), key.clone());
    let people = (column.kind == Kind::User && column.notify).then(|| Icon::Bell.el(16.0, color));
    let over = s.lists.drag.over.as_deref() == Some(&column.id);
    let cell = row()
        .key(key)
        .role("columnheader")
        .label(column.name.clone())
        .cursor(Cursor::Pointer)
        .hover_group()
        .w_full()
        .h(32.0)
        .mx(2.0)
        .pl(10.0)
        .pr(8.0)
        .gap(4.0)
        .center_y()
        .radius(4.0)
        .hover_fill(theme::hover())
        .child(
            text(column.name.clone())
                .font(theme::LABEL)
                .color(color)
                .shrink()
                .truncate(),
        )
        .children(people)
        .child(rune::spacer())
        .child(Icon::Down.el(16.0, color).group_opacity(0.0, 1.0))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            finish(s, tx);
            views::column_menu(s, &list, &name, &anchor, tx);
        });
    let cell = if column.is_primary {
        cell
    } else {
        let label = column.name.clone();
        cell.drag_payload(Dragged::Column {
            list: id.clone(),
            column: column.id.clone(),
        })
        .drag_preview_label(label)
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.lists.drag.over = None)
    };
    let (list, name) = (id.clone(), column.id.clone());
    let (dropped, target) = (id.clone(), column.id.clone());
    let hovered = column.id.clone();
    let width = field.width;
    let edge = el()
        .key(format!("list-edge-{section}-{}", column.id))
        .role("separator")
        .label("Column width")
        .cursor(Cursor::ResizeColumn)
        .w(8.0)
        .pin(None, Some(0.0), Some(-4.0), Some(0.0))
        .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
            if drag.phase == rune::Phase::Down {
                drag.data = width;
            }
            tx.instant();
            let to = drag.data + drag.x - drag.start_x;
            let done = drag.phase == rune::Phase::Up;
            views::resize(s, &list, &name, to, done);
        });
    let place = row()
        .w(width)
        .h(HEADER)
        .center_y()
        .accepts_payload(move |_: &State, payload| {
            let dragged = payload.downcast_ref::<Dragged>();
            matches!(dragged, Some(Dragged::Column { list, .. }) if *list == dropped)
        })
        .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
            let over = (hover.phase() != PayloadHoverPhase::Leave).then(|| hovered.clone());
            s.lists.drag.over = over;
        })
        .on_payload_drop_as(move |s: &mut State, dragged: &Dragged, _, _: &mut Tx| {
            s.lists.drag.over = None;
            if let Dragged::Column { list, column } = dragged {
                views::move_column(s, list, column, &target);
            }
        })
        .child(cell.shrink());
    let place = if column.is_primary {
        place
    } else {
        place.children(over.then(|| {
            el().w(2.0)
                .fill(theme::link())
                .pin(Some(-1.0), Some(6.0), None, Some(6.0))
        }))
    };
    place.child(edge)
}

/// Where an item lands that somebody lets go here.
struct Dropped {
    list: Id,
    /// Before this one, or at the end.
    before: Option<String>,
    section: Option<(String, Option<Cell>)>,
}

impl Dropped {
    fn end(list: &Id, open: &Open, section: usize) -> Self {
        let section = &open.sections[section];
        Self {
            list: list.clone(),
            before: None,
            section: Some((section_key(section), section.value.clone())),
        }
    }
}

/// Lets a line take an item. A thin line above it shows where the item goes.
fn droppable(line: El, to: Dropped) -> El {
    let (list, mark) = (to.list.clone(), to.before.clone());
    line.accepts_payload(move |_: &State, payload| {
        let dragged = payload.downcast_ref::<Dragged>();
        matches!(dragged, Some(Dragged::Record { list: from, .. }) if *from == list)
    })
    .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
        let is_here = hover.phase() != PayloadHoverPhase::Leave;
        s.lists.drag.over = mark.clone().filter(|_| is_here);
    })
    .on_payload_drop_as(move |s: &mut State, dragged: &Dragged, _, _: &mut Tx| {
        s.lists.drag.over = None;
        if let Dragged::Record { list, record } = dragged
            && to.before.as_ref() != Some(record)
        {
            put(s, list, record, to.before.as_deref(), to.section.clone());
        }
    })
}

/// Makes a part of an item start its drag.
pub fn draggable(handle: El, list: &Id, record: &str, name: String) -> El {
    handle
        .drag_payload(Dragged::Record {
            list: list.clone(),
            record: record.to_owned(),
        })
        .drag_preview_label(name)
        .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.lists.drag.over = None)
}

/// Lets a card or row take an item before itself.
pub fn drop_before(line: El, list: &Id, record: &str) -> El {
    let to = Dropped {
        list: list.clone(),
        before: Some(record.to_owned()),
        section: None,
    };
    droppable(line, to)
}

/// Lets the end of a group take an item.
pub fn drop_at_end(line: El, open: &Open, section: usize) -> El {
    droppable(line, Dropped::end(&open.list.id, open, section))
}

/// The line that shows where the dragged item goes.
pub fn drop_line(s: &State, record: &str) -> Option<El> {
    (s.lists.drag.over.as_deref() == Some(record)).then(|| {
        el().h(2.0)
            .fill(theme::link())
            .pin(Some(0.0), Some(-1.0), Some(0.0), None)
    })
}

fn record(
    s: &State,
    open: &Open,
    at: usize,
    section: usize,
    depth: u8,
    [first, last]: [bool; 2],
) -> El {
    let (list, record) = (&open.list, &open.list.records[at]);
    let colors = section_colors(open, section);
    let line_color = if grouped(open).is_some() {
        colors.edge
    } else {
        theme::canvas()
    };
    let is_open = matches!(s.side_pane(), Some(crate::state::Pane::Item { record: shown, .. }) if *shown == record.id);
    let count = open.columns.len();
    let frozen = open.view().is_some_and(|view| view.frozen);
    let cells = open.columns.iter().enumerate().map(|(place, field)| {
        let column = &field.column;
        let (is_first, is_last) = (place == 0, place + 1 == count);
        let here = open
            .at
            .as_ref()
            .is_some_and(|(row, name)| *row == record.id && *name == column.id);
        let what = What::Cell {
            record: record.id.clone(),
            column: column.id.clone(),
        };
        let edit = s.lists.is_editing(&list.id, &what, false);
        let spot = Spot {
            list: &list.id,
            record: &record.id,
            column,
            place: Place::Table,
            wrap: field.wrap,
        };
        let content = match edit {
            Some(edit) => super::field(s, edit, column.kind == Kind::Text)
                .label(column.name.clone())
                .w_full(),
            None => cells::value(s, &spot, record.cell(column).as_ref()),
        };
        let content = if is_first {
            name_cell(open, at, depth, content, edit.is_some())
        } else {
            row().w_full().items_start().child(content)
        };
        let corner = |on: bool| if on { 8.0 } else { 0.0 };
        let cell = row()
            .key(cells::key(&record.id, &column.id, false))
            .role("gridcell")
            .label(column.name.clone())
            .w(field.width)
            .min_h(ROW)
            .items_start()
            .pl(12.0)
            .pr(8.0)
            .pt(11.0)
            .pb(9.0)
            .corners([
                corner(first && is_first),
                corner(first && is_last),
                corner(last && is_last),
                corner(last && is_first),
            ])
            .child(content);
        let cell = if frozen && is_first {
            cell.sticky_left(0.0)
        } else {
            cell
        };
        let cell = if column.kind == Kind::File && open.can_edit() {
            super::files::drop_zone(cell, &spot)
        } else {
            cell
        };
        let cell = if here {
            cell.fill(if edit.is_some() {
                theme::bg()
            } else {
                theme::blue_wash()
            })
            .border(2.0, theme::link())
        } else {
            let past = open.past.as_ref();
            let is_other = past.is_some_and(|past| past.has_cell(&record.id, &column.id));
            let fill = if is_other {
                theme::changed()
            } else if is_open {
                cells::frame()
            } else {
                theme::bg()
            };
            cell.fill(fill)
                .group_fill(if is_other { fill } else { cells::frame() })
                .border_sides([1.0, 0.0, 0.0, 0.0], line_color)
        };
        if edit.is_some() {
            return cell;
        }
        let (id, row, name) = (list.id.clone(), record.id.clone(), column.id.clone());
        let (menu_id, menu_row, menu_name) = (id.clone(), row.clone(), name.clone());
        cell.on_press(move |s: &mut State, tx: &mut Tx| {
            finish(s, tx);
            go(s, &id, &row, &name, tx);
            cells::change(s, &id, &row, &name, false, tx);
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            finish(s, tx);
            go(s, &menu_id, &menu_row, &menu_name, tx);
            let rows = item::actions(s, &menu_id, &menu_row, Some(&menu_name));
            crate::menus::show(s, rows, [at.x, at.y], tx);
        })
    });
    let name = item::name(s, list, &record.id);
    let handle = el()
        .key(format!("list-handle-{}", record.id))
        .role("button")
        .label("Move the item")
        .cursor(Cursor::Grab)
        .w(16.0)
        .pin(Some(LEFT - 20.0), Some(0.0), None, Some(0.0))
        .center()
        .group_opacity(0.0, 1.0)
        .child(el().w(4.0).h(28.0).radius(2.0).fill(theme::white(0.3)));
    let line = row()
        .key("line")
        .role("row")
        .label(name.clone())
        .w(total(open))
        .items_stretch()
        .px(EDGE)
        .fill(colors.lane)
        .children(cells)
        .children(drop_line(s, &record.id));
    row()
        .hover_group()
        .pl(LEFT)
        .children(
            (open.can_edit() && depth == 0).then(|| draggable(handle, &list.id, &record.id, name)),
        )
        .child(if depth == 0 {
            drop_before(line, &list.id, &record.id)
        } else {
            line
        })
}

/// The first cell: the mark that a task is done, the name, and the buttons.
fn name_cell(open: &Open, at: usize, depth: u8, name: El, is_editing: bool) -> El {
    let (list, record) = (&open.list, &open.list.records[at]);
    let parts = list.parts(&record.id).len();
    let is_wide = open.wide.contains(&record.id);
    let fold = (parts > 0).then(|| {
        let (id, row) = (list.id.clone(), record.id.clone());
        ui::icon_button(
            format!("list-parts-{}", record.id),
            if is_wide {
                "Hide the parts"
            } else {
                "Show the parts"
            },
            if is_wide { Icon::Down } else { Icon::Right },
        )
        .size(20.0, 22.0)
        .on_press(move |s: &mut State| {
            if let Some(open) = s.lists.lists.get_mut(&id)
                && !open.wide.remove(&row)
            {
                open.wide.insert(row.clone());
            }
            super::refresh(s, &id);
        })
    });
    let comments = item::replies(open, record);
    let (id, row_id) = (list.id.clone(), record.id.clone());
    let (talk_id, talk_row) = (id.clone(), row_id.clone());
    let bubble = |count: usize| {
        el().size(22.0, 22.0)
            .center()
            .corners([11.0, 11.0, 2.0, 11.0])
            .fill(theme::muted())
            .child(
                text(count.to_string())
                    .font(theme::SMALL_BOLD)
                    .color(theme::bg()),
            )
    };
    let talk = ui::plain_button(format!("list-talk-{}", record.id), "Comments")
        .size(28.0, 28.0)
        .hover_fill(theme::hover())
        .child(if comments > 0 {
            bubble(comments)
        } else {
            Icon::AddComment.el(20.0, theme::muted())
        })
        .on_press(move |s: &mut State, tx: &mut Tx| item::talk(s, &talk_id, &talk_row, tx));
    let open_button = row()
        .key(format!("list-open-{}", record.id))
        .role("button")
        .label("Open item")
        .help("Open item")
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(4.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .hover_fill(theme::hover())
        .child(Icon::Pane.el(18.0, theme::text()))
        .child(text("Open").font(theme::LABEL_BOLD).color(theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            finish(s, tx);
            item::open(s, &id, &row_id, tx);
        });
    let buttons = row()
        .h(38.0)
        .px(5.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(open_button)
        .child(talk)
        .group_opacity(0.0, 1.0)
        .pin(None, Some(-7.0), Some(0.0), None);
    row()
        .w_full()
        .items_start()
        .gap(8.0)
        .pl(f32::from(depth) * 24.0)
        .children(done(list, record).map(|on| mark(list, record, on)))
        .children(fold)
        .child(name.shrink())
        .children((comments > 0 && !is_editing).then(|| {
            row()
                .grow(1.0)
                .min_w(30.0)
                .justify_end()
                .pr(4.0)
                .child(bubble(comments).group_opacity(1.0, 0.0))
        }))
        .children((!is_editing).then_some(buttons))
}

/// Whether a task is done. Other lists have no such mark.
pub fn done(list: &taut_slack::lists::List, record: &taut_slack::lists::Record) -> Option<bool> {
    let column = list.done_column()?;
    Some(record.cell(column) == Some(Cell::Check(true)))
}

/// The round button that says that a task is done.
pub fn mark(list: &taut_slack::lists::List, record: &taut_slack::lists::Record, on: bool) -> El {
    let column = list.done_column().map(|column| column.id.clone());
    let (id, row, column) = (
        list.id.clone(),
        record.id.clone(),
        column.unwrap_or_default(),
    );
    el().key(format!("list-done-{}", record.id))
        .role("checkbox")
        .label("Done")
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .h(22.0)
        .center()
        .child(cells::done_mark(on))
        .on_press(move |s: &mut State| {
            set_cell(s, &id, &row, &column, Some(Cell::Check(!on)));
        })
}

// ---- keyboard ----

/// Gives the keyboard to a cell.
pub fn go(s: &mut State, id: &Id, record: &str, column: &str, tx: &mut Tx) {
    if let Some(open) = s.lists.lists.get_mut(id) {
        open.at = Some((record.to_owned(), column.to_owned()));
        open.version += 1;
    }
    tx.focus(format!("list-{id}-grid"), false);
}

/// The cell some rows and columns away.
fn step(open: &Open, down: i32, right: i32) -> Option<(String, String)> {
    let (record, column) = open.at.as_ref()?;
    let records: Vec<&str> = open.shown().collect();
    let row = records.iter().position(|id| id == record)?;
    let place = open
        .columns
        .iter()
        .position(|field| field.column.id == *column)?;
    let to = |at: usize, by: i32, count: usize| {
        (at as i32 + by).clamp(0, count.saturating_sub(1) as i32) as usize
    };
    let record = records[to(row, down, records.len())];
    let field = &open.columns[to(place, right, open.columns.len())];
    Some((record.to_owned(), field.column.id.clone()))
}

fn walk(s: &mut State, id: &Id, down: i32, right: i32, tx: &mut Tx) {
    let to = s
        .lists
        .lists
        .get(id)
        .and_then(|open| step(open, down, right));
    if let Some((record, column)) = to {
        go(s, id, &record, &column, tx);
        tx.scroll_into_view(row_key(&record));
        tx.scroll_into_view(cells::key(&record, &column, false));
    }
}

fn on_key(s: &mut State, id: &Id, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(open) = s.lists.lists.get(id) else {
        return false;
    };
    let Some((record, column)) = open.at.clone() else {
        return false;
    };
    if event.mods.cmd || event.mods.alt || event.mods.ctrl {
        let Key::Text(key) = &event.key else {
            return false;
        };
        match key.as_str() {
            "c" => item::copy_cell(s, id, &record, &column, tx),
            "x" => {
                item::copy_cell(s, id, &record, &column, tx);
                set_cell(s, id, &record, &column, None);
            }
            "v" => return item::paste_cell(s, id, &record, &column),
            "z" | "Z" => super::step_back(s, id, event.mods.shift, tx),
            "y" => super::step_back(s, id, true, tx),
            _ => return false,
        }
        return true;
    }
    match &event.key {
        Key::Down => walk(s, id, 1, 0, tx),
        Key::Up => walk(s, id, -1, 0, tx),
        Key::Left => walk(s, id, 0, -1, tx),
        Key::Right => walk(s, id, 0, 1, tx),
        Key::Tab => walk(s, id, 0, if event.mods.shift { -1 } else { 1 }, tx),
        Key::Enter => cells::change(s, id, &record, &column, false, tx),
        Key::Text(typed) if typed == " " => item::open(s, id, &record, tx),
        Key::Backspace | Key::Delete => set_cell(s, id, &record, &column, None),
        Key::Escape => {
            if let Some(open) = s.lists.lists.get_mut(id) {
                open.at = None;
                open.version += 1;
            }
        }
        Key::Text(typed) => {
            let kind = open.list.column(&column).map(|column| column.kind);
            let Some(kind) = kind.filter(|kind| cells::is_text(*kind) && open.can_edit()) else {
                return false;
            };
            // Typing replaces the value.
            cells::change(s, id, &record, &column, false, tx);
            if let Some(edit) = &mut s.lists.edit {
                edit.text = cells::blank(kind);
                edit.text.insert(typed);
            }
        }
        _ => return false,
    }
    true
}

/// Keys in an open text field. Enter saves, Shift+Enter starts a line, Escape forgets.
pub fn edit_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(edit) = &s.lists.edit else {
        return false;
    };
    let (id, in_pane) = (edit.list.clone(), edit.in_pane);
    let in_table = matches!(edit.what, What::Cell { .. }) && !in_pane;
    match &event.key {
        Key::Enter if !event.mods.shift => {
            finish(s, tx);
            if in_table {
                walk(s, &id, 1, 0, tx);
            }
        }
        Key::Escape => {
            s.lists.edit = None;
            if in_table {
                tx.focus(format!("list-{id}-grid"), false);
            }
        }
        Key::Tab if in_table => {
            finish(s, tx);
            walk(s, &id, 0, if event.mods.shift { -1 } else { 1 }, tx);
        }
        _ => return false,
    }
    true
}

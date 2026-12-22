//! The board of a list: a lane for each group, with a card for each item.

use std::rc::Rc;

use rune::{Align, Color, Cursor, El, GrowthSpec, PointerPress, Side, Tx, col, el, row, text};
use taut_slack::lists::{Cell, Kind};

use super::cells::{self, Place, Spot};
use super::{LEFT, Open, add, fields, finish, item, table};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::{theme, ui};

const LANE: f32 = 340.0;

pub fn view(s: &State, open: &Open) -> El {
    let lanes = (0..open.sections.len()).map(|section| lane(s, open, section));
    row()
        .key(format!("list-{}-board", open.list.id))
        .role("list")
        .label(open.list.title.clone())
        .items_start()
        .px(LEFT)
        .gap(12.0)
        .children(lanes)
}

fn lane(s: &State, open: &Open, section: usize) -> El {
    let group = &open.sections[section];
    let colors = match table::grouped(open) {
        Some(column) => cells::group_colors(column, group.value.as_ref()),
        None => cells::colors("gray"),
    };
    let name = match table::grouped(open) {
        Some(_) => table::section_name(s, open, section),
        None => "All items".to_owned(),
    };
    let new = |label: &str, key: &str| {
        let (list, value) = (open.list.id.clone(), group.value.clone());
        ui::plain_button(format!("list-{key}-{section}"), label)
            .on_press(move |s: &mut State, tx: &mut Tx| add(s, &list, value.clone(), None, tx))
    };
    let editable = open.can_edit();
    let head = row()
        .w_full()
        .h(44.0)
        .pl(16.0)
        .pr(8.0)
        .gap(12.0)
        .center_y()
        .child(
            text(name.clone())
                .font(theme::BODY_BOLD)
                .color(colors.text)
                .shrink()
                .truncate(),
        )
        .child(
            text(ui::count(group.records.len(), "item"))
                .font(theme::LABEL)
                .color(colors.text)
                .grow(1.0),
        )
        .children(group_button(open, section, colors.text))
        .children(editable.then(|| {
            new("Add item", "new")
                .size(28.0, 28.0)
                .hover_fill(theme::hover())
                .child(Icon::Plus.el(18.0, colors.text))
        }));
    let (keys, rows) = (open.list.id.clone(), open.list.id.clone());
    let cards = col()
        .key(format!("list-lane-{section}"))
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows_key_with(
            group.records.len(),
            120.0,
            move |s: &State, at, key| {
                if let Some(open) = s.lists.lists.get(&keys)
                    && let Some(at) = open
                        .sections
                        .get(section)
                        .and_then(|one| one.records.get(at))
                {
                    key(&table::row_key(&open.list.records[*at].id));
                }
            },
            move |s: &State, at| {
                let open = s.lists.lists.get(&rows);
                let shown = open.and_then(|open| {
                    let at = *open.sections.get(section)?.records.get(at)?;
                    Some(card(s, open, at, colors))
                });
                shown.unwrap_or_else(el)
            },
        )
        .virtual_rows_version((open.version, s.lists.drag.over.clone()));
    let foot = if editable {
        el().w_full().h(48.0).center_y().px(5.0).child(
            new("Add item", "more")
                .key(format!("list-more-{section}"))
                .child(
                    row()
                        .h(32.0)
                        .px(12.0)
                        .gap(8.0)
                        .center_y()
                        .child(Icon::Plus.el(16.0, colors.text))
                        .child(text("Add item").font(theme::LABEL_BOLD).color(colors.text)),
                ),
        )
    } else {
        el().h(8.0)
    };
    let lane = col()
        .role("group")
        .label(name)
        .w(LANE)
        .radius(12.0)
        .fill(colors.lane)
        .child(head)
        .child(cards)
        .child(foot);
    table::drop_at_end(lane, open, section)
}

/// The label that a lane stands for.
fn choice_of(open: &Open, section: usize) -> Option<&str> {
    match open.sections.get(section)?.value.as_ref()? {
        Cell::Choices(ids) => ids.first().map(String::as_str),
        _ => None,
    }
}

/// The button with what a person can do with a lane, where a label makes it.
fn group_button(open: &Open, section: usize, color: Color) -> Option<El> {
    let column = table::grouped(open).filter(|_| open.can_edit())?.id.clone();
    let choice = choice_of(open, section)?.to_owned();
    let near = |section: Option<usize>| choice_of(open, section?).map(str::to_owned);
    let left = near(section.checked_sub(1));
    let right = near(section.checked_add(1));
    let id = open.list.id.clone();
    let key = format!("list-lane-more-{section}");
    let anchor = key.clone();
    let button = ui::plain_button(key, "More actions")
        .size(28.0, 28.0)
        .hover_fill(theme::hover())
        .child(Icon::More.el(18.0, color));
    Some(button.on_press(move |s: &mut State, tx: &mut Tx| {
        finish(s, tx);
        let mut rows: Vec<Row> = Vec::new();
        let (list, name, near) = (id.clone(), column.clone(), anchor.clone());
        rows.push(
            Item::new("Edit group", Icon::Edit, move |s, tx| {
                fields::edit(s, &list, &name, &near, tx);
            })
            .into(),
        );
        let sides = [
            ("Move left", Icon::ArrowLeft, &left),
            ("Move right", Icon::ArrowRight, &right),
        ];
        for (label, icon, other) in sides {
            let Some(other) = other.clone() else { continue };
            let (list, name, choice) = (id.clone(), column.clone(), choice.clone());
            rows.push(
                Item::new(label, icon, move |s, _| {
                    fields::change_choices(s, &list, &name, |choices| {
                        let at = |id: &str| choices.iter().position(|one| one.id == id);
                        if let (Some(from), Some(to)) = (at(&choice), at(&other)) {
                            let moved = choices.remove(from);
                            choices.insert(to, moved);
                        }
                    });
                })
                .into(),
            );
        }
        rows.push(Row::Line);
        let (list, name, choice) = (id.clone(), column.clone(), choice.clone());
        rows.push(
            Item::new("Delete group", Icon::Trash, move |s, _| {
                let (list, name, choice) = (list.clone(), name.clone(), choice.clone());
                overlay::confirm(
                    s,
                    Confirm {
                        title: "Delete group?".into(),
                        text: "Its items stay in the list, without this label.".into(),
                        ok: "Delete".into(),
                        danger: true,
                        run: Rc::new(move |s, _| {
                            fields::change_choices(s, &list, &name, |choices| {
                                choices.retain(|one| one.id != choice);
                            });
                        }),
                    },
                );
            })
            .danger()
            .into(),
        );
        menus::show(s, rows, [0.0; 2], tx);
        menus::beside(s, &*anchor, Side::Bottom, Align::Start);
        menus::width(s, 220.0);
    }))
}

fn card(s: &State, open: &Open, at: usize, colors: cells::Colors) -> El {
    let (list, record) = (&open.list, &open.list.records[at]);
    let grouped = table::grouped(open).map(|column| column.id.clone());
    let fields = open.columns.iter().filter_map(|field| {
        let column = &field.column;
        if column.is_primary
            || Some(&column.id) == grouped.as_ref()
            || Some(&column.id) == list.done_column().map(|column| &column.id)
        {
            return None;
        }
        let cell = record.cell(column)?;
        let spot = Spot {
            list: &list.id,
            record: &record.id,
            column,
            place: Place::Card,
            wrap: column.kind == Kind::Text,
        };
        Some(
            col()
                .max_w_full()
                .child(
                    text(column.name.clone())
                        .font(theme::LABEL)
                        .color(theme::input_edge()),
                )
                .child(
                    row()
                        .min_h(30.0)
                        .center_y()
                        .child(cells::value(s, &spot, Some(&cell))),
                ),
        )
    });
    let fields: Vec<El> = fields.collect();
    let name = item::name(s, list, &record.id);
    let comments = item::replies(open, record);
    let (id, row_id) = (list.id.clone(), record.id.clone());
    let (talk_id, talk_row) = (id.clone(), row_id.clone());
    let (more_id, more_row) = (id.clone(), row_id.clone());
    let (menu_id, menu_row) = (id.clone(), row_id.clone());
    let more = format!("list-card-more-{}", record.id);
    let anchor = more.clone();
    let buttons = row()
        .padding(3.0)
        .radius(6.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .group_opacity(0.0, 1.0)
        .pin(None, Some(7.0), Some(7.0), None)
        .child(
            ui::icon_button(
                format!("list-card-talk-{}", record.id),
                "Comments",
                Icon::AddComment,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| item::talk(s, &talk_id, &talk_row, tx)),
        )
        .child(ui::icon_button(more, "More actions", Icon::More).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let rows = item::actions(s, &more_id, &more_row, None);
                crate::menus::show(s, rows, [0.0; 2], tx);
                let side = rune::Side::Bottom;
                crate::menus::beside(s, anchor.clone(), side, rune::Align::End);
            },
        ));
    let is_open = matches!(s.side_pane(), Some(crate::state::Pane::Item { record: shown, .. }) if *shown == record.id);
    let past = open.past.as_ref();
    let is_other = past.is_some_and(|past| past.has_row(&record.id));
    let mut title = theme::BODY_BOLD;
    title.size = 18.0;
    title.line_height = 27.0;
    let card = col()
        .key("card")
        .role("button")
        .label(name.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .w_full()
        .px(17.0)
        .pt(13.0)
        .pb(17.0)
        .gap(8.0)
        .radius(8.0)
        .fill(if is_other {
            theme::changed()
        } else {
            theme::bg()
        })
        .border(1.0, if is_open { theme::link() } else { colors.edge })
        .hover_border(theme::input_edge())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .children(table::done(list, record).map(|on| table::mark(list, record, on)))
                .child(
                    text(if name.is_empty() {
                        "Untitled".to_owned()
                    } else {
                        name.clone()
                    })
                    .font(title)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
                ),
        )
        .children(
            (!fields.is_empty())
                .then(|| row().w_full().flex_wrap().gaps(8.0, 20.0).children(fields)),
        )
        .children((comments > 0).then(|| {
            row()
                .gap(4.0)
                .center_y()
                .child(Icon::Thread.el(14.0, theme::muted()))
                .child(
                    text(ui::count(comments, "comment"))
                        .font(theme::LABEL)
                        .color(theme::muted()),
                )
        }))
        .child(buttons)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            finish(s, tx);
            item::open(s, &id, &row_id, tx);
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            let rows = item::actions(s, &menu_id, &menu_row, None);
            crate::menus::show(s, rows, [at.x, at.y], tx);
        });
    let card = if list.editable {
        table::draggable(card, &list.id, &record.id, name)
    } else {
        card
    };
    let place = el()
        .w_full()
        .px(5.0)
        .pb(4.0)
        .child(card)
        .children(table::drop_line(s, &record.id));
    table::drop_before(place, &list.id, &record.id)
}

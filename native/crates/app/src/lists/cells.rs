//! How a value looks, and what a press on it does.

use rune::{Color, Cursor, El, TextEdit, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::lists::{self as model, Cell, Column, Kind};

use super::{What, files, item, pick, set_cell, start_edit};
use crate::composer::draft;
use crate::icons::Icon;
use crate::messages::body::{self, Paint};
use crate::state::State;
use crate::theme::{self, hex};
use crate::{times, ui};

/// The colours of a choice.
#[derive(Clone, Copy)]
pub struct Colors {
    /// The label and its fill.
    pub fill: Color,
    pub text: Color,
    /// Behind the items of a group.
    pub lane: Color,
    /// The edge of a card on the lane.
    pub edge: Color,
}

pub const PALETTE: &[(&str, &str)] = &[
    ("gray", "Gray"),
    ("brown", "Horchata"),
    ("orange", "Honeycomb"),
    ("yellow", "Sunflower"),
    ("green", "Grass"),
    ("blue", "Lagoon"),
    ("indigo", "Indigo"),
    ("purple", "Aubergine"),
    ("pink", "Flamingo"),
    ("red", "Tomato"),
    ("cyan", "Jade"),
];

pub fn colors(name: &str) -> Colors {
    let light = theme::is_light();
    let [fill, text, edge] = match (name, light) {
        ("brown", true) => [0xec_de_cc, 0x78_4c_1f, 0xe3_ce_b5],
        ("brown", false) => [0x38_20_0a, 0xba_9b_77, 0x54_32_13],
        ("orange", true) => [0xfd_e3_aa, 0x8e_5b_00, 0xfb_cc_91],
        ("orange", false) => [0x4d_2c_00, 0xe6_bc_6b, 0x7b_3a_00],
        ("yellow", true) => [0xff_f4_b8, 0x6b_50_00, 0xff_ec_81],
        ("yellow", false) => [0x4c_34_00, 0xee_e1_a6, 0x7e_58_00],
        ("green", true) => [0xe5_f5_b8, 0x50_74_0e, 0xc0_ec_aa],
        ("green", false) => [0x21_34_05, 0x9d_be_4b, 0x0f_50_05],
        ("blue", true) => [0xc1_f0_fe, 0x00_71_a4, 0x9e_d6_fa],
        ("blue", false) => [0x00_2f_4b, 0x58_bd_de, 0x0b_43_79],
        ("indigo", true) => [0xdc_e3_fa, 0x28_40_a9, 0xc8_d4_f8],
        ("indigo", false) => [0x0a_16_5a, 0x89_9b_dc, 0x19_29_7f],
        ("purple", true) => [0xf4_da_ff, 0x83_38_8a, 0xf4_da_ff],
        ("purple", false) => [0x43_13_49, 0xcf_a1_de, 0x5f_25_65],
        ("pink", true) => [0xff_d6_e4, 0xc0_13_43, 0xff_c4_d9],
        ("pink", false) => [0x53_02_0f, 0xe6_8b_a7, 0x8e_0b_2a],
        ("red", true) => [0xff_d6_d5, 0x78_1a_09, 0xff_c2_be],
        ("red", false) => [0x5a_10_05, 0xef_c2_c0, 0x82_1d_0b],
        ("cyan", true) => [0xc3_f6_e0, 0x00_7a_5a, 0xa5_ed_ce],
        ("cyan", false) => [0x06_32_25, 0x63_c2_9a, 0x00_55_3d],
        (_, true) => [0xea_ea_ea, 0x45_44_47, 0xd7_d7_da],
        (_, false) => [0x1a_1d_21, 0xb9_ba_bd, 0x32_35_38],
    };
    let known = PALETTE[1..].iter().any(|(known, _)| *known == name);
    Colors {
        fill: hex(fill),
        text: hex(text),
        lane: if known { hex(fill) } else { frame() },
        edge: hex(edge),
    }
}

/// Around a table without groups.
pub fn frame() -> Color {
    if theme::is_light() {
        hex(0xf8_f8_f8)
    } else {
        hex(0x10_12_14)
    }
}

/// The colours of the group with this value.
pub fn group_colors(column: &Column, value: Option<&Cell>) -> Colors {
    let choice = match value {
        Some(Cell::Choices(ids)) => column
            .choices
            .iter()
            .find(|choice| Some(&choice.id) == ids.first()),
        _ => None,
    };
    colors(choice.map_or("gray", |choice| &choice.color))
}

pub fn choice(label: &str, color: &str) -> El {
    let colors = colors(color);
    row()
        .h(26.5)
        .px(8.0)
        .center_y()
        .radius(4.0)
        .max_w_full()
        .fill(colors.fill)
        .child(
            text(label.to_owned())
                .font(theme::BODY)
                .color(colors.text)
                .shrink()
                .truncate(),
        )
}

/// A person's picture and, where the field wants it, the name.
pub fn person(s: &State, user: &Id, named: bool) -> El {
    let picture = {
        let store = s.store();
        ui::avatar(&s.pictures, store.user(user).map(|user| &**user), 20.0)
    };
    if !named {
        return picture.help(s.user_name(user).to_string());
    }
    row()
        .h(26.5)
        .pl(3.0)
        .pr(6.0)
        .gap(5.0)
        .center_y()
        .radius(4.0)
        .max_w_full()
        .fill(theme::link_wash())
        .child(picture)
        .child(
            text(s.user_name(user).to_string())
                .font(theme::BODY)
                .color(theme::link())
                .shrink()
                .truncate(),
        )
}

/// `12/24/2026`, or as the column wants it.
pub fn day(column: &Column, day: &str) -> String {
    let parts: Vec<&str> = day.split('-').collect();
    let [year, month, day] = parts[..] else {
        return day.to_owned();
    };
    let name = || {
        let at = month.parse::<u32>().unwrap_or(1).clamp(1, 12);
        crate::lang::open().month(at)
    };
    match column.date_format.as_str() {
        "DD/MM/YYYY" => format!("{day}/{month}/{year}"),
        "YYYY/MM/DD" => format!("{year}/{month}/{day}"),
        "MMMM DD, YYYY" => format!("{} {day}, {year}", name()),
        "DD MMMM YYYY" => format!("{day} {} {year}", name()),
        "default" => {
            let day = day.trim_start_matches('0');
            format!(
                "{} {day}, {year}",
                name().chars().take(3).collect::<String>()
            )
        }
        _ => format!("{month}/{day}/{year}"),
    }
}

fn number(column: &Column, number: f64) -> String {
    let places = if column.precision == 0 && number.fract() != 0.0 && column.kind == Kind::Number {
        return format!("{number}");
    } else {
        column.precision
    };
    format!("{number:.places$}")
}

/// The words of a value that has no look of its own.
pub fn plain(s: &State, column: &Column, cell: &Cell) -> String {
    match cell {
        Cell::Days(days) => {
            let days: Vec<String> = days.iter().map(|one| day(column, one)).collect();
            days.join(" to ")
        }
        Cell::Time(time) => day(column, &model::date(times::day_of(*time))),
        Cell::Number(value) => number(column, *value),
        cell => {
            let look = model::Look {
                me: "",
                today: "",
                archived: false,
                name: &|id| super::name(s, id),
            };
            model::words(column, cell, &look)
        }
    }
}

/// The icon of a kind of column.
pub fn icon(kind: Kind) -> Icon {
    match kind {
        Kind::Text => Icon::TextBox,
        Kind::Number | Kind::Currency => Icon::Digits,
        Kind::Select => Icon::ChoiceBox,
        Kind::Date => Icon::Calendar,
        Kind::User => Icon::People,
        Kind::CreatedBy | Kind::EditedBy => Icon::Person,
        Kind::Checkbox => Icon::CheckBox,
        Kind::Email => Icon::Mail,
        Kind::Phone => Icon::Phone,
        Kind::Channel => Icon::HashBox,
        Kind::Rating => Icon::Star,
        Kind::Vote => Icon::Up,
        Kind::File => Icon::Files,
        Kind::Link => Icon::Link,
        Kind::Message => Icon::Message,
        Kind::CreatedAt | Kind::EditedAt => Icon::Clock,
        Kind::Reference | Kind::Unknown => Icon::Info,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Table,
    Card,
    Pane,
}

/// Where a value is, for what a press on a part of it does.
pub struct Spot<'a> {
    pub list: &'a Id,
    pub record: &'a str,
    pub column: &'a Column,
    pub place: Place,
    pub wrap: bool,
}

/// The key of a value's place.
pub fn key(record: &str, column: &str, in_pane: bool) -> String {
    let place = if in_pane { "field" } else { "cell" };
    format!("list-{place}-{record}-{column}")
}

/// Draws a value. An empty one shows a faint icon, but not on a card.
pub fn value(s: &State, spot: &Spot<'_>, cell: Option<&Cell>) -> El {
    let column = spot.column;
    let words = |words: String| {
        text(words)
            .font(theme::BODY)
            .color(theme::body())
            .shrink()
            .truncate()
    };
    let many = || row().shrink().flex_wrap().gap(4.0).center_y();
    match (column.kind, cell) {
        (Kind::Rating, cell) => {
            let stars = match cell {
                Some(Cell::Number(stars)) => *stars as u32,
                _ => 0,
            };
            return rating(s, spot, stars);
        }
        (Kind::Vote, cell) => {
            let people = match cell {
                Some(Cell::People(people)) => people.as_slice(),
                _ => &[],
            };
            let mine = people.contains(&s.store().me);
            return row()
                .gap(8.0)
                .center_y()
                .opacity(if mine { 1.0 } else { 0.5 })
                .child(body::emoji(s, &column.emoji, 24.0))
                .child(
                    text(people.len().to_string())
                        .font(theme::HEADER)
                        .color(theme::text()),
                );
        }
        (Kind::Checkbox, cell) => return check(cell == Some(&Cell::Check(true))),
        _ => {}
    }
    if column.kind == Kind::File && files::waits(s, spot) {
        return files::view(s, spot, cell);
    }
    let Some(cell) = cell else {
        return icon(column.kind).el(18.0, theme::faint()).opacity(0.7);
    };
    match cell {
        Cell::Text(content) => {
            let paint = Paint {
                style: theme::BODY,
                color: theme::body(),
                edited: false,
                jumbo: false,
                found: false,
                find: None,
                host: None,
            };
            let bold = Paint {
                style: theme::BODY_BOLD,
                ..paint
            };
            let is_name = column.is_primary && spot.place == Place::Table;
            let paint = if is_name { bold } else { paint };
            if spot.wrap || spot.place != Place::Table {
                col()
                    .w_full()
                    .shrink()
                    .children(body::draw(s, content, paint))
            } else {
                let look = body::plain(s, content);
                let line = look.lines().next().unwrap_or_default().to_owned();
                text(line)
                    .font(paint.style)
                    .color(paint.color)
                    .shrink()
                    .truncate()
            }
        }
        Cell::Choices(ids) => many().children(ids.iter().filter_map(|id| {
            let known = column.choices.iter().find(|choice| choice.id == *id)?;
            Some(choice(&known.label, &known.color))
        })),
        Cell::People(people) => {
            many().children(people.iter().map(|user| person(s, user, column.names)))
        }
        Cell::Channels(channels) => many().children(channels.iter().map(|channel| {
            let opened = channel.clone();
            text(format!("#{}", s.channel_name(channel)))
                .key(format!("list-channel-{channel}"))
                .role("link")
                .font(theme::BODY)
                .color(theme::link())
                .px(4.0)
                .radius(4.0)
                .fill(theme::link_wash())
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&opened, tx))
        })),
        Cell::Days(_) | Cell::Time(_) => {
            let line = row()
                .h(24.0)
                .gap(4.0)
                .center_y()
                .child(Icon::Calendar.el(18.0, theme::muted()))
                .child(
                    words(plain(s, column, cell)).color(if spot.place == Place::Pane {
                        theme::body()
                    } else {
                        theme::muted()
                    }),
                );
            if spot.place == Place::Pane {
                line
            } else {
                line.px(5.0).radius(4.0).fill(theme::surface())
            }
        }
        Cell::Links(links) => many().children(links.iter().map(|(url, name)| {
            let open = url.clone();
            words(name.clone())
                .key(format!("list-link-{url}"))
                .role("link")
                .help(url.clone())
                .color(theme::link())
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&open, tx))
        })),
        Cell::Messages(links) => many().children(links.iter().map(|url| {
            let open = url.clone();
            row()
                .key(format!("list-message-{url}"))
                .role("link")
                .label("Open the message")
                .gap(4.0)
                .center_y()
                .cursor(Cursor::Pointer)
                .child(Icon::Message.el(16.0, theme::link()))
                .child(words("Message".into()).color(theme::link()))
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&open, tx))
        })),
        Cell::Files(_) => files::view(s, spot, Some(cell)),
        Cell::Words(address) if column.kind == Kind::Email => {
            words(address.clone()).color(theme::link())
        }
        Cell::Number(_) | Cell::Words(_) | Cell::Check(_) => words(plain(s, column, cell)),
    }
}

fn check(on: bool) -> El {
    let square = el().size(18.0, 18.0).center().radius(4.0);
    if on {
        square
            .fill(theme::green())
            .child(Icon::Check.el(14.0, theme::on_color()))
    } else {
        square.border(1.0, theme::input_edge())
    }
}

/// The round mark that says whether a task is done.
pub fn done_mark(on: bool) -> El {
    let round = el().size(20.0, 20.0).center().radius(10.0);
    if on {
        round
            .fill(theme::green())
            .child(Icon::Check.el(14.0, theme::on_color()))
    } else {
        round.border(1.5, theme::input_edge())
    }
}

fn rating(s: &State, spot: &Spot<'_>, stars: u32) -> El {
    let shown = if spot.place == Place::Card {
        stars
    } else {
        spot.column.max
    };
    row().h(26.5).center_y().children((1..=shown).map(|star| {
        let mark = if star <= stars {
            body::emoji(s, &spot.column.emoji, 22.0)
        } else {
            el().size(6.0, 6.0).radius(3.0).fill(theme::input_edge())
        };
        let place = el().size(32.0, 26.0).center().child(mark);
        if spot.place == Place::Card {
            return place;
        }
        let (list, record, column) = (
            spot.list.clone(),
            spot.record.to_owned(),
            spot.column.id.clone(),
        );
        let next = if star == stars { star - 1 } else { star };
        place
            .key(format!(
                "{}-{star}",
                key(&record, &column, spot.place == Place::Pane)
            ))
            .role("button")
            .label(format!("{star} of {}", spot.column.max))
            .cursor(Cursor::Pointer)
            .radius(4.0)
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State| {
                let cell = (next > 0).then(|| Cell::Number(f64::from(next)));
                set_cell(s, &list, &record, &column, cell);
            })
    }))
}

// ---- changes ----

/// An empty text field for a value of this kind.
pub fn blank(kind: Kind) -> TextEdit {
    if kind == Kind::Text {
        draft::blank()
    } else {
        TextEdit::default()
    }
}

/// The text field for a value.
pub fn write(s: &State, kind: Kind, cell: Option<&Cell>) -> TextEdit {
    match cell {
        Some(Cell::Text(content)) => draft::fill(s, content),
        None => blank(kind),
        Some(Cell::Number(number)) => TextEdit::new(number.to_string()),
        Some(Cell::Words(words)) => TextEdit::new(words.clone()),
        Some(Cell::Links(links)) => {
            let urls: Vec<&str> = links.iter().map(|(url, _)| url.as_str()).collect();
            TextEdit::new(urls.join(" "))
        }
        Some(_) => TextEdit::default(),
    }
}

/// The value that a text field holds. `None` is for words that the column cannot hold.
pub fn read(column: &Column, edit: &TextEdit) -> Option<Option<Cell>> {
    let words = edit.text.trim();
    let cell = match column.kind {
        Kind::Text => Cell::Text(draft::read(edit)),
        _ if words.is_empty() => return Some(None),
        Kind::Number | Kind::Currency => {
            let digits: String = words
                .chars()
                .filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-'))
                .collect();
            Cell::Number(digits.parse().ok()?)
        }
        Kind::Email | Kind::Phone => Cell::Words(words.to_owned()),
        Kind::Link => {
            let links = words.split_whitespace().map(|url| {
                let url = if url.contains("://") {
                    url.to_owned()
                } else {
                    format!("https://{url}")
                };
                (url.clone(), url)
            });
            Cell::Links(links.collect())
        }
        _ => return None,
    };
    Some(Some(cell))
}

/// Whether the value has a text field.
pub fn is_text(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Text | Kind::Number | Kind::Currency | Kind::Email | Kind::Phone | Kind::Link
    )
}

/// Starts to change a value: the text opens, a menu opens, or a check mark turns.
pub fn change(s: &mut State, id: &Id, record: &str, column: &str, in_pane: bool, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let (Some(column), Some(known)) = (open.list.column(column), open.list.record(record)) else {
        return;
    };
    let (column, cell) = (column.clone(), known.cell(column));
    if !open.can_edit() || column.kind.is_fixed() {
        return;
    }
    let anchor = key(record, &column.id, in_pane);
    let (list, row, name) = (id.clone(), record.to_owned(), column.id.clone());
    match column.kind {
        kind if is_text(kind) => {
            let what = What::Cell {
                record: row,
                column: name,
            };
            start_edit(s, id, what, in_pane, tx);
        }
        Kind::Select | Kind::User | Kind::Channel => {
            let chosen = match cell {
                Some(Cell::Choices(ids)) => ids,
                Some(Cell::People(ids) | Cell::Channels(ids)) => {
                    ids.iter().map(ToString::to_string).collect()
                }
                _ => Vec::new(),
            };
            let kind = column.kind;
            let then = move |s: &mut State, chosen: Vec<String>, _: &mut Tx| {
                let ids = || chosen.iter().map(|id| Id::new(id)).collect();
                let cell = match kind {
                    Kind::User => Cell::People(ids()),
                    Kind::Channel => Cell::Channels(ids()),
                    _ => Cell::Choices(chosen.clone()),
                };
                set_cell(s, &list, &row, &name, Some(cell));
            };
            let what = (&*column.id, column.kind, column.many);
            pick::open(s, id, what, anchor, chosen, std::rc::Rc::new(then), tx);
        }
        Kind::Date => {
            let days: Vec<i64> = match cell {
                Some(Cell::Days(days)) => {
                    days.iter().filter_map(|day| model::number(day)).collect()
                }
                Some(Cell::Time(time)) => vec![times::day_of(time)],
                _ => Vec::new(),
            };
            let then = move |s: &mut State, days: Vec<i64>, _: &mut Tx| {
                let cell = Cell::Days(days.into_iter().map(model::date).collect());
                set_cell(s, &list, &row, &name, Some(cell));
            };
            let then = std::rc::Rc::new(then);
            times::days(s, &anchor, &days, column.range, then, tx);
        }
        Kind::Checkbox => {
            let on = cell == Some(Cell::Check(true));
            set_cell(s, id, record, &name, Some(Cell::Check(!on)));
        }
        Kind::Vote => {
            let me = s.store().me.clone();
            let mut people = match cell {
                Some(Cell::People(people)) => people,
                _ => Vec::new(),
            };
            match people.iter().position(|user| *user == me) {
                Some(at) => {
                    people.remove(at);
                }
                None => people.push(me),
            }
            set_cell(s, id, record, &name, Some(Cell::People(people)));
        }
        Kind::File => files::menu(s, id, record, &name, &anchor, tx),
        Kind::Message if !in_pane => item::open(s, id, record, tx),
        _ => {}
    }
}

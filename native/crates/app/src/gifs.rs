//! The search for GIFs that Slack offers, with the most used ones before the first word.

use std::borrow::Cow;
use std::rc::Rc;

use rune::{
    Align, Cursor, El, ScrollSpec, SurfaceFit, TextEdit, Tx, col, el, row, text, text_input,
};
use serde_json::Value;
use taut_slack::Id;

use crate::messages::body;
use crate::state::State;
use crate::{theme, ui};

/// How long the user must stop to write before a search starts, in seconds, and how many GIFs it
/// asks for. Slack's client uses the same values.
const PAUSE: f64 = 0.36;
const LIMIT: &str = "50";
const COLUMNS: usize = 3;
const WIDE: f32 = 104.0;
const HIGH: f32 = 100.0;
const GAP: f32 = 12.0;

pub struct Gif {
    pub url: String,
    pub name: String,
    pub size: [u64; 2],
    pub bytes: u64,
}

/// What happens with the GIF that the user picks.
pub type Pick = fn(&mut State, &Gif, &mut Tx);

#[derive(Default)]
pub struct Ui {
    /// The workspace that is asked, which need not be the open one.
    team: Id,
    find: TextEdit,
    /// The words of the list that shows or loads.
    asked: String,
    /// None while the list loads.
    found: Option<Rc<[Gif]>>,
    popular: Option<Rc<[Gif]>>,
    broken: bool,
    /// When the search for the words in the field starts.
    due: Option<f64>,
    /// Counts the changes of the list.
    version: u64,
    pick: Option<Pick>,
}

/// Whether the workspace permits GIFs.
pub fn are_on(s: &State) -> bool {
    s.store().team.gifs
}

/// Gets the list ready. `pick` hears what the user picks.
pub fn open(s: &mut State, pick: Pick, tx: &mut Tx) {
    let team = s.store().team.id.clone();
    s.gifs = Ui {
        team,
        popular: s.gifs.popular.take(),
        version: s.gifs.version + 1,
        pick: Some(pick),
        ..Ui::default()
    };
    search(s);
    tx.focus_when_shown("gif-search", false);
}

pub fn tick(s: &mut State, now: f64) {
    if s.gifs.due.is_some_and(|due| due <= now) {
        s.gifs.due = None;
        if s.gifs.find.text.trim() != s.gifs.asked {
            search(s);
        }
    }
}

/// Shows the GIFs for these words.
pub fn find(s: &mut State, words: &str) {
    s.gifs.find = TextEdit::default();
    s.gifs.find.insert(words);
    search(s);
}

/// Asks for the words in the field, or for the popular GIFs without words.
fn search(s: &mut State) {
    let words = s.gifs.find.text.trim().to_owned();
    s.gifs.asked.clone_from(&words);
    s.gifs.broken = false;
    if words.is_empty() && s.gifs.popular.is_some() {
        show(s, s.gifs.popular.clone());
        return;
    }
    let mut params = vec![("limit", LIMIT.to_owned())];
    let method = if words.is_empty() {
        "gif.featured"
    } else {
        params.push(("query", words.clone()));
        "gif.search"
    };
    let team = s.gifs.team.clone();
    let answered = move |s: &mut State, answer: Result<Value, String>, tx: &mut Tx| {
        let found = answer.map(|answer| read(&answer));
        if words.is_empty() {
            s.gifs.popular = found.as_ref().ok().cloned();
        }
        // The user can have written more since.
        if s.gifs.asked == words {
            s.gifs.broken = found.is_err();
            show(s, found.ok());
            tx.scroll_to_instant("gif-list", 0.0, 0.0);
        }
    };
    s.at(&team, |s| s.ask(method, params, answered));
}

fn show(s: &mut State, gifs: Option<Rc<[Gif]>>) {
    s.gifs.found = gifs;
    s.gifs.version += 1;
}

fn read(answer: &Value) -> Rc<[Gif]> {
    let gifs = answer["gifs"].as_array().into_iter().flatten();
    gifs.filter_map(|gif| {
        let film = &gif["media_formats"]["tinygif"];
        let number = |value: &Value| value.as_u64().unwrap_or_default();
        Some(Gif {
            url: film["url"].as_str()?.to_owned(),
            size: [number(&film["dims"][0]), number(&film["dims"][1])],
            bytes: number(&film["size"]),
            name: gif["content_description"].as_str().unwrap_or("GIF").into(),
        })
    })
    .collect()
}

/// The addresses of the GIFs that show.
#[cfg(test)]
pub fn urls(s: &State) -> Vec<String> {
    let gifs = s.gifs.found.iter().flat_map(|gifs| gifs.iter());
    gifs.map(|gif| gif.url.clone()).collect()
}

/// The field and the GIFs under it.
pub fn view(s: &State) -> [El; 2] {
    let ui = &s.gifs;
    let field = el().w_full().px(12.0).pt(12.0).pb(12.0).child(
        text_input(&ui.find, theme::BODY)
            .key("gif-search")
            .label("Search all GIFs on Giphy")
            .placeholder("Search all GIFs on Giphy", theme::faint())
            .single_line()
            .color(theme::text())
            .w_full()
            .h(36.0)
            .px(12.0)
            .align_y(Align::Center)
            .radius(8.0)
            .fill(theme::bg())
            .border(1.0, theme::input_edge())
            .focus_ring(2.0, 0.0, theme::link())
            .focus_ring_always()
            .on_edit_opt(|s: &mut State| Some(&mut s.gifs.find))
            .on_input_change(|s: &mut State, tx: &mut Tx| {
                let empty = s.gifs.find.text.trim().is_empty();
                let due = tx.clock() + if empty { 0.0 } else { PAUSE };
                s.gifs.due = Some(due);
                tx.wake_at(due);
            }),
    );
    let words = |title: &str, detail: &str| {
        col()
            .key("gif-none")
            .role("status")
            .w_full()
            .grow(1.0)
            .center()
            .gap(16.0)
            .child(body::emoji(s, "face_with_monocle", 32.0))
            .child(
                col()
                    .items_center()
                    .child(text(title).font(theme::BODY_BOLD).color(theme::text()))
                    .child(text(detail).font(theme::BODY).color(theme::text())),
            )
    };
    let place = match &ui.found {
        Some(gifs) if gifs.is_empty() => words(
            "No GIFs to show",
            "You’ve stumped the GIF search. Impressive.",
        )
        .child(
            ui::small_button("gif-clear", "Clear Search", ui::Look::Plain).on_press(
                |s: &mut State, tx: &mut Tx| {
                    s.gifs.find = TextEdit::default();
                    search(s);
                    tx.focus("gif-search", false);
                },
            ),
        ),
        None if ui.broken => words(
            "GIFs will be right back",
            "GIFs are unavailable at the moment. Check back a little later.",
        ),
        found => {
            let count = found.as_ref().map_or(3 * COLUMNS, |gifs| gifs.len());
            let rows = col()
                .key("gif-rows")
                .growth(Default::default())
                .w_full()
                .virtual_rows(
                    count.div_ceil(COLUMNS),
                    HIGH + GAP,
                    |_: &State, at| Cow::Owned(format!("gif-line-{at}")),
                    line,
                )
                .virtual_rows_version(ui.version);
            col()
                .key("gif-list")
                .role("grid")
                .label("GIFs")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(rows)
        }
    };
    [field, place]
}

fn line(s: &State, at: usize) -> El {
    let cells = at * COLUMNS..(at + 1) * COLUMNS;
    row()
        .w_full()
        .h(HIGH + GAP)
        .px(12.0)
        .gap(GAP)
        .children(cells.map(|at| cell(s, at)))
}

fn cell(s: &State, at: usize) -> El {
    let cell = el().size(WIDE, HIGH).radius(8.0).clip_rounded(8.0);
    let ui = &s.gifs;
    let Some(gifs) = &ui.found else {
        return cell.fill(theme::raised()).border(1.0, theme::border());
    };
    let Some(gif) = gifs.get(at) else {
        return cell;
    };
    let cell = cell
        .key(format!("gif-{at}"))
        .role("gridcell")
        .label(gif.name.clone())
        .cursor(Cursor::Pointer)
        .hover_brightness(0.7)
        .fill(theme::raised())
        .border(1.0, theme::border())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let gifs = s.gifs.found.clone();
            if let (Some(gif), Some(pick)) =
                (gifs.as_ref().and_then(|gifs| gifs.get(at)), s.gifs.pick)
            {
                pick(s, gif, tx);
            }
        });
    match s.pictures.get(&gif.url) {
        Some(picture) => cell.pixels_fit(picture.pixels(), SurfaceFit::Fill),
        None => cell,
    }
}

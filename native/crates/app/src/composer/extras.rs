//! What goes with a message besides its text and new files: canvases, lists and GIFs.

use rune::{Align, Cursor, El, Side, SurfaceFit, Tx, col, el, row, text};
use serde_json::json;
use taut_slack::Id;
use taut_slack::model::{Extras, File};
use taut_slack::store;

use super::{Spot, sync, upload};
use crate::documents::{self, Level, share};
use crate::gifs::{self, Gif};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{emoji_picker, files, messages, theme, ui};

/// Opens the picker with its GIFs in front, over the button with this key.
pub fn open_gifs(s: &mut State, anchor: String, tx: &mut Tx) {
    emoji_picker::open(s, emoji_picker::Target::Composer, anchor, tx);
    emoji_picker::show_gifs(s, true, tx);
}

/// What the plus menu offers besides files of this computer.
pub fn rows(s: &State, spot: &Spot, anchor: &str) -> Vec<Row> {
    let pick = |label: &str, icon: Icon, lists: bool| {
        let spot = spot.clone();
        Row::from(Item::new(label, icon, move |s, tx| {
            documents::existing::attach(s, &spot, lists, tx);
        }))
    };
    let mut rows = vec![
        pick("Canvas", Icon::Canvas, false),
        pick("List", Icon::CheckList, true),
    ];
    if gifs::are_on(s) {
        let anchor = anchor.to_owned();
        let open = move |s: &mut State, tx: &mut Tx| open_gifs(s, anchor.clone(), tx);
        rows.push(Item::new("GIF", Icon::Gif, open).into());
    }
    rows
}

/// Adds a canvas or a list to the message.
pub fn add_file(s: &mut State, spot: &Spot, file: File, level: Level, tx: &mut Tx) {
    let id = file.id.clone();
    let files = &mut s.composer.draft_mut(spot).extras.files;
    if !files.iter().any(|(known, _)| *known == id) {
        files.push((id.clone(), level.name().to_owned()));
    }
    s.composer.known.insert(id, file);
    changed(s, spot, tx);
}

/// Adds a GIF to the message box that had the caret last.
pub fn add_gif(s: &mut State, gif: &Gif, tx: &mut Tx) {
    let Some(spot) = super::current(s) else {
        return;
    };
    let [width, height] = gif.size;
    let picture = json!({
        "type": "image", "block_id": store::client_msg_id(), "image_url": gif.url,
        "alt_text": gif.name, "image_width": width, "image_height": height,
        "image_bytes": gif.bytes, "is_animated": true, "fallback": gif.name,
        "title": {"type": "plain_text", "text": "GIF", "emoji": true},
    });
    crate::overlay::close(s, tx);
    let extras = &mut s.composer.draft_mut(&spot).extras;
    extras.attachments.push(json!({"blocks": [picture]}));
    changed(s, &spot, tx);
}

fn changed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    sync::touch(s, spot, tx);
    tx.focus(super::key(spot), false);
}

/// Asks what the files are that a draft from Slack has.
pub fn learn(s: &mut State, extras: &Extras) {
    for (id, _) in &extras.files {
        if s.composer.known.contains_key(id) {
            continue;
        }
        let id = id.clone();
        let params = vec![("file", id.to_string())];
        s.ask("files.info", params, move |s, answer, _| {
            let file = answer.ok().and_then(|mut answer| {
                documents::learn(s, &answer["file"]);
                serde_json::from_value(answer["file"].take()).ok()
            });
            if let Some(file) = file {
                s.composer.known.insert(id, file);
            }
        });
    }
}

/// What a message without words holds, in words.
pub fn summary(extras: &Extras) -> String {
    let files = extras.files.len();
    match (files, extras.attachments.len()) {
        (0, 0) => String::new(),
        (0, 1) => "GIF".to_owned(),
        (0, gifs) => format!("{gifs} GIFs"),
        (files, _) => ui::count(files, "file"),
    }
}

/// The cards in the message box, with a cross on each.
pub fn view(s: &State, spot: &Spot, extras: &Extras) -> Vec<El> {
    let files = extras.files.iter().map(|(id, level)| {
        let gone = (spot.clone(), id.clone());
        let name = s.composer.known.get(id).map_or("File", |file| file.label());
        let card = file_card(s, spot, id, level, name);
        upload::frame(format!("extra-{id}"), name, card, move |s, tx| {
            let extras = &mut s.composer.draft_mut(&gone.0).extras;
            extras.files.retain(|(id, _)| *id != gone.1);
            changed(s, &gone.0, tx);
        })
    });
    let gifs = extras.attachments.iter().enumerate().map(|(at, gif)| {
        let picture = &gif["blocks"][0];
        let name = picture["alt_text"].as_str().unwrap_or("GIF");
        let tile = el()
            .size(62.0, 62.0)
            .clip_rounded(12.0)
            .fill(theme::raised())
            .border(1.0, theme::border());
        let address = picture["image_url"].as_str().unwrap_or_default();
        let tile = match s.pictures.get(address) {
            Some(film) => tile.pixels_fit(film.pixels(), SurfaceFit::Fill),
            None => tile,
        };
        let spot = spot.clone();
        upload::frame(format!("gif-{at}"), name, tile, move |s, tx| {
            let extras = &mut s.composer.draft_mut(&spot).extras;
            if at < extras.attachments.len() {
                extras.attachments.remove(at);
            }
            changed(s, &spot, tx);
        })
    });
    files.chain(gifs).collect()
}

fn file_card(s: &State, spot: &Spot, id: &Id, level: &str, name: &str) -> El {
    let file = s.composer.known.get(id);
    let tile = file.map_or_else(|| el().size(36.0, 36.0), messages::files::tile);
    let given = Level::parse(level).filter(|_| {
        let shared = |file: &File| files::is_canvas(file) || files::is_list(file);
        file.is_none_or(shared)
    });
    let under = match given {
        Some(level) => {
            let anchor = format!("extra-level-{id}");
            let (spot, id, at) = (spot.clone(), id.clone(), anchor.clone());
            row()
                .key(anchor.clone())
                .role("button")
                .label(format!("Access Level: {}", level.label()))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .gap(4.0)
                .center_y()
                .child(text(level.label()).font(theme::LABEL).color(theme::link()))
                .child(Icon::Down.el(11.0, theme::link()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    choose_level(s, &spot, &id, level, at.clone(), tx);
                })
        }
        None => {
            let kind = file.map_or("", |file| file.filetype.as_str());
            row().child(
                text(upload::kind(kind))
                    .font(theme::LABEL)
                    .color(theme::muted()),
            )
        }
    };
    row()
        .w(234.0)
        .h(62.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(tile)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(name.to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .shrink()
                        .truncate(),
                )
                .child(under),
        )
}

fn choose_level(s: &mut State, spot: &Spot, id: &Id, now: Level, anchor: String, tx: &mut Tx) {
    let most = share::most(documents::about(s, id));
    // A message can only give these two.
    let given = [Level::Write, Level::Read].into_iter();
    let rows = given.filter(|level| *level <= most).map(|level| {
        let (spot, id) = (spot.clone(), id.clone());
        let set = move |s: &mut State, tx: &mut Tx| {
            let files = &mut s.composer.draft_mut(&spot).extras.files;
            if let Some(file) = files.iter_mut().find(|(known, _)| *known == id) {
                level.name().clone_into(&mut file.1);
            }
            changed(s, &spot, tx);
        };
        Item::plain(level.label(), set).checked(level == now).into()
    });
    menus::show(s, rows.collect(), [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 190.0);
}

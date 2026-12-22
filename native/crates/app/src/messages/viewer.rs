//! Shows a picture over the whole window.

use rune::{
    Cursor, Drag, El, Key, KeyEvent, Phase, SurfaceFit, Tx, WheelEvent, col, el, row, text,
};
use taut_slack::{Id, Ts, body};

use super::{files, look, when};
use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::State;
use crate::{theme, ui};

const MAX_ZOOM: f32 = 8.0;

#[derive(Default)]
pub struct Ui {
    shots: Vec<Shot>,
    at: usize,
    /// 1 fits the window.
    zoom: f32,
    pan: [f32; 2],
    /// Where a drag began.
    held: [f32; 2],
}

/// One picture that the viewer can show.
#[derive(Clone)]
struct Shot {
    id: Id,
    url: String,
    /// The picture in the message, which shows while the full one loads.
    small: String,
    name: String,
    by: String,
    detail: String,
}

/// Opens an image of a message together with the other images there.
pub fn open(s: &mut State, channel: &Id, ts: Ts, file: &Id, tx: &mut Tx) {
    let Some(message) = s.store().message(channel, ts).cloned() else {
        return;
    };
    let look = look::get(s, channel, &message);
    let time = when::short(ts.secs(), s.messages.hours_24.get());
    let place = s.channel_name(channel);
    let dm = s.store().channel(channel).is_some_and(|c| c.is_dm());
    let mark = if dm { "" } else { "#" };
    let quoted = message.attachments.iter().flat_map(|quote| &quote.files);
    let shots: Vec<Shot> = message
        .files
        .iter()
        .chain(quoted)
        .filter(|file| file.is_image())
        .map(|file| Shot {
            id: file.id.clone(),
            url: file.url_private.clone(),
            small: file.picture_url().to_owned(),
            name: file.name.clone(),
            by: look.name.to_string(),
            detail: format!("{time} in {mark}{place}"),
        })
        .collect();
    let at = shots.iter().position(|shot| shot.id == *file).unwrap_or(0);
    start(s, shots, at, tx);
}

/// Opens a picture that is not a file, such as one in a link preview.
pub fn open_picture(s: &mut State, picture: &body::Picture, tx: &mut Tx) {
    let name = picture.url.split(['?', '#']).next().unwrap_or("");
    let name = name.rsplit('/').next().unwrap_or("picture").to_owned();
    let shot = Shot {
        id: Id::default(),
        url: picture.url.clone(),
        small: picture.url.clone(),
        by: if picture.alt.is_empty() {
            name.clone()
        } else {
            picture.alt.clone()
        },
        detail: String::new(),
        name,
    };
    start(s, vec![shot], 0, tx);
}

fn start(s: &mut State, shots: Vec<Shot>, at: usize, tx: &mut Tx) {
    if shots.is_empty() {
        return;
    }
    s.messages.viewer = Ui {
        shots,
        at,
        zoom: 1.0,
        ..Ui::default()
    };
    s.overlay = Some(Overlay::Viewer);
    tx.focus("viewer", false);
}

impl Ui {
    fn turn(&mut self, step: isize) {
        let count = self.shots.len() as isize;
        if count > 0 {
            self.at = (self.at as isize + step).rem_euclid(count) as usize;
            self.zoom = 1.0;
            self.pan = [0.0; 2];
        }
    }

    /// Zooms and keeps the point at `from` (from the middle of the picture) where it is.
    fn zoom_by(&mut self, factor: f32, from: [f32; 2]) {
        let zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        let change = zoom / self.zoom;
        for (pan, from) in self.pan.iter_mut().zip(from) {
            *pan = from - (from - *pan) * change;
        }
        self.zoom = zoom;
        if zoom == 1.0 {
            self.pan = [0.0; 2];
        }
    }
}

fn on_key(s: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    let ui = &mut s.messages.viewer;
    match &event.key {
        Key::Left => ui.turn(-1),
        Key::Right => ui.turn(1),
        Key::Escape => s.overlay = None,
        Key::Text(text) => match text.as_str() {
            "+" | "=" => ui.zoom_by(1.5, [0.0; 2]),
            "-" => ui.zoom_by(1.0 / 1.5, [0.0; 2]),
            "0" => ui.zoom_by(0.0, [0.0; 2]),
            "s" => save(s),
            _ => return false,
        },
        _ => return false,
    }
    true
}

fn save(s: &mut State) {
    let ui = &s.messages.viewer;
    if let Some(shot) = ui.shots.get(ui.at).cloned() {
        files::save(s, &shot.url, &shot.name, false);
    }
}

pub fn view(s: &State) -> El {
    let ui = &s.messages.viewer;
    let Some(shot) = ui.shots.get(ui.at) else {
        return el();
    };
    let button = |key: &'static str, label: &str, icon: Icon| {
        ui::icon_button(key, label, icon).size(36.0, 36.0)
    };
    let url = shot.url.clone();
    let header = row()
        .w_full()
        .h(64.0)
        .px(20.0)
        .gap(8.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(shot.by.clone())
                        .font(theme::NAME)
                        .color(theme::text())
                        .w_full()
                        .truncate(),
                )
                .child(
                    text(shot.detail.clone())
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .w_full()
                        .truncate(),
                ),
        )
        .child(button("viewer-save", "Download", Icon::Download).on_press(|s: &mut State| save(s)))
        .child(
            button("viewer-browser", "Open in browser", Icon::External)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
        )
        .child(
            button("viewer-close", "Close", Icon::Close).on_press(|s: &mut State| s.overlay = None),
        );

    let full = s.pictures.get_full(&shot.url);
    let ready = full
        .as_ref()
        .is_some_and(|picture| picture.size().is_some());
    let shown = if ready {
        full
    } else {
        s.pictures.get(&shot.small)
    };
    let mut picture = el().w_full().h_full().role("img").label(shot.name.clone());
    if let Some(shown) = shown {
        // A small picture keeps its size, and a large one fits the window.
        let size = shown.size().unwrap_or([4096, 4096]);
        picture = picture
            .max_w(size[0] as f32)
            .max_h(size[1] as f32)
            .pixels_fit(shown.pixels(), SurfaceFit::Fit);
    }
    let zoomed = ui.zoom > 1.0;
    let stage = el()
        .key("stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .center()
        .clip_soft(0.0)
        .px(64.0)
        .cursor(if zoomed {
            Cursor::Grab
        } else {
            Cursor::Default
        })
        .child(picture.offset(ui.pan[0], ui.pan[1]).scale(ui.zoom))
        .on_wheel(|s: &mut State, wheel: WheelEvent, _| {
            let ui = &mut s.messages.viewer;
            ui.zoom_by((wheel.dy / 240.0).exp(), [0.0; 2]);
            true
        })
        .on_drag(|s: &mut State, drag: &mut Drag, _| {
            let ui = &mut s.messages.viewer;
            if drag.phase == Phase::Down {
                ui.held = ui.pan;
            } else if ui.zoom > 1.0 {
                ui.pan = [ui.held[0] + drag.dx, ui.held[1] + drag.dy];
            } else if drag.phase == Phase::Up && drag.dx.abs().max(drag.dy.abs()) < 4.0 {
                // A click beside or on the picture closes it, as a click on a dialog's edge does.
                s.overlay = None;
            }
        });

    let mut footer = row().w_full().h(64.0).gap(4.0).center();
    footer = footer
        .child(
            button("zoom-out", "Zoom out", Icon::Minus)
                .on_press(|s: &mut State| s.messages.viewer.zoom_by(1.0 / 1.5, [0.0; 2])),
        )
        .child(
            text(format!("{:.0} %", ui.zoom * 100.0))
                .font(theme::LABEL)
                .color(theme::muted())
                .w(56.0)
                .align(rune::Align::Center),
        )
        .child(
            button("zoom-in", "Zoom in", Icon::Plus)
                .on_press(|s: &mut State| s.messages.viewer.zoom_by(1.5, [0.0; 2])),
        );
    if ui.shots.len() > 1 {
        footer = footer.child(el().w(24.0));
        for (at, other) in ui.shots.iter().enumerate() {
            let mut thumb = files::square(s, &other.small, 40.0, 6.0)
                .key(format!("shot-{at}"))
                .role("button")
                .label(other.name.clone())
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| {
                    let ui = &mut s.messages.viewer;
                    ui.turn(at as isize - ui.at as isize);
                });
            if at != ui.at {
                thumb = thumb.opacity(0.5);
            }
            footer = footer.child(thumb);
        }
    }

    let mut out = col()
        .key("viewer")
        .role("dialog")
        .label(format!("Picture {}", shot.name))
        .focusable(true)
        .no_focus_ring()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::VIEWER)
        .on_key(on_key)
        .child(header)
        .child(stage)
        .child(footer);
    if ui.shots.len() > 1 {
        out = out
            .child(side("previous", "Previous", Icon::Left, true))
            .child(side("next", "Next", Icon::Right, false));
    }
    out
}

/// The button at one side that shows the picture before or after.
fn side(key: &'static str, label: &str, icon: Icon, left: bool) -> El {
    let (start, end) = if left {
        (Some(12.0), None)
    } else {
        (None, Some(12.0))
    };
    col()
        .pin(start, Some(64.0), end, Some(64.0))
        .center()
        .child(
            ui::icon_button(key, label, icon)
                .size(40.0, 40.0)
                .radius(20.0)
                .fill(theme::raised())
                .on_press(move |s: &mut State| {
                    s.messages.viewer.turn(if left { -1 } else { 1 });
                }),
        )
}

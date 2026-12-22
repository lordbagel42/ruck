//! The picture of a workflow: the user chooses a file and the square of it that people see.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use rune::{Cursor, Drag, El, FileDialogOptions, Phase, SurfaceFit, Tx, col, el, row, text};
use taut_slack::engine::Source;

use super::{Frame, Window, cancel, change, frame, main_button, show};
use crate::composer::upload;
use crate::images::Picture;
use crate::messages::body;
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The place for the picture, and the space around it.
const STAGE: f32 = 464.0;
const EDGE: f32 = 30.0;
const HANDLE: f32 = 10.0;
/// Slack takes nothing smaller or larger, in pixels, and nothing over 2 MB.
const SMALLEST: u32 = 128;
const LARGEST: u32 = 2000;
const BYTES: u64 = 2 << 20;

/// What a drag moves: the whole square, or one corner of it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Grab {
    Square,
    /// Whether the corner is right, and whether it is low.
    Corner(bool, bool),
}

/// A square in a picture, in its pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Square {
    x: f32,
    y: f32,
    side: f32,
}

impl Square {
    /// The largest square, a bit smaller than the picture, in its middle.
    fn first([w, h]: [f32; 2]) -> Self {
        let side = (w.min(h) * 0.95).max((SMALLEST as f32).min(w.min(h)));
        Self {
            x: (w - side) / 2.0,
            y: (h - side) / 2.0,
            side,
        }
    }

    fn dragged(self, grab: Grab, [dx, dy]: [f32; 2], [w, h]: [f32; 2]) -> Self {
        let Self { x, y, side } = self;
        match grab {
            Grab::Square => Self {
                x: (x + dx).clamp(0.0, w - side),
                y: (y + dy).clamp(0.0, h - side),
                side,
            },
            Grab::Corner(right, low) => {
                // The opposite corner stays where it is.
                let grown = [if right { dx } else { -dx }, if low { dy } else { -dy }];
                let room = [
                    if right { w - x } else { x + side },
                    if low { h - y } else { y + side },
                ];
                let most = room[0].min(room[1]);
                let least = (SMALLEST as f32).min(most);
                let new = (side + grown[0].max(grown[1])).clamp(least, most);
                Self {
                    x: if right { x } else { x + side - new },
                    y: if low { y } else { y + side - new },
                    side: new,
                }
            }
        }
    }
}

#[derive(Default)]
pub struct Ui {
    /// The window that asked for a picture.
    back: Option<Window>,
    file: PathBuf,
    /// The number of the picture among the ones that are not in Slack.
    key: u64,
    /// Slack's name for the picture. It is empty while the picture is on its way.
    id: String,
    error: Option<&'static str>,
    square: Option<Square>,
    grab: Option<(Grab, Square)>,
}

/// Why Slack does not take this file, from its name and its size.
fn wrong(path: &Path, bytes: u64) -> Option<&'static str> {
    let kind = path
        .extension()
        .map(|it| it.to_string_lossy().to_lowercase());
    if !["gif", "jpg", "jpeg", "png"].contains(&&*kind.unwrap_or_default()) {
        Some("Profile photos must be GIFs, JPGs or PNGs.")
    } else if bytes > BYTES {
        Some("That’s a very nice photo, but it’s a bit too big. Try one that’s smaller than 2 MB.")
    } else {
        None
    }
}

fn wrong_size([w, h]: [u32; 2]) -> Option<&'static str> {
    if w.min(h) < SMALLEST {
        Some(
            "That’s a very nice photo, but it’s a bit too small. Try one that’s larger than 128x128.",
        )
    } else if w.max(h) > LARGEST {
        Some(
            "That’s a very nice photo, but it’s a bit too big. Try one that’s smaller than 2000x2000.",
        )
    } else {
        None
    }
}

/// Asks for a file. `back` is the window that shows the picture then.
fn choose(back: Window, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a photo".into(),
        filters: vec![(
            "Pictures".into(),
            ["png", "jpg", "jpeg", "gif"].map(str::to_owned).to_vec(),
        )],
        ..FileDialogOptions::default()
    };
    tx.open_files(options, move |s: &mut State, answer, tx| match answer {
        Ok(paths) => {
            if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                send(s, back, path, tx);
            }
        }
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn send(s: &mut State, back: Window, path: PathBuf, tx: &mut Tx) {
    let bytes = std::fs::metadata(&path).map_or(0, |about| about.len());
    let key = upload::made(s, String::new(), Source::Path(path.clone())).id;
    let error = wrong(&path, bytes);
    s.builder.icon = Ui {
        back: Some(back),
        file: path.clone(),
        key,
        error,
        ..Ui::default()
    };
    show(s, Window::Icon, tx);
    if error.is_some() {
        return;
    }
    let name = path.file_name().unwrap_or(path.as_os_str());
    let file = (
        "image",
        name.to_string_lossy().into_owned(),
        Source::Path(path),
    );
    s.ask_with_file("avatars.upload", Vec::new(), file, move |s, result, _| {
        let ui = &mut s.builder.icon;
        if ui.key != key {
            return;
        }
        match result
            .ok()
            .and_then(|found| found["id"].as_str().map(str::to_owned))
        {
            Some(id) => ui.id = id,
            None => ui.error = Some(ODD),
        }
    });
}

const ODD: &str = "Sorry! Something went wrong. Please try again.";

fn picture(s: &State) -> Option<Picture> {
    let ui = &s.builder.icon;
    s.pictures.local(ui.key, &Source::Path(ui.file.clone()))
}

fn size(s: &State) -> Option<[u32; 2]> {
    picture(s)?.size()
}

fn pixels(s: &State) -> Option<El> {
    Some(el().pixels_fit(picture(s)?.pixels(), SurfaceFit::Fill))
}

fn go_back(s: &mut State, tx: &mut Tx) {
    if let Some(back) = s.builder.icon.back {
        show(s, back, tx);
    }
}

fn save(s: &mut State, _: &mut Tx) {
    let ui = &s.builder.icon;
    let Some(square) = ui
        .square
        .or_else(|| size(s).map(|size| Square::first(size.map(|it| it as f32))))
    else {
        return;
    };
    let whole = [square.x, square.y, square.side].map(|it| (it.round() as i64).to_string());
    let params = vec![("avatar", ui.id.clone()), ("cropbox", whole.join(","))];
    let key = ui.key;
    s.builder.busy = true;
    s.builder.error = None;
    s.ask("avatars.crop", params, move |s, result, _| {
        s.builder.busy = false;
        if s.builder.icon.key != key {
            return;
        }
        match result
            .ok()
            .and_then(|found| found["url"].as_str().map(str::to_owned))
        {
            Some(url) => change(
                s,
                "functions.workflows.update",
                vec![("icon_url", url)],
                ODD,
                go_back,
            ),
            None => s.builder.error = Some(ODD.to_owned()),
        }
    });
}

/// The small button under the picture of the workflow.
pub fn button(back: Window) -> El {
    ui::small_button("icon-upload", "Upload", Look::Plain)
        .radius(4.0)
        .on_press(move |_: &mut State, tx: &mut Tx| choose(back, tx))
}

fn on_drag(size: [f32; 2], scale: f32) -> impl Fn(&mut State, &mut Drag, &mut Tx) + 'static {
    move |s, drag, tx| {
        tx.instant();
        let ui = &mut s.builder.icon;
        let square = ui.square.unwrap_or_else(|| Square::first(size));
        if drag.phase == Phase::Down {
            let at = [drag.x / scale, drag.y / scale];
            let near = |a: f32, b: f32| (a - b).abs() < 14.0 / scale;
            let sides = [(false, square.x), (true, square.x + square.side)];
            let heights = [(false, square.y), (true, square.y + square.side)];
            let right = sides.iter().find(|(_, x)| near(at[0], *x));
            let low = heights.iter().find(|(_, y)| near(at[1], *y));
            let inside = |at: f32, from: f32| at >= from && at <= from + square.side;
            let grab = match (right, low) {
                (Some((right, _)), Some((low, _))) => Some(Grab::Corner(*right, *low)),
                _ if inside(at[0], square.x) && inside(at[1], square.y) => Some(Grab::Square),
                _ => None,
            };
            ui.grab = grab.map(|grab| (grab, square));
        }
        if let Some((grab, from)) = ui.grab {
            ui.square = Some(from.dragged(grab, [drag.dx / scale, drag.dy / scale], size));
        }
        if drag.phase == Phase::Up {
            ui.grab = None;
        }
    }
}

/// The picture with the square on it.
fn stage(s: &State, size: [u32; 2]) -> El {
    let ui = &s.builder.icon;
    let size = size.map(|it| it as f32);
    let scale = (STAGE - 2.0 * EDGE) / size[0].max(size[1]);
    let square = ui.square.unwrap_or_else(|| Square::first(size));
    let [w, h] = size.map(|it| it * scale);
    let [x, y, side] = [square.x, square.y, square.side].map(|it| it * scale);
    let dark = |x: f32, y: f32, w: f32, h: f32| {
        el().pin(Some(x), Some(y), None, None)
            .size(w.max(0.0), h.max(0.0))
            .fill(theme::alpha(theme::BLACK, 0.5))
    };
    let handle = |x: f32, y: f32| {
        el().pin(Some(x - HANDLE / 2.0), Some(y - HANDLE / 2.0), None, None)
            .size(HANDLE, HANDLE)
            .fill(theme::alpha(theme::BLACK, 0.5))
            .border(1.0, theme::white(0.9))
    };
    let picture = pixels(s).unwrap_or_else(el).size(w, h);
    let frame = el()
        .pin(Some(x), Some(y), None, None)
        .size(side, side)
        .border(1.0, theme::white(0.9))
        .border_dash(4.0, 3.0);
    let stage = picture
        .key("icon-stage")
        .role("slider")
        .label("The part of the photo that people see")
        .cursor(Cursor::Grab)
        .on_drag(on_drag(size, scale))
        .child(dark(0.0, 0.0, w, y))
        .child(dark(0.0, y + side, w, h - y - side))
        .child(dark(0.0, y, x, side))
        .child(dark(x + side, y, w - x - side, side))
        .child(frame)
        .child(handle(x, y))
        .child(handle(x + side, y))
        .child(handle(x, y + side))
        .child(handle(x + side, y + side));
    row()
        .size(STAGE, STAGE)
        .center()
        .radius(4.0)
        .fill(theme::surface())
        .child(stage)
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.icon;
    let size = size(s);
    let error = ui.error.or_else(|| size.and_then(wrong_size));
    let window = |title: &str, content: El, foot: Vec<El>| {
        frame(
            s,
            Frame {
                title,
                about: None,
                top: None,
                back: Some(Rc::new(go_back)),
                inner: true,
                body: vec![content],
                foot,
            },
        )
    };
    if let Some(error) = error {
        let (title, emoji) = if error == ODD {
            ("Eek", "frowning")
        } else {
            ("Dang", "worried")
        };
        let content = col()
            .w_full()
            .items_center()
            .gap(12.0)
            .py(24.0)
            .child(body::emoji(s, emoji, 48.0))
            .child(
                text(error)
                    .font(theme::BODY_BOLD)
                    .color(theme::body())
                    .align(rune::Align::Center)
                    .w_full()
                    .wrap(),
            );
        let back = ui.back.unwrap_or(Window::Details);
        let again = ui::button("icon-again", "Try a Different Image", Look::Primary)
            .on_press(move |_: &mut State, tx: &mut Tx| choose(back, tx));
        return window(title, content, vec![again]);
    }
    let Some(size) = size.filter(|_| !ui.id.is_empty()) else {
        let waits = row()
            .w_full()
            .h(STAGE)
            .center()
            .child(ui::spinner(48.0, theme::link()));
        return window("Uploading your photo…", waits, Vec::new());
    };
    let cancel = cancel().on_press(go_back);
    window(
        "Crop your photo",
        stage(s, size),
        vec![cancel, main_button(s, "Save", true, save)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_stays_in_its_picture() {
        let size = [1000.0, 600.0];
        let first = Square::first(size);
        assert_eq!(
            first,
            Square {
                x: 215.0,
                y: 15.0,
                side: 570.0
            }
        );
        let moved = first.dragged(Grab::Square, [9000.0, -9000.0], size);
        assert_eq!(
            moved,
            Square {
                x: 430.0,
                y: 0.0,
                side: 570.0
            }
        );
        // The low right corner goes to the edge that comes first.
        let grown = first.dragged(Grab::Corner(true, true), [900.0, 0.0], size);
        assert_eq!(
            grown,
            Square {
                x: 215.0,
                y: 15.0,
                side: 585.0
            }
        );
        // The high left corner keeps the low right one in its place.
        let small = first.dragged(Grab::Corner(false, false), [300.0, 280.0], size);
        assert_eq!(
            small,
            Square {
                x: 495.0,
                y: 295.0,
                side: 290.0
            }
        );
        let least = first.dragged(Grab::Corner(false, false), [900.0, 900.0], size);
        assert_eq!(least.side, 128.0);
        assert_eq!(least.x + least.side, first.x + first.side);
    }

    #[test]
    fn slack_takes_only_some_files() {
        assert!(wrong(Path::new("a.PNG"), 10).is_none());
        assert!(wrong(Path::new("a.webp"), 10).is_some());
        assert!(wrong(Path::new("a.png"), 3 << 20).is_some());
        assert!(wrong_size([128, 2000]).is_none());
        assert!(wrong_size([127, 500]).is_some());
        assert!(wrong_size([500, 2001]).is_some());
    }
}

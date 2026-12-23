//! What shows behind the user in their own video: the room, a blur or a picture.
//!
//! `taut_huddle` changes the pictures of the camera before anything else sees them. Huddles and
//! video clips use the same choice.

use std::cell::{Cell, RefCell};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use rune::{Cx, El, FileDialogOptions, ImageLimits, SurfaceFit, Tx, el, row, text};
use taut_huddle::{Backdrop, Scenery};
use taut_slack::engine::Source;

use super::{Panel, Place, video};
use crate::icons::Icon;
use crate::messages::media::network;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look, modal};

/// The keys that Slack has for the choices without a picture of its own.
const NONE: &str = "";
const BLUR: &str = "BLUR";
const CUSTOM: &str = "CUSTOM";
/// Where Slack's own client loads its pictures and sounds from.
pub const SLACK: &str = "https://a.slack-edge.com/bv1-13-br";
/// The largest picture that is worth a try, in bytes.
const LIMIT: usize = 64 << 20;

struct Scene {
    key: &'static str,
    name: &'static str,
    artist: &'static str,
    file: &'static str,
    preview: &'static str,
}

const SCENES: [Scene; 6] = [
    Scene {
        key: "LIVING_ROOM",
        name: "Living Room",
        artist: "Art by Haley Tippmann",
        file: "living_room-landscape-ea70655.jpg",
        preview: "living_room-preview-924ca9d.jpg",
    },
    Scene {
        key: "REMOTE_WORK",
        name: "Remote Work",
        artist: "Art by Hudson Christie",
        file: "remote_work-landscape-61a60cf.jpg",
        preview: "remote_work-preview-e912040.jpg",
    },
    Scene {
        key: "TOKYO_SIGHT",
        name: "Tokyo Sight",
        artist: "Art by Luis Mendo",
        file: "tokyo_sight-landscape-b23f4fe.jpg",
        preview: "tokyo_sight-preview-832db50.jpg",
    },
    Scene {
        key: "GYM",
        name: "Gym",
        artist: "Art by Hudson Christie",
        file: "gym-landscape-d6688b4.jpg",
        preview: "gym-preview-4fa10f4.jpg",
    },
    Scene {
        key: "HOME",
        name: "Home",
        artist: "",
        file: "home-landscape-bc4eff4.jpg",
        preview: "home-preview-9f24918.jpg",
    },
    Scene {
        key: "OFFICE",
        name: "Office",
        artist: "",
        file: "office-landscape-8beb3e5.jpg",
        preview: "office-preview-e6626bd.jpg",
    },
];

#[derive(Default)]
pub struct Ui {
    /// All films of the camera hold a copy.
    scenery: Scenery,
    /// The choice that `scenery` shows or loads. None after a picture did not load.
    follows: RefCell<Option<String>>,
    turn: Cell<u64>,
    news: Arc<Mutex<News>>,
    /// The video that the window shows.
    place: Option<Arc<Place>>,
}

/// What the thread that loads a picture shares with the window.
#[derive(Default)]
struct News {
    /// The newest choice. A picture of an older one comes too late.
    turn: u64,
    problem: Option<String>,
}

/// What is behind the user in a new film, and starts to load it.
pub fn current(s: &State) -> Scenery {
    follow(s);
    s.huddle.scenery.scenery.clone()
}

/// Makes the films show what the user chose.
fn follow(s: &State) {
    let (ui, key) = (&s.huddle.scenery, &s.prefs.scenery);
    if ui.follows.borrow().as_ref() == Some(key) {
        return;
    }
    ui.follows.replace(Some(key.clone()));
    ui.turn.set(ui.turn.get() + 1);
    let turn = ui.turn.get();
    ui.news.lock().unwrap_or_else(PoisonError::into_inner).turn = turn;
    match key.as_str() {
        NONE => return ui.scenery.set(Backdrop::Real),
        BLUR => return ui.scenery.set(Backdrop::Blur),
        _ => {}
    }
    // The room stays hidden while the picture loads.
    if matches!(ui.scenery.get(), Backdrop::Real) {
        ui.scenery.set(Backdrop::Blur);
    }
    let Some((client, runtime)) = network(s) else {
        return;
    };
    let scene = SCENES.iter().find(|scene| scene.key == key);
    let url = scene.map(|scene| address(s, scene.file));
    let file = s.prefs.scenery_file.clone();
    let (scenery, news, waker) = (ui.scenery.clone(), ui.news.clone(), s.waker.clone());
    runtime.spawn(async move {
        let load = async {
            let bytes = match (url, file) {
                (Some(url), _) => client
                    .download(&url, LIMIT)
                    .await
                    .map_err(|e| e.to_string()),
                (None, Some(file)) => tokio::fs::read(file).await.map_err(|e| e.to_string()),
                (None, None) => Err("The picture is not known".to_owned()),
            }?;
            let (width, height, pixels) = rune::decode_rgba_scaled(bytes, 1920, ImageLimits::new())
                .await
                .map_err(|error| error.to_string())?;
            Backdrop::rgba(&pixels, [width, height]).map_err(|error| error.to_string())
        };
        let picture = load.await;
        let mut news = news.lock().unwrap_or_else(PoisonError::into_inner);
        if news.turn != turn {
            return;
        }
        match picture {
            Ok(picture) => scenery.set(picture),
            Err(why) => news.problem = Some(why),
        }
        drop(news);
        if let Some(waker) = waker {
            waker();
        }
    });
}

/// Where a picture is. The mock draws its own.
fn address(s: &State, file: &str) -> String {
    match &s.mock {
        Some(mock) => format!("{}/public/scene/{file}", mock.url()),
        None => format!("{SLACK}/{file}"),
    }
}

/// Tells the user about a picture that did not load.
pub fn tick(s: &mut State, tx: &mut Tx) -> bool {
    let news = s.huddle.scenery.news.lock();
    let problem = news.map_or(None, |mut news| news.problem.take());
    let Some(problem) = problem else { return false };
    // The next film tries again.
    s.huddle.scenery.follows.take();
    let news = format!("Could not load the video background, so it is a blur. {problem}");
    s.toast(news, tx);
    true
}

fn choose(s: &mut State, key: &str) {
    key.clone_into(&mut s.prefs.scenery);
    follow(s);
}

pub fn toggle_blur(s: &mut State) {
    let on = s.prefs.scenery == BLUR;
    choose(s, if on { NONE } else { BLUR });
}

pub fn is_blur(s: &State) -> bool {
    s.prefs.scenery == BLUR
}

/// Opens the window in a huddle.
pub fn open(s: &mut State, tx: &mut Tx) {
    let live = s.huddle.live.as_ref();
    let camera = live.and_then(|live| live.videos.camera.as_ref());
    let place = match camera {
        Some(own) => own.place.clone(),
        None => {
            if s.huddle.preview.is_none() {
                video::look_at(s, s.prefs.camera.clone());
            }
            match &s.huddle.preview {
                Some(preview) => preview.place.clone(),
                None => return,
            }
        }
    };
    overlay::moved(s, true);
    open_with(s, Some(place), tx);
}

/// Opens the window for the video in this place, or while the camera is off.
pub fn open_with(s: &mut State, place: Option<Arc<Place>>, tx: &mut Tx) {
    follow(s);
    s.huddle.scenery.place = place;
    tx.instant();
    overlay::push(s, Overlay::Huddle(Panel::Scenery));
}

fn upload(tx: &mut Tx) {
    let kinds = ["png", "jpg", "jpeg", "webp", "gif", "bmp"];
    let options = FileDialogOptions {
        title: "Choose a background".into(),
        filters: vec![("Pictures".into(), kinds.map(str::to_owned).to_vec())],
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| match answer {
        Ok(paths) => {
            if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                s.prefs.scenery_file = Some(path);
                // The old picture had the same key.
                s.huddle.scenery.follows.take();
                choose(s, CUSTOM);
            }
        }
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn forget(s: &mut State) {
    s.prefs.scenery_file = None;
    if s.prefs.scenery == CUSTOM {
        choose(s, NONE);
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let height = cx.window_size().1;
    let small = height < 560.0;
    let mut body = Vec::new();
    if let Some(place) = &s.huddle.scenery.place
        && height >= 500.0
    {
        let side = if small { 200.0 } else { 240.0 };
        let words = (!place.is_live()).then(|| ui::spinner(32.0, theme::link()));
        let film = place
            .el(side, side, cx.env().scale, SurfaceFit::Fill)
            .radius(8.0)
            .clip_rounded(8.0);
        let stage = el()
            .size(side, side)
            .radius(8.0)
            .fill(theme::surface())
            .center()
            .children(words)
            .child(film.pin(Some(0.0), Some(0.0), None, None));
        body.push(row().w_full().justify_center().pb(6.0).child(stage));
    }
    let own = s.prefs.scenery_file.as_deref();
    let first = [
        option(s, NONE, "No Background", Face::Word("None"), small),
        option(s, BLUR, "Blur", Face::Word("Blur"), small),
    ];
    let scenes = SCENES.iter().map(|scene| {
        let label = match scene.artist {
            "" => scene.name.to_owned(),
            artist => format!("{}, {artist}", scene.name),
        };
        let face = Face::Url(address(s, scene.preview));
        option(s, scene.key, &label, face, small)
    });
    let custom = own.map(|path| option(s, CUSTOM, "Your image", Face::File(path), small));
    let options = first.into_iter().chain(scenes).chain(custom);
    body.push(
        row()
            .role("radiogroup")
            .label("Choose background")
            .flex_wrap()
            .w_full()
            .justify_center()
            .gap(if small { 8.0 } else { 20.0 })
            .children(options),
    );
    let upload = match own {
        None => ui::button("scenery-upload", "Upload image", Look::Plain)
            .on_press(|_: &mut State, tx: &mut Tx| upload(tx)),
        Some(_) => ui::button("scenery-remove", "Remove image", Look::Plain)
            .on_press(|s: &mut State, _: &mut Tx| forget(s)),
    };
    body.push(row().w_full().justify_center().pt(6.0).child(upload));
    modal(
        "huddle-scenery",
        "Choose background",
        520.0,
        body,
        Vec::new(),
        overlay::close,
    )
}

enum Face<'a> {
    Word(&'static str),
    Url(String),
    File(&'a Path),
}

fn option(s: &State, key: &'static str, label: &str, face: Face, small: bool) -> El {
    let side = if small { 80.0 } else { 100.0 };
    let on = s.prefs.scenery == key;
    let inner = if on { side - 8.0 } else { side };
    let plate = el().size(inner, inner).radius(8.0).center();
    let plate = match face {
        Face::Word(word) => {
            let word = text(word).font(theme::BODY_BOLD);
            if key == BLUR {
                let [top, bottom] = if on {
                    [theme::hex(0x48_89_af), theme::hex(0x1a_5b_7a)]
                } else {
                    [theme::hex(0x93_a6_99), theme::hex(0x6a_6b_45)]
                };
                plate
                    .linear_gradient(std::f32::consts::PI, [(0.0, top), (1.0, bottom)])
                    .child(word.color(theme::WHITE))
            } else if on {
                plate
                    .fill(theme::selected())
                    .child(word.color(theme::WHITE))
            } else {
                plate.fill(theme::border()).child(word.color(theme::text()))
            }
        }
        Face::Url(url) => picture(plate, s.pictures.get(&url)),
        Face::File(path) => {
            let source = Source::Path(path.to_owned());
            picture(plate, s.pictures.local(name_of(path), &source))
        }
    };
    let button = ui::plain_button(format!("scenery-{key}"), label)
        .role("radio")
        .checked(on)
        .size(side, side)
        .center()
        .radius(8.0)
        .child(plate)
        .hover_scale(1.05)
        .on_press(move |s: &mut State, _: &mut Tx| choose(s, key));
    if on {
        let mark = el()
            .size(18.0, 18.0)
            .radius(9.0)
            .center()
            .fill(theme::selected())
            .child(Icon::Check.el(14.0, theme::WHITE))
            .pin(None, Some(7.0), Some(7.0), None);
        button.border(2.0, theme::selected()).child(mark)
    } else {
        button
    }
}

fn picture(plate: El, picture: Option<crate::images::Picture>) -> El {
    match picture {
        Some(picture) => plate
            .pixels_fit(picture.pixels(), SurfaceFit::Fill)
            .clip_rounded(8.0),
        None => plate.fill(theme::surface()),
    }
}

/// A number for a file among the pictures of this run.
fn name_of(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = rustc_hash::FxHasher::default();
    path.hash(&mut hasher);
    hasher.finish() | 1 << 63
}

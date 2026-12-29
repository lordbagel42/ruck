//! Shows the pictures and videos of a thread in a panel over the window, with the thread and the
//! details of the file beside them.

use std::cell::Cell;

use ruck_slack::body::{Block, Picture};
use ruck_slack::model::{ChannelKind, File, Message};
use ruck_slack::store::{Load, Store};
use ruck_slack::{Id, Ts};
use rune::{
    AnimExt, Cursor, Curve, Cx, Drag, Easing, El, Key, KeyEvent, MagnifyEvent, Phase, PointerPress,
    SurfaceFit, Tx, WheelEvent, col, el, row, spacer, text,
};

use super::{Goal, Spot, files, look, media, thread, when};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{downloads, theme, ui};

/// The free window around the panel. The search bar and the buttons of the window stay free too.
const EDGE: f32 = 28.0;
const TOP: f32 = 40.0;
/// The room that a fitted picture leaves, in width and in height.
const FREE: [f32; 2] = [136.0, 50.0];
/// 1 shows each pixel of the picture on one point.
const MOST_ZOOM: f32 = 2.0;
const STEPS: [f32; 4] = [0.5, 1.0, 1.5, MOST_ZOOM];
/// The thread opens by itself only in a window that is wider.
const NARROW: f32 = 860.0;
const FOOTER: f32 = 52.0;
/// A panel that is less wide has no slider between the buttons for the zoom.
const SHORT: f32 = 420.0;
/// How far a drag may go and still be a press.
const PRESS: f32 = 4.0;

#[derive(Default)]
pub struct Ui {
    /// The conversation and the thread with the pictures. None for one that is in no message.
    place: Option<(Id, Ts)>,
    /// What there is to see until the thread is loaded.
    own: Vec<Shot>,
    now: Option<Shot>,
    /// None fits the panel.
    zoom: Option<f32>,
    /// Quarters of a turn to the right.
    turns: i32,
    /// How far the middle of the picture is from the middle of the panel.
    pan: [f32; 2],
    /// Where a drag began.
    held: [f32; 2],
    side: Option<Side>,
    /// The size of the picture, before a turn.
    size: Cell<[f32; 2]>,
}

/// What stands beside the picture.
#[derive(Clone, Copy, PartialEq)]
enum Side {
    Thread,
    Details,
}

/// One picture or video that the viewer can show.
#[derive(Clone)]
struct Shot {
    ts: Option<Ts>,
    media: Media,
}

#[derive(Clone)]
enum Media {
    File(Box<File>),
    Picture(Picture),
}

impl Shot {
    /// Names it among those of one message.
    fn name(&self) -> &str {
        match &self.media {
            Media::File(file) => &file.id,
            Media::Picture(picture) => &picture.url,
        }
    }

    fn is(&self, other: &Self) -> bool {
        self.ts == other.ts && self.name() == other.name()
    }

    fn file(&self) -> Option<&File> {
        match &self.media {
            Media::File(file) => Some(file),
            Media::Picture(_) => None,
        }
    }

    fn video(&self) -> Option<&File> {
        self.file().filter(|file| file.is_video())
    }

    fn url(&self) -> &str {
        match &self.media {
            Media::File(file) => &file.url_private,
            Media::Picture(picture) => &picture.url,
        }
    }

    /// The picture in the message, which shows while the full one loads.
    fn small(&self) -> &str {
        match &self.media {
            Media::File(file) if file.is_video() => &file.thumb_video,
            Media::File(file) => file.picture_url(),
            Media::Picture(picture) => &picture.url,
        }
    }

    fn title(&self) -> &str {
        match &self.media {
            Media::File(file) => file.label(),
            Media::Picture(picture) if !picture.alt.is_empty() => &picture.alt,
            Media::Picture(picture) => {
                let path = picture.url.split(['?', '#']).next().unwrap_or("");
                path.rsplit('/').next().unwrap_or("")
            }
        }
    }

    /// The size where Slack tells it.
    fn known_size(&self) -> Option<[f32; 2]> {
        let size = match &self.media {
            Media::File(file) => [file.original_w, file.original_h],
            Media::Picture(picture) => [picture.width, picture.height],
        };
        (size[0] > 0 && size[1] > 0).then(|| size.map(|side| side as f32))
    }
}

/// The pictures and the videos of a message, as they stand in it.
fn shots(message: &Message) -> Vec<Shot> {
    let mut out = Vec::new();
    let mut add = |media: Media| {
        out.push(Shot {
            ts: Some(message.ts),
            media,
        });
    };
    let seen = |file: &&File| file.is_image() || file.is_video();
    let add_files = |files: &[File], add: &mut dyn FnMut(Media)| {
        for file in files.iter().filter(seen) {
            add(Media::File(Box::new(file.clone())));
        }
    };
    let add_blocks = |blocks: &[Block], add: &mut dyn FnMut(Media)| {
        for block in blocks {
            match block {
                Block::Image { picture, .. } => add(Media::Picture(picture.clone())),
                Block::Cards(cards) => {
                    for hero in cards.iter().filter_map(|card| card.hero.as_ref()) {
                        add(Media::Picture(hero.clone()));
                    }
                }
                _ => {}
            }
        }
    };
    add_files(&message.files, &mut add);
    add_blocks(&message.body, &mut add);
    for quote in &message.attachments {
        if let Some(picture) = &quote.image {
            add(Media::Picture(picture.clone()));
        }
        add_blocks(&quote.body, &mut add);
        add_files(&quote.files, &mut add);
    }
    out
}

/// Opens an image or a video of a message, with those of its thread.
pub fn open(s: &mut State, channel: &Id, ts: Ts, file: &Id, tx: &mut Tx) {
    let Some(message) = s.store().message(channel, ts).cloned() else {
        return;
    };
    let own = shots(&message);
    let Some(now) = own.iter().find(|shot| *shot.name() == **file).cloned() else {
        return;
    };
    start(s, Some((channel, &message)), own, now, tx);
    if let Some(film) = s
        .messages
        .viewer
        .now
        .as_ref()
        .and_then(|shot| shot.video().cloned())
        && !s.messages.media.has(&film.id)
    {
        let spot = Spot::new(s, channel, None);
        media::toggle(s, &spot, ts, &film);
    }
}

/// Opens a picture that is not a file, such as one in a link preview.
pub fn open_picture(s: &mut State, picture: &Picture, tx: &mut Tx) {
    // A press on a picture in a message is a press on the message under the pointer.
    let message = super::hovered(s).and_then(|(channel, ts)| {
        let message = s.store().message(&channel, ts).cloned()?;
        Some((channel, message))
    });
    if let Some((channel, message)) = message {
        let own = shots(&message);
        let now = own.iter().find(|shot| shot.name() == picture.url).cloned();
        if let Some(now) = now {
            return start(s, Some((&channel, &message)), own, now, tx);
        }
    }
    let shot = Shot {
        ts: None,
        media: Media::Picture(picture.clone()),
    };
    start(s, None, vec![shot.clone()], shot, tx);
}

fn start(s: &mut State, from: Option<(&Id, &Message)>, own: Vec<Shot>, now: Shot, tx: &mut Tx) {
    let place = from.map(|(channel, message)| {
        let root = message.thread_ts.unwrap_or(message.ts);
        (channel.clone(), root)
    });
    if is_open(s) && place.is_some() && s.messages.viewer.place == place {
        s.messages.viewer.turn_to(now);
        return;
    }
    let talked = from.is_some_and(|(_, message)| message.reply_count > 0 || message.is_reply());
    let side = (talked && !is_narrow(s)).then_some(Side::Thread);
    s.enter_card(false);
    s.messages.viewer = Ui {
        place,
        own,
        now: Some(now),
        side,
        ..Ui::default()
    };
    overlay::push(s, Overlay::Viewer);
    if talked {
        load_thread(s);
    }
    if side.is_some() {
        show_thread(s, tx);
    }
    tx.focus("viewer", false);
}

/// The message with the picture.
fn message_of<'a>(s: &State, store: &'a Store) -> Option<&'a Message> {
    let ui = &s.messages.viewer;
    let ((channel, _), ts) = ui.place.as_ref().zip(ui.now.as_ref()?.ts)?;
    store.message(channel, ts).map(|message| &**message)
}

fn is_open(s: &State) -> bool {
    overlay::is_open(s, |overlay| matches!(overlay, Overlay::Viewer))
}

/// Asks for the messages of the thread. They have the other pictures.
fn load_thread(s: &State) {
    if let Some((channel, root)) = &s.messages.viewer.place {
        let cmd = s.store_mut().open_thread(channel, *root);
        s.send(cmd);
    }
}

/// Goes to the message with the picture in the thread beside it.
fn show_thread(s: &mut State, tx: &mut Tx) {
    load_thread(s);
    super::opened(s, tx);
    let ui = &s.messages.viewer;
    let ts = ui.now.as_ref().and_then(|shot| shot.ts);
    if let (Some((channel, root)), Some(ts)) = (ui.place.clone(), ts)
        && ts != root
    {
        super::seek(
            s,
            &beside(channel, root),
            Goal::Message { ts, mark: true },
            tx,
        );
    }
}

fn beside(channel: Id, root: Ts) -> Spot {
    Spot {
        channel,
        thread: Some(root),
        split: false,
    }
}

/// The thread that shows beside the picture.
pub fn thread(s: &State) -> Option<(Id, Ts)> {
    let ui = &s.messages.viewer;
    (ui.side == Some(Side::Thread) && is_open(s))
        .then(|| ui.place.clone())
        .flatten()
}

/// Whether this is the thread beside the picture.
pub fn shows(s: &State, spot: &Spot) -> bool {
    thread(s).is_some_and(|(id, root)| id == spot.channel && spot.thread == Some(root))
}

/// Whether the viewer shows the messages of this thread, or uses the keys of its elements. The
/// pane under the viewer lets go of them, because two boxes for one draft fight for the keyboard.
pub fn takes(s: &State, spot: &Spot) -> bool {
    (!spot.split && thread(s).is_some()) || shows(s, spot)
}

/// The viewer is closed, so nobody needs the large pictures. The panes get their threads back.
pub fn let_go(s: &mut State, tx: &mut Tx) {
    if s.messages.viewer.now.is_none() {
        return;
    }
    let ui = std::mem::take(&mut s.messages.viewer);
    for shot in ui.own.iter().chain(&ui.now) {
        s.pictures.forget_full(shot.url());
    }
    super::opened(s, tx);
}

/// What the arrows go through: all pictures and videos of the thread.
fn queue(s: &State) -> Vec<Shot> {
    let ui = &s.messages.viewer;
    let store = s.store();
    let timeline = ui
        .place
        .as_ref()
        .and_then(|(id, root)| store.thread(id, *root));
    if let (Some(timeline), Some(now)) = (timeline, &ui.now)
        && timeline.load == Load::Ready
    {
        let all = timeline.messages.iter().flat_map(|message| shots(message));
        let all: Vec<Shot> = all.collect();
        if all.iter().any(|shot| shot.is(now)) {
            return all;
        }
    }
    ui.own.clone()
}

fn step(s: &mut State, back: bool) {
    let all = queue(s);
    let ui = &mut s.messages.viewer;
    let Some(now) = &ui.now else { return };
    let at = all.iter().position(|shot| shot.is(now)).unwrap_or(0);
    let next = if back {
        at.checked_sub(1)
    } else {
        Some(at + 1)
    };
    if let Some(shot) = next.and_then(|at| all.get(at)) {
        s.pictures.forget_full(now.url());
        ui.turn_to(shot.clone());
    }
}

// ---- zoom ----

/// The part of the panel that has the picture.
fn room(s: &State) -> [f32; 2] {
    let (width, height) = s.window.get();
    let side = side_width(s);
    [
        (width - 2.0 * EDGE - side).max(1.0),
        (height - TOP - EDGE).max(1.0),
    ]
}

fn is_narrow(s: &State) -> bool {
    // The width is 0 before the first frame.
    let width = s.window.get().0;
    width > 0.0 && width <= NARROW
}

/// Slack's widths for the thread.
pub fn side_width(s: &State) -> f32 {
    if s.messages.viewer.side.is_none() {
        return 0.0;
    }
    match s.window.get().0 {
        ..=1280.0 => 300.0,
        ..=1440.0 => 360.0,
        _ => 400.0,
    }
}

impl Ui {
    pub fn is_shown(&self) -> bool {
        self.now.is_some()
    }

    fn turn_to(&mut self, shot: Shot) {
        self.now = Some(shot);
        self.zoom = None;
        self.turns = 0;
        self.pan = [0.0; 2];
    }

    /// The size as it lies on the panel, at zoom 1.
    fn lying(&self) -> [f32; 2] {
        let [width, height] = self.size.get();
        if self.turns % 2 == 0 {
            [width, height]
        } else {
            [height, width]
        }
    }

    /// The zoom at which all of the picture shows.
    fn least(&self, room: [f32; 2]) -> f32 {
        let [width, height] = self.lying();
        let fit = |room: f32, free: f32, side: f32| (room - free).max(40.0) / side.max(1.0);
        fit(room[0], FREE[0], width)
            .min(fit(room[1], FREE[1], height))
            .min(1.0)
    }

    fn zoom(&self, room: [f32; 2]) -> f32 {
        let least = self.least(room);
        self.zoom.map_or(least, |zoom| zoom.clamp(least, MOST_ZOOM))
    }

    fn is_zoomed(&self, room: [f32; 2]) -> bool {
        self.zoom(room) > self.least(room) + 0.001
    }

    /// Zooms and keeps the point at `from` (from the middle of the panel) where it is.
    fn zoom_to(&mut self, zoom: f32, from: [f32; 2], room: [f32; 2]) {
        let before = self.zoom(room);
        let least = self.least(room);
        self.zoom = (zoom > least + 0.001).then(|| zoom.min(MOST_ZOOM));
        let change = self.zoom(room) / before;
        for (pan, from) in self.pan.iter_mut().zip(from) {
            *pan = from - (from - *pan) * change;
        }
        self.keep(room);
    }

    /// Keeps the picture at the panel. Its edges can come out from under the bars.
    fn keep(&mut self, room: [f32; 2]) {
        let zoom = self.zoom(room);
        if !self.is_zoomed(room) {
            self.pan = [0.0; 2];
            return;
        }
        let size = self.lying();
        for (at, pan) in self.pan.iter_mut().enumerate() {
            let over = (size[at] * zoom - room[at]) / 2.0;
            let most = if over > 0.0 {
                over + FREE[at] / 2.0
            } else {
                0.0
            };
            *pan = pan.clamp(-most, most);
        }
    }

    fn by_step(&mut self, closer: bool, from: [f32; 2], room: [f32; 2]) {
        let (zoom, least) = (self.zoom(room), self.least(room));
        let next = if closer {
            STEPS.into_iter().find(|step| *step > zoom + 0.01)
        } else {
            STEPS.into_iter().rev().find(|step| *step < zoom - 0.01)
        };
        let end = if closer { MOST_ZOOM } else { least };
        self.zoom_to(next.unwrap_or(end), from, room);
    }

    /// A press on the picture shows its pixels, and the next one all of it.
    fn press(&mut self, out: bool, from: [f32; 2], room: [f32; 2]) {
        let least = self.least(room);
        if out {
            self.by_step(false, from, room);
        } else if self.is_zoomed(room) {
            self.zoom_to(least, from, room);
        } else {
            self.zoom_to(if least >= 0.9 { MOST_ZOOM } else { 1.0 }, from, room);
        }
    }

    fn covers(&self, from: [f32; 2], room: [f32; 2]) -> bool {
        let (size, zoom) = (self.lying(), self.zoom(room));
        (0..2).all(|at| (from[at] - self.pan[at]).abs() <= size[at] * zoom / 2.0)
    }
}

/// Changes the zoom in a motion, as each button and key does.
fn zoom(s: &mut State, tx: &mut Tx, change: impl FnOnce(&mut Ui, [f32; 2])) {
    let room = self::room(s);
    change(&mut s.messages.viewer, room);
    tx.animated();
}

fn turn(s: &mut State, tx: &mut Tx) {
    let room = self::room(s);
    let ui = &mut s.messages.viewer;
    ui.turns += 1;
    ui.keep(room);
    tx.instant();
}

// ---- keys and actions ----

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        overlay::close(s, tx);
        return true;
    }
    // The user writes a reply.
    if tx.focused().is_some_and(|key| key.contains("composer")) {
        return false;
    }
    if event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return false;
    }
    let video = s.messages.viewer.now.as_ref().and_then(|shot| {
        let film = shot.video()?.clone();
        Some((shot.ts?, film))
    });
    if let Some((ts, film)) = &video
        && event.key == Key::Text(" ".into())
    {
        play(s, *ts, film);
        return true;
    }
    let room = self::room(s);
    let far = if event.mods.shift { 300.0 } else { 50.0 };
    let zoomed = s.messages.viewer.is_zoomed(room) && video.is_none();
    let films = video.is_some() && queue(s).len() == 1;
    let mut pan = |by: [f32; 2]| {
        let ui = &mut s.messages.viewer;
        ui.pan = [ui.pan[0] + by[0], ui.pan[1] + by[1]];
        ui.keep(room);
        tx.instant();
    };
    match &event.key {
        Key::Left if zoomed => pan([far, 0.0]),
        Key::Right if zoomed => pan([-far, 0.0]),
        Key::Up if zoomed => pan([0.0, far]),
        Key::Down if zoomed => pan([0.0, -far]),
        // A video that stands alone has nothing beside it.
        Key::Left if films => media::skip(s, -5.0),
        Key::Right if films => media::skip(s, 5.0),
        Key::Left => step(s, true),
        Key::Right => step(s, false),
        Key::Text(key) => match key.as_str() {
            "+" | "=" => zoom(s, tx, |ui, room| ui.by_step(true, [0.0; 2], room)),
            "-" => zoom(s, tx, |ui, room| ui.by_step(false, [0.0; 2], room)),
            "0" => zoom(s, tx, |ui, room| ui.zoom_to(0.0, [0.0; 2], room)),
            "r" | "R" => turn(s, tx),
            "s" => save(s, tx),
            _ => return false,
        },
        _ => return false,
    }
    true
}

fn save(s: &mut State, tx: &mut Tx) {
    if let Some(shot) = s.messages.viewer.now.clone() {
        let name = shot.file().map_or(shot.title(), |file| &file.name);
        downloads::save(s, shot.url(), name, false, tx);
    }
}

fn play(s: &mut State, ts: Ts, film: &File) {
    let channel = s.messages.viewer.place.as_ref().map(|(id, _)| id.clone());
    let spot = Spot {
        channel: channel.unwrap_or_default(),
        thread: None,
        split: false,
    };
    media::toggle(s, &spot, ts, film);
}

/// Shows the thread beside the picture, or in its pane where the window has no room for both.
fn to_thread(s: &mut State, tx: &mut Tx) {
    let Some((channel, root)) = s.messages.viewer.place.clone() else {
        return;
    };
    if is_narrow(s) {
        overlay::close(s, tx);
        return s.open_thread(&channel, root, tx);
    }
    view_thread(s, tx);
    let room = self::room(s);
    s.messages.viewer.keep(room);
}

fn toggle_side(s: &mut State, tx: &mut Tx) {
    if s.messages.viewer.side.take().is_none() {
        return to_thread(s, tx);
    }
    super::opened(s, tx);
    let room = self::room(s);
    s.messages.viewer.keep(room);
}

fn view_thread(s: &mut State, tx: &mut Tx) {
    s.messages.viewer.side = Some(Side::Thread);
    show_thread(s, tx);
}

fn view_details(s: &mut State, tx: &mut Tx) {
    s.messages.viewer.side = Some(Side::Details);
    super::opened(s, tx);
}

fn picture_menu(s: &mut State, press: PointerPress, tx: &mut Tx) {
    let at = [press.x, press.y];
    let ui = &s.messages.viewer;
    let Some(shot) = &ui.now else { return };
    let link = shot
        .file()
        .map(|file| file.permalink.as_str())
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| shot.url())
        .to_owned();
    let mut rows = Vec::new();
    if shot.file().is_some() && !link.is_empty() {
        let title = shot.title().to_owned();
        let share = link.clone();
        rows.push(
            Item::plain("Share file…", move |s, tx| {
                crate::composer::forward::open_link(s, &title, share.clone(), tx);
            })
            .into(),
        );
    }
    let image = s
        .pictures
        .get_full(shot.url())
        .filter(|p| p.size().is_some());
    let loading = image.is_none();
    rows.push(
        Item::plain("Copy image", move |_s, tx| {
            let Some(image) = &image else { return };
            let pixels = image.pixels().clone();
            let offer =
                rune::ClipboardOffer::new().mime_lazy("image/png", move || pixels.to_png().ok());
            tx.copy_formats_then(offer, |s: &mut State, result, tx| {
                if result.is_err() {
                    s.toast("Could not copy the image".into(), tx);
                }
            });
        })
        .off(loading)
        .into(),
    );
    rows.push(
        Item::plain("Copy link to file", move |s, tx| {
            menus::copy(s, link.clone(), "the link", tx)
        })
        .into(),
    );
    rows.push(Item::plain("Download", save).into());
    if let Some((channel, _)) = &ui.place
        && let Some(message) = message_of(s, &s.store())
    {
        let (channel, ts, saved) = (channel.clone(), message.ts, message.saved);
        let label = if saved {
            "Remove from Later"
        } else {
            "Save for later"
        };
        rows.push(
            Item::plain(label, move |s, _| {
                let cmd = s.store_mut().save_for_later(&channel, ts, !saved);
                s.send(cmd);
            })
            .into(),
        );
    }
    menus::show(s, rows, at, tx);
}

fn more(s: &mut State, tx: &mut Tx) {
    let ui = &s.messages.viewer;
    let mut rows: Vec<Row> = Vec::new();
    if ui.place.is_some() {
        rows.push(Item::plain("View thread", to_thread).into());
    }
    match ui.now.as_ref().and_then(Shot::file).cloned() {
        Some(file) => {
            let link = file.permalink.clone();
            let mine = {
                let store = s.store();
                message_of(s, &store).is_some_and(|it| it.user.as_ref() == Some(&store.me))
            };
            let copy = move |s: &mut State, tx: &mut Tx| {
                menus::copy(s, link.clone(), "the link", tx);
            };
            rows.push(Item::plain("Copy link to file", copy).into());
            rows.push(Item::plain("View file details", view_details).into());
            rows.push(Row::Line);
            rows.push(crate::file_sections::move_item(&file.id).into());
            if mine {
                rows.push(Row::Line);
                rows.push(crate::files::delete_item(&file).into());
            }
        }
        None => {
            let url = ui.now.as_ref().map(|shot| shot.url().to_owned());
            let copy = move |s: &mut State, tx: &mut Tx| {
                menus::copy(s, url.clone().unwrap_or_default(), "the link", tx);
            };
            rows.push(Item::plain("Copy link", copy).into());
        }
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "viewer-more", rune::Side::Top, rune::Align::End);
}

// ---- drawing ----

fn tool(key: &'static str, label: &str, icon: Icon) -> El {
    ui::plain_button(key, label)
        .size(36.0, 36.0)
        .radius(8.0)
        .hover_fill(theme::white(0.12))
        .press_fill(theme::white(0.2))
        .child(icon.el(20.0, theme::white(0.85)))
}

/// A dark shade that keeps the words over a picture readable.
fn shade(top: bool) -> El {
    let ends = [
        (0.0, theme::VIEWER_SHADE),
        (1.0, theme::VIEWER_SHADE.alpha(0.0)),
    ];
    let turn = if top { std::f32::consts::PI } else { 0.0 };
    let (from, to) = if top {
        (Some(0.0), None)
    } else {
        (None, Some(0.0))
    };
    el().pin(Some(0.0), from, Some(0.0), to)
        .h(85.0)
        .linear_gradient(turn, ends)
}

/// The picture itself, blurred, fills the panel behind it.
fn backdrop(s: &State, shot: &Shot) -> El {
    let out = el()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::hex(0));
    match s.pictures.haze(shot.small()) {
        // The edge of the picture stays outside, as in Slack.
        Some(haze) => out.child(
            el().pin(Some(-100.0), Some(-100.0), Some(-100.0), Some(-100.0))
                .pixels_fit(haze.pixels(), SurfaceFit::Fill),
        ),
        None => out,
    }
}

/// Who sent it, when and where.
fn header(s: &State, shot: &Shot) -> El {
    let white = theme::white(1.0);
    let ui = &s.messages.viewer;
    let from = ui.place.as_ref().zip(shot.ts).and_then(|((id, _), ts)| {
        let message = s.store().message(id, ts).cloned()?;
        Some((id, message))
    });
    let line = |words: String| text(words).font(theme::SMALL).color(white);
    let name = |words: String| text(words).font(theme::NAME).color(white).truncate();
    let mut out = row()
        .pin(Some(0.0), Some(0.0), Some(0.0), None)
        .pl(12.0)
        .pt(12.0)
        .pr(if ui.side.is_some() { 12.0 } else { 56.0 })
        .gap(8.0)
        .items_center();
    let words = col().grow(1.0).shrink().min_w(0.0).items_start();
    let Some((channel, message)) = from else {
        return out.child(words.child(name(shot.title().to_owned())));
    };
    let look = look::get(s, channel, &message);
    let mut ago = when::ago(message.ts.secs());
    if let Some(first) = ago.get(..1).map(str::to_uppercase) {
        ago.replace_range(..1, &first);
    }
    let room = s.store().channel(channel).cloned();
    let room = room.filter(|room| !room.is_dm());
    let title = shot.file().map(|_| shot.title());
    let mut place = row().w_full().items_center();
    place = match &room {
        Some(room) => {
            let mark = match room.kind {
                ChannelKind::Private => Icon::Lock,
                _ => Icon::Hash,
            };
            let rest = match title {
                Some(title) => format!("{} – {title}", s.channel_name(channel)),
                None => s.channel_name(channel).to_string(),
            };
            place
                .child(line(format!("{ago} in")).mr(3.0))
                .child(mark.el(11.0, white).mr(4.0))
                .child(line(rest).shrink().truncate())
        }
        None => {
            let words = title.map_or(ago.clone(), |title| format!("{ago} – {title}"));
            place.child(line(words).shrink().truncate())
        }
    };
    let mut by = name(look.name.to_string()).max_w_full();
    if let Some(user) = look.user.clone() {
        by = by
            .key("viewer-name")
            .role("button")
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                s.open_profile(&user, tx);
            });
    }
    out = out.child(look.avatar(s, 36.0));
    out.child(words.child(by).child(place))
}

/// A picture that the reader can zoom, turn and move.
fn picture(s: &State, shot: &Shot) -> El {
    let ui = &s.messages.viewer;
    let full = s.pictures.get_full(shot.url());
    let full = full.filter(|picture| picture.size().is_some());
    let shown = full.or_else(|| s.pictures.get(shot.small()));
    let own = shown.as_ref().and_then(|picture| picture.size());
    let own = own.map(|size| size.map(|side| side as f32));
    let size = shot.known_size().or(own).unwrap_or([640.0, 360.0]);
    ui.size.set(size);
    let room = self::room(s);
    let (least, zoom) = (ui.least(room), ui.zoom(room));
    let zoomed = ui.is_zoomed(room);

    let motion = || Curve::tween(0.2, Easing::EASE_OUT).blend(rune::Blend::Auto);
    let mut picture = el()
        .key(format!("viewer-{}", shot.name()))
        .on_secondary_press(picture_menu)
        .size(size[0] * least, size[1] * least)
        .role("img")
        .label(match shot.file() {
            Some(file) => file.spoken().to_owned(),
            None => shot.title().to_owned(),
        })
        .cursor(if zoomed {
            Cursor::ZoomOut
        } else {
            Cursor::ZoomIn
        })
        .rotate(ui.turns as f32 * std::f32::consts::FRAC_PI_2)
        .rotate_motion(rune::Anim::INSTANT)
        // The rest of the app shows what changes at once.
        .animated_changes()
        .transition(rune::Transition::none())
        .offset(ui.pan[0], ui.pan[1])
        .offset_motion(motion())
        .scale(zoom / least)
        .scale_motion(motion());
    if let Some(shown) = shown {
        picture = picture.pixels_fit(shown.pixels(), SurfaceFit::Stretch);
    }
    el().key("stage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .clip_soft(0.0)
        .child(picture)
        .on_wheel(|s: &mut State, wheel: WheelEvent, tx: &mut Tx| {
            let room = self::room(s);
            let ui = &mut s.messages.viewer;
            ui.pan = [ui.pan[0] + wheel.dx * 0.6, ui.pan[1] + wheel.dy * 0.6];
            ui.keep(room);
            tx.instant();
            true
        })
        .on_magnify(|s: &mut State, pinch: MagnifyEvent, tx: &mut Tx| {
            let room = self::room(s);
            let from = [pinch.x - room[0] / 2.0, pinch.y - room[1] / 2.0];
            let ui = &mut s.messages.viewer;
            ui.zoom_to(ui.zoom(room) * (1.0 + pinch.delta), from, room);
            tx.instant();
            true
        })
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let room = self::room(s);
            let ui = &mut s.messages.viewer;
            let moved = drag.dx.abs().max(drag.dy.abs()) >= PRESS;
            match drag.phase {
                Phase::Down => ui.held = ui.pan,
                Phase::Up if drag.cancelled => ui.pan = ui.held,
                Phase::Up if !moved => {
                    let from = [drag.x - room[0] / 2.0, drag.y - room[1] / 2.0];
                    if !ui.covers(from, room) {
                        return overlay::close(s, tx);
                    }
                    let out = drag.press_mods.alt;
                    ui.press(out, from, room);
                    tx.animated();
                }
                _ if moved => {
                    ui.pan = [ui.held[0] + drag.dx, ui.held[1] + drag.dy];
                    ui.keep(room);
                    tx.instant();
                }
                _ => {}
            }
        })
}

fn zoom_bar(s: &State) -> Vec<El> {
    let room = self::room(s);
    let ui = &s.messages.viewer;
    let (least, zoom_now) = (ui.least(room), ui.zoom(room));
    let part = ((zoom_now - least) / (MOST_ZOOM - least)).clamp(0.0, 1.0);
    let bar = |key: &'static str| {
        row()
            .key(key)
            .h(32.0)
            .radius(6.0)
            .fill(theme::VIEWER_SHADE.alpha(0.7))
            .border(1.0, theme::white(0.18))
            .items_center()
    };
    let small = |key: &'static str, label: &str, icon: Icon| {
        ui::plain_button(key, label)
            .size(34.0, 30.0)
            .hover_fill(theme::white(0.12))
            .child(icon.el(18.0, theme::white(0.85)))
    };
    let slider = el()
        .key("viewer-zoom")
        // The buttons beside it do the same.
        .a11y_hidden()
        .size(56.0, 30.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let room = self::room(s);
            let ui = &mut s.messages.viewer;
            let part = ((drag.x - 6.0) / (drag.w - 12.0).max(1.0)).clamp(0.0, 1.0);
            let least = ui.least(room);
            ui.zoom_to(least + part * (MOST_ZOOM - least), [0.0; 2], room);
            tx.instant();
        })
        .child(
            el().w_full()
                .h(2.0)
                .radius(1.0)
                .fill(theme::white(0.35))
                .child(el().size(12.0, 12.0).radius(6.0).fill(theme::link()).pin(
                    Some(part * 44.0),
                    Some(-5.0),
                    None,
                    None,
                )),
        );
    let mut out = vec![
        bar("turn-bar").child(small("viewer-turn", "Rotate", Icon::Retry).on_press(turn)),
        bar("zoom-bar")
            .ml(8.0)
            .child(small("zoom-out", "Zoom out", Icon::Minus).on_press(
                |s: &mut State, tx: &mut Tx| {
                    zoom(s, tx, |ui, room| ui.by_step(false, [0.0; 2], room));
                },
            ))
            .children((room[0] > SHORT).then_some(slider))
            .child(small("zoom-in", "Zoom in", Icon::Plus).on_press(
                |s: &mut State, tx: &mut Tx| {
                    zoom(s, tx, |ui, room| ui.by_step(true, [0.0; 2], room));
                },
            )),
    ];
    if ui.is_zoomed(room) {
        let all = small("zoom-fit", "Reset zoom", Icon::Shrink);
        out.push(
            bar("fit-bar")
                .ml(8.0)
                .child(all.on_press(|s: &mut State, tx: &mut Tx| {
                    zoom(s, tx, |ui, room| ui.zoom_to(0.0, [0.0; 2], room));
                })),
        );
    }
    out
}

/// A video with its first frame until it plays.
fn video(s: &State, shot: &Shot, film: &File) -> El {
    let size = film.video_size().map(|side| side as f32);
    let room = self::room(s);
    let fit = ((room[0] - FREE[0]) / size[0]).min((room[1] - 2.0 * FOOTER) / size[1]);
    let mut screen = el().size(size[0] * fit, size[1] * fit);
    screen = match s.messages.media.player(&film.id) {
        Some(player) => screen.video(player, SurfaceFit::Fit),
        None => match s.pictures.get(shot.small()) {
            Some(frame) => screen.pixels_fit(frame.pixels(), SurfaceFit::Fit),
            None => screen,
        },
    };
    let (ts, played) = (shot.ts.unwrap_or(Ts::ZERO), film.clone());
    el().key("stage")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .cursor(Cursor::Pointer)
        .child(screen)
        .on_press(move |s: &mut State| play(s, ts, &played))
}

fn footer(s: &State, shot: &Shot) -> El {
    let ui = &s.messages.viewer;
    let mut out = row()
        .key("viewer-tools")
        .role("toolbar")
        .label("Media controls")
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(FOOTER)
        .px(12.0)
        .items_center();
    out = match shot.video() {
        Some(film) => {
            let (ts, played) = (shot.ts.unwrap_or(Ts::ZERO), film.clone());
            out.child(
                media::clock(s, film)
                    .key("viewer-play")
                    .role("button")
                    .label("Play or pause")
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State| play(s, ts, &played)),
            )
            .child(
                media::controls(s, film, "viewer", f32::INFINITY)
                    .px(12.0)
                    .grow(1.0)
                    .shrink(),
            )
        }
        None => out.children(zoom_bar(s)).child(spacer()),
    };
    let url = shot.url().to_owned();
    let out = out
        .gap(0.0)
        .child(tool("viewer-save", "Download", Icon::Download).on_press(save));
    let out = match &ui.place {
        Some(_) => {
            let label = match ui.side {
                Some(_) => "Hide thread",
                None => "Show thread",
            };
            out.child(
                tool("viewer-side", label, Icon::Pane)
                    .ml(12.0)
                    .on_press(toggle_side),
            )
        }
        None => out,
    };
    out.child(
        tool("viewer-browser", "Open in browser", Icon::NewWindow)
            .ml(12.0)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
    )
    .child(
        tool("viewer-more", "More actions", Icon::Dots)
            .ml(12.0)
            .on_press(more),
    )
}

/// The button at one side that shows the picture before or after.
fn arrow(back: bool) -> El {
    let (key, label, icon) = if back {
        ("previous", "Previous", Icon::ArrowLeft)
    } else {
        ("next", "Next", Icon::ArrowRight)
    };
    let (start, end) = if back {
        (Some(24.0), None)
    } else {
        (None, Some(24.0))
    };
    let button = ui::plain_button(key, label)
        .size(40.0, 40.0)
        .radius(20.0)
        .fill(theme::VIEWER_SHADE.alpha(0.8))
        .border(1.0, theme::white(0.2))
        .hover_fill(theme::VIEWER_SHADE)
        .child(icon.el(20.0, theme::white(1.0)))
        .on_press(move |s: &mut State| step(s, back));
    // Only the button takes presses, and not the strip that puts it in the middle.
    el().pin(start, Some(0.0), end, Some(0.0))
        .center()
        .child(button)
}

fn close_button(color: rune::Color, hover: rune::Color) -> El {
    ui::plain_button("viewer-close", "Close")
        .size(36.0, 36.0)
        .radius(8.0)
        .hover_fill(hover)
        .pin(None, Some(8.0), Some(8.0), None)
        .child(Icon::Close.el(20.0, color))
        .on_press(overlay::close)
}

/// The thread, or what is known about the file.
fn side(s: &State, side: Side, shot: &Shot, cx: &mut Cx<State>) -> El {
    let ui = &s.messages.viewer;
    let tab = |key: &'static str, label: &str, here: bool| {
        let line = el()
            .pin(Some(0.0), None, Some(0.0), Some(-1.0))
            .h(2.0)
            .fill(theme::text());
        el().key(key)
            .role("tab")
            .label(label)
            .focus_selected(here)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h_full()
            .items_center()
            .child(text(label).font(theme::NAME).color(if here {
                theme::text()
            } else {
                theme::muted()
            }))
            .children(here.then_some(line))
    };
    let mut tabs = row()
        .role("tablist")
        .focus_group()
        .w_full()
        .h(50.0)
        .px(20.0)
        .gap(28.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border());
    if ui.place.is_some() {
        let here = side == Side::Thread;
        tabs = tabs.child(tab("viewer-thread", "Thread", here).on_press(view_thread));
    }
    if shot.file().is_some() {
        let here = side == Side::Details;
        tabs = tabs.child(tab("viewer-details", "Details", here).on_press(view_details));
    }
    let body = match (side, &ui.place, shot.file()) {
        (Side::Thread, Some((channel, root)), _) => {
            let spot = beside(channel.clone(), *root);
            // The keys and the boxes of the main card, whatever card the user came from.
            Some(s.draw(false, || thread::body(s, &spot, *root, cx)))
        }
        (Side::Details, _, Some(file)) => Some(details(s, file)),
        _ => None,
    };
    col()
        .key("viewer-side-panel")
        .w(side_width(s))
        .h_full()
        .fill(theme::bg())
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
        .child(tabs)
        .children(body)
        .child(close_button(theme::muted(), theme::hover()))
}

fn details(s: &State, file: &File) -> El {
    let kind = if file.pretty_type.is_empty() {
        file.filetype.to_uppercase()
    } else {
        file.pretty_type.clone()
    };
    let mut lines = vec![
        ("Name", file.name.clone()),
        ("Type", kind),
        ("Size", files::size(file.size)),
    ];
    if file.original_w > 0 {
        let size = format!("{} × {}", file.original_w, file.original_h);
        lines.push(("Dimensions", size));
    }
    let shared = {
        let store = s.store();
        let hours_24 = store.prefs.hours_24;
        message_of(s, &store).map(|message| {
            let by = message.user.clone();
            (by, when::long(message.ts.secs(), hours_24))
        })
    };
    if let Some((by, date)) = shared {
        let by = by.map(|user| s.user_name(&user).to_string());
        lines.push(("Shared by", by.unwrap_or_default()));
        lines.push(("Shared", date));
    }
    lines.push(("Description", file.description.clone()));
    let lines = lines.into_iter().filter(|(_, value)| !value.is_empty());
    let lines = lines.map(|(name, value)| {
        col()
            .w_full()
            .gap(2.0)
            .child(text(name).font(theme::LABEL).color(theme::muted()))
            .child(
                text(value)
                    .font(theme::PREFS)
                    .color(theme::body())
                    .w_full()
                    .wrap()
                    .selectable(true),
            )
    });
    col()
        .key("viewer-details-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .padding(20.0)
        .gap(16.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(files::tile(file))
                .child(
                    text(file.label().to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .shrink()
                        .truncate(),
                ),
        )
        .children(lines)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.messages.viewer;
    let Some(shot) = &ui.now else {
        return el();
    };
    let all = queue(s);
    let at = all.iter().position(|other| other.is(shot)).unwrap_or(0);
    // The place behind the next picture is ready when the reader goes there.
    for other in [at.checked_sub(1), Some(at + 1)].into_iter().flatten() {
        if let Some(other) = all.get(other) {
            let _ = s.pictures.haze(other.small());
        }
    }
    let stage = match shot.video() {
        Some(film) => video(s, shot, film),
        None => picture(s, shot),
    };
    let main = el()
        .key("viewer-main")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h_full()
        .clip_soft(0.0)
        .child(backdrop(s, shot))
        .child(shade(true))
        .child(shade(false))
        .child(stage)
        .child(header(s, shot))
        .child(footer(s, shot))
        .children((at > 0).then(|| arrow(true)))
        .children((at + 1 < all.len()).then(|| arrow(false)));
    let main = if ui.side.is_none() {
        let white = theme::white(0.12);
        main.child(close_button(theme::white(0.9), white))
    } else {
        main
    };
    let panel = row()
        .key("viewer")
        .role("dialog")
        .label(format!("Media viewer, {}", shot.title()))
        .focusable(true)
        .no_focus_ring()
        .w_full()
        .h_full()
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::white(0.13))
        .on_key(on_key)
        .on_press(|_: &mut State| {})
        .child(main)
        .children(ui.side.map(|open| side(s, open, shot, cx)));
    el().key("viewer-scrim")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .px(EDGE)
        .pt(TOP)
        .pb(EDGE)
        .fill(theme::scrim())
        .on_press(overlay::close)
        .child(panel)
}

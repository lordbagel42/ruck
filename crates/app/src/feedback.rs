//! Reports a bug from inside the app: the user points at what is wrong and says why. The report
//! takes the last seconds of [`trace`] and a snapshot of the app with it, from the moment when the
//! user clicked the first part.

use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use rune::{
    ClipboardContent, Cursor, Cx, El, ElementInfo, FramePixels, ImageLimits, Mods, Picked, Pixels,
    PointerEvent, SurfaceFit, TextEdit, Tx, col, el, row, spacer, text, text_input,
};
use taut_slack::engine::Source;
use taut_slack::trace::{self, Element, Entry, Report, Snapshot, What};
use taut_slack::{otel, privacy};

use crate::composer::upload::{self, Attached};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{huddle, icons::Icon, overlay, settings, spelling, theme, update};

/// The layer over the app. Nothing under this key is ever picked.
const LAYER: &str = "feedback";
/// So long the form waits for the picture of the window. Without a screen none comes.
const PATIENCE: f64 = 0.5;
const WIDTH: f32 = 364.0;
/// The height next to a part that is enough for the card. Its middle scrolls when it is taller.
const ROOM: f32 = 400.0;
/// So many pictures of their own the user can add.
const MOST_PICTURES: usize = 5;
/// The longest side of each picture when several become one. The next one is for when the whole is
/// larger than the server takes.
const SIDES: [u32; 3] = [2560, 1280, 640];
/// The space between two pictures that became one, in pixels.
const GAP: usize = 16;

#[derive(Default)]
pub struct Ui {
    form: Option<Form>,
    /// What the user wrote. It stays when they close the form before they send it.
    words: TextEdit,
    /// Pictures that the user pasted. They stay as the words do.
    pasted: Vec<Attached>,
}

struct Form {
    /// Whether it lies over the huddle's window, and not over the main one.
    in_huddle: bool,
    /// Made again at the first click on a part, so that it shows the app as it was at that moment.
    report: Report,
    step: Step,
    /// Where the pointer was last.
    at: [f32; 2],
    /// The part under the pointer, while the user picks.
    over: Option<Part>,
    /// The parts that the user chose. None is the whole window.
    parts: Vec<Part>,
    picture: Option<(FramePixels, Pixels)>,
    /// Whether the picture goes with the report. It can show messages, so the user decides.
    attach: bool,
    /// Whether the form lists what it sends.
    lists: bool,
    answer: Option<Receiver<Result<String, String>>>,
    error: Option<String>,
    /// The user asks for something new, and nothing is wrong.
    is_request: bool,
    /// All parts as they were when the user pressed the keys of [`on_mods`]. The form shows the
    /// picture over the app then, so what closes when the pointer leaves it can still be picked.
    still: Option<Rc<[ElementInfo]>>,
    /// The user holds these keys. When they let go, the choice is over.
    held: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    /// Waits until this time for the picture, and shows nothing that would be in it.
    Picture(f64),
    Pick,
    Write,
}

#[derive(Clone, PartialEq)]
struct Part {
    path: String,
    rect: [f32; 4],
}

/// Whether the form is open in the window where the user is.
pub fn is_open(s: &State) -> bool {
    let form = s.feedback.form.as_ref();
    form.is_some_and(|form| form.in_huddle == overlay::in_huddle(s))
}

pub fn open(s: &mut State, _: &mut Tx) {
    if is_open(s) {
        return;
    }
    s.feedback.form = Some(Form {
        in_huddle: overlay::in_huddle(s),
        report: Report::new(),
        step: Step::Pick,
        at: [0.0; 2],
        over: None,
        parts: Vec::new(),
        picture: None,
        attach: s.prefs.privacy().picture,
        lists: false,
        answer: None,
        error: None,
        is_request: false,
        still: None,
        held: false,
    });
}

/// Opens the form for a wish. It is about no part, so the user can write at once.
pub fn request(s: &mut State, tx: &mut Tx) {
    if is_open(s) {
        return;
    }
    open(s, tx);
    if let Some(form) = &mut s.feedback.form {
        form.is_request = true;
    }
    finish(s, tx.clock(), tx);
}

/// While the user holds Cmd, Shift and Option, the picture of the app stands still and they can
/// pick in it. When they let go, they write about the parts that they chose. Without any, nothing
/// happened.
pub fn on_mods(s: &mut State, mods: Mods, tx: &mut Tx) {
    if s.in_window() {
        return;
    }
    if !(mods.cmd && mods.shift && mods.alt) {
        let Some(form) = &mut s.feedback.form else {
            return;
        };
        if std::mem::take(&mut form.held) && form.step != Step::Write {
            match form.parts.is_empty() {
                true => close(s, tx),
                false => finish(s, tx.clock(), tx),
            }
        }
        return;
    }
    if is_open(s) {
        return;
    }
    open(s, tx);
    if let Some(form) = &mut s.feedback.form {
        form.held = true;
    }
    // There is no picture of the sign-in form.
    if s.engine.is_none() || s.sign_in.open {
        return;
    }
    if let Some(form) = &mut s.feedback.form {
        form.still = Some(Rc::from([]));
    }
    tx.read_elements(|s: &mut State, all, _| {
        let snapshot = snapshot(s, all);
        if let Some(form) = &mut s.feedback.form {
            form.report.snapshot = Some(snapshot);
            form.still = Some(all.into());
        }
    });
    shoot(s, tx.clock(), tx);
}

/// Another key came, so the held ones belong to a longer shortcut.
pub fn on_key(s: &mut State) {
    let form = &mut s.feedback.form;
    form.take_if(|form| form.held && form.step != Step::Write && form.parts.is_empty());
}

/// Takes the picture of the window, without this form in it. `now` is the time of the click.
fn shoot(s: &mut State, now: f64, tx: &mut Tx) {
    // The sign-in form can hold a cookie.
    if s.engine.is_none() || s.sign_in.open {
        write(s, tx);
        return;
    }
    let form = s.feedback.form.as_ref();
    let now = match form.is_some_and(|form| form.in_huddle) {
        // The main window waits, and each window has a clock of its own.
        true => huddle::clock(s),
        false => now,
    };
    let until = now + PATIENCE;
    if let Some(form) = &mut s.feedback.form {
        form.step = Step::Picture(until);
    }
    tx.wake_at(until);
    tx.capture_frame(|s: &mut State, shot, tx| {
        let Some(form) = &mut s.feedback.form else {
            return;
        };
        if let (Step::Picture(_), Ok(shot)) = (form.step, shot) {
            let shown = Pixels::from_shared(shot.width, shot.height, shot.rgba.clone());
            form.picture = Some((shot, shown));
        }
        write(s, tx);
    });
}

/// Lets the user write, once the picture is there or will not come.
fn write(s: &mut State, tx: &mut Tx) {
    if let Some(form) = &mut s.feedback.form
        && form.step != Step::Write
    {
        // This picture came before the choice. Without it the user picks in the app itself.
        if form.still.is_some() && form.step != Step::Pick {
            form.still.take_if(|_| form.picture.is_none());
            form.step = Step::Pick;
            return;
        }
        form.step = Step::Write;
        tx.focus_when_shown("feedback-words", false);
    }
}

pub fn close(s: &mut State, _: &mut Tx) {
    s.feedback.form = None;
}

/// The window under the form is gone. A report that is on its way still tells how it went.
pub fn huddle_closed(s: &mut State) {
    let form = &mut s.feedback.form;
    form.take_if(|form| form.in_huddle && form.answer.is_none());
}

/// Goes on without a picture that does not come, and takes the answer of the server. Returns
/// whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.huddle.live.is_none() {
        huddle_closed(s);
    }
    let Some(form) = &mut s.feedback.form else {
        return false;
    };
    if let Step::Picture(until) = form.step {
        if now >= until {
            write(s, tx);
            return true;
        }
        tx.wake_at(until);
        return false;
    }
    let answer = match form.answer.as_ref().map(Receiver::try_recv) {
        None | Some(Err(TryRecvError::Empty)) => return false,
        Some(Ok(answer)) => answer,
        Some(Err(TryRecvError::Disconnected)) => Err("The report did not go out".into()),
    };
    form.answer = None;
    let what = match form.is_request {
        true => "Feature request",
        false => "Bug report",
    };
    match answer {
        Ok(id) => {
            s.feedback = Ui::default();
            let short: String = id.chars().take(8).collect();
            let copy: overlay::Run = Rc::new(move |_, tx| tx.copy(id.clone()));
            let button = Some(("Copy ID", copy));
            overlay::toast_with(s, format!("{what} {short} sent"), button, tx);
        }
        Err(error) => form.error = Some(error),
    }
    true
}

// ---- what is under the pointer ----

/// The nearest part with a name, without this form itself.
fn nearest(found: &[Picked]) -> Option<Part> {
    let own = |path: &str| path.split('/').any(|key| key == LAYER);
    let mut parts = found.iter().filter(|one| !own(one.path()));
    let part = parts.find(|one| one.key().is_some())?;
    Some(Part {
        path: part.path().to_owned(),
        rect: part.rect(),
    })
}

/// The same in a picture that stands still. Later parts lie over earlier ones.
fn nearest_in(all: &[ElementInfo], [x, y]: [f32; 2]) -> Option<Part> {
    let window = all.first()?.rect;
    let mut found = all.iter().rev().filter(|one| {
        let [left, top, width, height] = one.visible;
        let within = (left..left + width).contains(&x) && (top..top + height).contains(&y);
        within && one.key.is_some() && !one.inert && !one.exiting && one.opacity > 0.0
    });
    // What covers the whole window is a layer that holds others.
    let part = found.find(|one| one.rect != window)?;
    Some(Part {
        path: part.path.clone(),
        rect: part.rect,
    })
}

/// The keys that end in words from outside, such as the name of an emoji or the title of a card.
const OUTSIDE: [&str; 6] = ["cards", "contact", "disconnect", "more", "quick", "run"];

/// The names in a path that say which part it is. Keys also hold IDs, times, addresses and names
/// of people, and none of these pass.
pub fn name(path: &str) -> String {
    let word = |word: &&str| {
        (2..=20).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_lowercase())
    };
    let mut names: Vec<String> = Vec::new();
    for key in path.split('/') {
        let mut words: Vec<_> = key.split('-').take_while(word).collect();
        if words.first().is_some_and(|first| OUTSIDE.contains(first)) {
            words.truncate(1);
        }
        if !words.is_empty() {
            names.push(words.join("-"));
        }
        // An address has slashes of its own, so what follows is still a part of it.
        if key.contains(':') {
            break;
        }
    }
    let from = names.len().saturating_sub(4);
    names[from..].join(" / ")
}

/// Runs `f` in the next frame, if the user still chooses. Rune finds a part by its place in the
/// last picture, and takes the name from the newest tree. News that came in the same frame as the
/// pointer can move the names, so a question that is asked at once can get the name of a neighbour.
fn settled(tx: &mut Tx, f: impl FnOnce(&mut State, &mut Tx) + 'static) {
    // Questions inside an answer wait for the next frame. This answer itself is of no interest.
    tx.element_at(0.0, 0.0, |s: &mut State, _, tx| {
        let form = s.feedback.form.as_ref();
        if form.is_some_and(|form| form.step == Step::Pick) {
            f(s, tx);
        }
    });
}

fn look(s: &mut State, at: PointerEvent, tx: &mut Tx) {
    if let Some(form) = &mut s.feedback.form {
        form.at = [at.window_x, at.window_y];
        if let Some(all) = &form.still {
            form.over = nearest_in(all, form.at);
            return;
        }
        settled(tx, move |_, tx| {
            tx.elements_at(at.window_x, at.window_y, |s: &mut State, found, _| {
                if let Some(form) = &mut s.feedback.form
                    && form.step == Step::Pick
                {
                    form.over = nearest(&found);
                }
            });
        });
    }
}

/// Chooses the part under the pointer. With Shift or the primary shortcut key the user can go on
/// and choose more.
fn pick(s: &mut State, tx: &mut Tx) {
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    // The pointer need not have moved since the form opened.
    if let Some(at) = tx.press_point() {
        form.at = [at.window_x, at.window_y];
    }
    let [x, y] = form.at;
    // The clock of an answer such as the one below stands at zero.
    let (now, mods) = (tx.clock(), tx.mods());
    let more = mods.shift || mods.cmd;
    if let Some(all) = &form.still {
        let part = nearest_in(all, form.at);
        return choose(s, part, more, now, tx);
    }
    settled(tx, move |_, tx| {
        tx.elements_at(x, y, move |s: &mut State, found, tx| {
            choose(s, nearest(&found), more, now, tx);
        });
    });
}

fn choose(s: &mut State, part: Option<Part>, more: bool, now: f64, tx: &mut Tx) {
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    let known = |one: &Part| part.as_ref().is_some_and(|part| part.path == one.path);
    let known = form.parts.iter().position(known);
    if form.parts.is_empty() && form.still.is_none() {
        form.report = Report::new();
    }
    match (known, part) {
        (Some(at), _) if more => drop(form.parts.remove(at)),
        (None, Some(part)) => form.parts.push(part),
        _ => {}
    }
    if !more {
        finish(s, now, tx);
    }
}

fn whole(s: &mut State, tx: &mut Tx) {
    if let Some(form) = &mut s.feedback.form {
        if form.still.is_none() {
            form.report = Report::new();
        }
        form.parts.clear();
    }
    go_on(s, tx);
}

fn go_on(_: &mut State, tx: &mut Tx) {
    let now = tx.clock();
    settled(tx, move |s, tx| finish(s, now, tx));
}

/// Takes the state of the app with the parts that the user chose, then lets them write.
fn finish(s: &mut State, now: f64, tx: &mut Tx) {
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    form.error = None;
    form.over = None;
    if let Some(all) = form.still.clone() {
        describe(form, &all);
        return write(s, tx);
    }
    form.picture = None;
    tx.read_elements(move |s: &mut State, all, _| {
        let snapshot = snapshot(s, all);
        if let Some(form) = &mut s.feedback.form {
            form.report.snapshot = Some(snapshot);
            describe(form, all);
        }
    });
    shoot(s, now, tx);
}

/// Puts the parts that the user chose into the report. Only `all` knows their roles and how large
/// the window is.
fn describe(form: &mut Form, all: &[ElementInfo]) {
    let window = all
        .first()
        .map_or([0.0; 2], |root| [root.rect[2], root.rect[3]]);
    let mut elements = form.parts.iter().map(|part| {
        let role = all.iter().find(|one| one.path == part.path);
        Element {
            role: role.map_or("", |one| one.role).to_owned(),
            name: name(&part.path),
            bounds: part.rect,
            window,
            more: Vec::new(),
        }
    });
    form.report.element = elements.next().map(|first| Element {
        more: elements.collect(),
        ..first
    });
}

fn snapshot(s: &State, all: &[ElementInfo]) -> Snapshot {
    let shown = |one: &&ElementInfo| {
        let own = one.path.split('/').any(|key| key == LAYER);
        one.key.is_some() && !own && one.visible[2] > 0.0 && one.visible[3] > 0.0
    };
    let all = if s.prefs.privacy().layout() { all } else { &[] };
    let parts = all.iter().filter(shown).map(|one| trace::Part {
        role: one.role,
        name: name(&one.path),
        bounds: one.rect,
        focused: one.focused,
        disabled: one.disabled,
        cut: one.text_cut,
    });
    Snapshot {
        build: update::version(),
        window_focused: s.window_focused,
        offline: s.link.offline,
        light: theme::is_light(),
        zoom: s.prefs.zoom,
        simple: s.prefs.simple,
        parts: parts.collect(),
    }
}

// ---- pictures of the user ----

/// Adds the pictures of the clipboard. Returns whether it had any.
fn paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx) -> bool {
    let mut found: Vec<_> = content.files().iter().map(|p| upload::of_path(p)).collect();
    // Programs that copy text can add a picture of it.
    if let Some(image) = content.image()
        && found.is_empty()
        && content.text().trim().is_empty()
    {
        found.push(("image.png".into(), Source::Bytes(Arc::from(image.png()))));
    }
    let found = found.into_iter();
    let found: Vec<_> = found
        .map(|(name, source)| upload::made(s, name, source))
        .filter(Attached::is_picture)
        .collect();
    if found.is_empty() {
        return false;
    }
    let pasted = &mut s.feedback.pasted;
    pasted.extend(found);
    if pasted.len() > MOST_PICTURES {
        pasted.truncate(MOST_PICTURES);
        s.toast(format!("You can add up to {MOST_PICTURES} pictures"), tx);
    }
    true
}

/// Makes one PNG for the server, which keeps one picture of a report. Several lie below each other.
fn pack(shot: Option<FramePixels>, pasted: Vec<Source>) -> Result<Option<Vec<u8>>, String> {
    let mut all: Vec<Arc<[u8]>> = Vec::new();
    all.extend(shot.and_then(|shot| shot.to_png()).map(Arc::from));
    for source in pasted {
        all.push(match source {
            Source::Bytes(bytes) => bytes,
            Source::Path(path) => std::fs::read(path)
                .map_err(|error| format!("A picture cannot be read: {error}"))?
                .into(),
            // Only these two come from the clipboard.
            _ => continue,
        });
    }
    match &all[..] {
        [] => return Ok(None),
        [one] if one.starts_with(b"\x89PNG") && one.len() <= trace::LARGEST => {
            return Ok(Some(one.to_vec()));
        }
        _ => {}
    }
    let runtime = tokio::runtime::Builder::new_current_thread().build();
    let runtime = runtime.map_err(|error| error.to_string())?;
    for side in SIDES {
        let mut pictures = Vec::new();
        for bytes in &all {
            let picture = rune::decode_rgba_scaled(bytes.clone(), side, ImageLimits::new());
            let picture = runtime.block_on(picture);
            pictures.push(picture.map_err(|error| format!("A picture cannot be read: {error}"))?);
        }
        let png = stack(&pictures).to_png();
        if let Some(png) = png.filter(|png| png.len() <= trace::LARGEST) {
            return Ok(Some(png));
        }
    }
    Err("The pictures are too large".into())
}

/// Puts pictures of RGBA below each other, on grey.
fn stack(pictures: &[(u32, u32, Vec<u8>)]) -> FramePixels {
    let width = pictures.iter().map(|one| one.0).max().unwrap_or(0);
    let line = width as usize * 4;
    let mut rgba = Vec::new();
    for (at, (own, _, pixels)) in pictures.iter().enumerate() {
        if at > 0 {
            rgba.resize(rgba.len() + GAP * line, 0x80);
        }
        for row in pixels.chunks_exact((*own as usize * 4).max(1)) {
            let end = rgba.len() + line;
            rgba.extend_from_slice(row);
            rgba.resize(end, 0x80);
        }
    }
    FramePixels {
        width,
        height: (rgba.len() / line.max(1)) as u32,
        scale: 1.0,
        rgba: rgba.into(),
    }
}

// ---- sending ----

fn send(s: &mut State, _: &mut Tx) {
    let server = trace::server(s.engine.as_ref().map(|engine| engine.client()));
    let words = s.feedback.words.text.trim().to_owned();
    let pasted: Vec<_> = s.feedback.pasted.iter().map(|p| p.source.clone()).collect();
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    if words.is_empty() || form.answer.is_some() {
        return;
    }
    form.error = None;
    match form.is_request {
        true => form.report.describe(&format!("Feature request: {words}")),
        false => form.report.describe(&words),
    }
    if s.prefs.report_key.is_empty() {
        s.prefs.report_key = trace::key();
    }
    let key = s.prefs.report_key.clone();
    // The same report again keeps its ID, so the server can tell that it is one.
    let report = form.report.clone();
    let picture = form.picture.as_ref().filter(|_| form.attach);
    let picture = picture.map(|(shot, _)| shot.clone());
    let (sender, answer) = channel();
    form.answer = Some(answer);
    let waker = s.waker.clone();
    // To pack a large picture takes longer than a frame.
    std::thread::spawn(move || {
        let done = move |answer| {
            // The user can close the form first.
            let _ = sender.send(answer);
            if let Some(waker) = waker {
                waker();
            }
        };
        match pack(picture, pasted) {
            Ok(png) => report.send(server, key, png, done),
            Err(error) => done(Err(error)),
        }
    });
}

// ---- the view ----

/// The button in the top bar, and in the title of the huddle's window.
pub fn button(s: &State) -> El {
    crate::chrome::small_button(s, "report-bug", "Report a bug in Ruck", Icon::Bug)
        .help_keys([crate::keys::name("Shift+B")])
        .on_press(open)
}

/// The button beside it.
pub fn request_button(s: &State) -> El {
    crate::chrome::small_button(
        s,
        "request-feature",
        "Request a feature in Ruck",
        Icon::Bulb,
    )
    .on_press(request)
}

/// Lies over everything else, also over an open dialog, because that can be what is wrong.
pub fn view(s: &State, cx: &Cx<State>) -> Option<El> {
    let form = s.feedback.form.as_ref()?;
    if form.in_huddle != huddle::is_window(s, cx) {
        return None;
    }
    let layer = el()
        .key(LAYER)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .role("dialog")
        .label(title(form))
        .modal_tx(false, close)
        .hit();
    let marks = form.parts.iter().chain(&form.over).enumerate();
    let marks = marks.map(|(at, part)| {
        let [x, y, w, h] = part.rect;
        el().key(format!("feedback-mark-{at}"))
            .inert()
            .pin(Some(x), Some(y), None, None)
            .size(w, h)
            .radius(4.0)
            .border(2.0, theme::link())
            .fill(theme::link().alpha(0.12))
    });
    let still = form.picture.as_ref().filter(|_| form.still.is_some());
    let still = still.map(|(_, shown)| {
        el().key("feedback-still")
            .inert()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(shown, SurfaceFit::Fit)
    });
    let layer = layer.children(still);
    match form.step {
        Step::Picture(_) => None,
        Step::Pick => Some(
            layer
                .cursor(Cursor::Crosshair)
                .on_pointer_move_local(look)
                .on_press(pick)
                .children(marks)
                .child(guide(form)),
        ),
        Step::Write => {
            let card = card(s, form);
            let part = form.parts.last().map(|part| part.rect);
            Some(
                layer
                    .on_paste_content(|s: &mut State, content, tx: &mut Tx| {
                        paste(s, content, tx);
                    })
                    .children(marks)
                    .child(placed(card, part, cx.window_size())),
            )
        }
    }
}

/// Puts the card below or above the part. The side does not depend on the height of the card, so
/// the card stays there when a picture makes it taller.
fn placed(card: El, part: Option<[f32; 4]>, (width, height): (f32, f32)) -> El {
    let Some([x, y, _, h]) = part else {
        let card = card.pin(None, None, Some(24.0), Some(24.0));
        return card.max_h(height - 48.0);
    };
    let left = Some(x.min(width - WIDTH - 8.0).max(8.0));
    let (above, below) = (y - 16.0, height - y - h - 16.0);
    if below >= ROOM {
        card.pin(left, Some(y + h + 8.0), None, None).max_h(below)
    } else if above >= ROOM {
        let card = card.pin(left, None, None, Some(height - y + 8.0));
        card.max_h(above)
    } else {
        // The part is large, or the window is small.
        let card = card.pin(left, None, None, Some(8.0));
        card.max_h(height - 16.0)
    }
}

fn guide(form: &Form) -> El {
    let chosen = form.parts.len();
    // The buttons of a huddle stay free, because its window is small.
    let low = match form.in_huddle {
        true => huddle::TOOLBAR + 12.0,
        false => 24.0,
    };
    let words = match chosen {
        0 if form.held => "Click what is wrong, or let go of the keys to stop".to_owned(),
        _ if form.held => format!(
            "{} chosen. Let go of the keys to go on",
            ui::count(chosen, "part")
        ),
        0 => {
            let key = if crate::keys::MAC { "⌘" } else { "Ctrl" };
            format!("Click what is wrong, or hold Shift or {key} to choose several parts")
        }
        _ => format!("{} chosen", ui::count(chosen, "part")),
    };
    let next = match chosen {
        0 => ui::small_button("feedback-whole", "Whole window", Look::Plain).on_press(whole),
        _ => ui::small_button("feedback-next", "Continue", Look::Primary).on_press(go_on),
    };
    let bar = ui::surface(row())
        .key("feedback-guide")
        .shrink()
        .cursor(Cursor::Default)
        .hit()
        .pl(16.0)
        .pr(8.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(
            text(words)
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .shrink()
                .wrap()
                .mr(8.0),
        )
        .child(next)
        .child(ui::icon_button("feedback-close", "Close", Icon::Close).on_press(close));
    row()
        .pin(Some(8.0), None, Some(8.0), Some(low))
        .justify_center()
        .child(bar)
}

fn title(form: &Form) -> &'static str {
    match form.is_request {
        true => "Request a feature",
        false => "Report a bug",
    }
}

fn card(s: &State, form: &Form) -> El {
    let sending = form.answer.is_some();
    let words = &s.feedback.words;
    let (ask, hint) = match form.is_request {
        true => ("What do you want?", "What do you want Ruck to do?"),
        false => ("What is wrong?", "What is wrong, and what did you expect?"),
    };
    let input = text_input(words, theme::BODY)
        .key("feedback-words")
        .label(ask)
        .placeholder(hint, theme::muted())
        .color(theme::text())
        .return_inserts_newline(true)
        .on_submit(send)
        .on_input_paste(paste)
        .max_len(trace::LONGEST)
        .w_full()
        .min_h(90.0)
        .px(12.0)
        .py(8.0);
    let input = spelling::field(s, input, words, |s| Some(&mut s.feedback.words));
    // A field grows with its text, and this is what scrolls when it is long.
    let input = ui::scroller("feedback-text")
        .min_h(90.0)
        .max_h(200.0)
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(2.0, 0.0, theme::link())
        .child(input);
    let mut places: Vec<_> = form.parts.iter().map(|part| name(&part.path)).collect();
    places.retain(|name| !name.is_empty());
    if places.is_empty() {
        places.push("Whole window".into());
    }
    let small = |words: String| text(words).font(theme::LABEL).color(theme::muted());
    let about = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            col()
                .shrink()
                .gap(2.0)
                .children(places.into_iter().map(|place| small(place).truncate())),
        )
        .child(ui::link("feedback-again", "Change").on_press(again));
    let entries = &form.report.context.entries;
    let layout = s.prefs.privacy().layout();
    let sent = col()
        .w_full()
        .gap(2.0)
        .items_start()
        .child(small(summary(entries, layout)).wrap())
        .children((!entries.is_empty()).then(|| {
            let label = match form.lists {
                true => "Hide details",
                false => "Show details",
            };
            ui::link("feedback-list", label).on_press(|s: &mut State| {
                if let Some(form) = &mut s.feedback.form {
                    form.lists = !form.lists;
                }
            })
        }));
    let list = form.lists.then(|| {
        ui::scroller("feedback-entries")
            .w_full()
            .max_h(140.0)
            .padding(8.0)
            .radius(6.0)
            .fill(theme::surface())
            .children(entries.iter().rev().map(|entry| {
                text(line(entry, form.report.context.to))
                    .font(theme::SMALL)
                    .color(theme::muted())
                    .wrap()
            }))
    });
    let picture = form.picture.as_ref().map(|(shot, shown)| {
        let note = "It shows everything in the window, also private messages.";
        let option = settings::option(
            "feedback-attach",
            "Attach a screenshot",
            note,
            form.attach,
            false,
        );
        let height = 332.0 * shot.height as f32 / shot.width.max(1) as f32;
        let preview = el()
            .key("feedback-picture")
            .label("The screenshot")
            .w_full()
            .h(height.min(180.0))
            .radius(6.0)
            .border(1.0, theme::border())
            .pixels_fit(shown, SurfaceFit::Fit);
        col()
            .w_full()
            .gap(4.0)
            .child(option.on_press(|s: &mut State| {
                if let Some(form) = &mut s.feedback.form {
                    form.attach = !form.attach;
                }
            }))
            .children(form.attach.then_some(preview))
    });
    let pasted = &s.feedback.pasted;
    let pasted = match pasted.is_empty() {
        true => small(
            "Missing a feature or comparing behavior? Please paste a screenshot from Slack’s desktop or web app into the description. Hide private details first.".into(),
        ).w_full().wrap(),
        false => row()
            .key("feedback-pasted")
            .w_full()
            // The crosses stand out over the pictures.
            .pt(6.0)
            .gap(12.0)
            .flex_wrap()
            .children(pasted.iter().map(|file| {
                let id = file.id;
                let gone = move |s: &mut State, _: &mut Tx| {
                    s.feedback.pasted.retain(|file| file.id != id);
                };
                let card = upload::tile(s, file, 56.0);
                upload::frame(format!("feedback-pasted-{id}"), &file.name, card, gone)
            })),
    };
    let label = match (sending, &form.error) {
        (true, _) => "Sending…",
        (_, Some(_)) => "Try again",
        _ => "Send",
    };
    let ok = ui::small_button("feedback-send", label, Look::Primary);
    let ok = match sending || words.text.trim().is_empty() {
        true => ui::off(ok),
        false => ok.on_press(send),
    };
    ui::surface(col())
        .key("feedback-card")
        .cursor(Cursor::Default)
        .hit()
        .w(WIDTH)
        .min_h(0.0)
        .padding(16.0)
        .gap(12.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(title(form))
                        .role("heading")
                        .font(theme::TITLE)
                        .color(theme::text()),
                )
                .child(spacer())
                .child(ui::icon_button("feedback-close", "Close", Icon::Close).on_press(close)),
        )
        .child(input)
        .child(
            ui::scroller("feedback-body")
                .w_full()
                .shrink()
                .min_h(0.0)
                .gap(12.0)
                .child(about)
                .children(form.is_request.then(|| {
                    small("Request missing Slack features or improvements for everyone. For a team rule like tagging deadlines, try Preferences → Plugins → New Plugin.".into())
                        .w_full()
                        .wrap()
                }))
                .child(pasted)
                .children(picture)
                .child(sent)
                .children(list),
        )
        .children(form.error.as_deref().map(ui::alert))
        .child(row().w_full().child(spacer()).child(ok))
}

fn again(s: &mut State) {
    if let Some(form) = s
        .feedback
        .form
        .as_mut()
        .filter(|form| form.answer.is_none())
    {
        form.step = Step::Pick;
        form.parts.clear();
    }
}

fn summary(entries: &[Entry], layout: bool) -> String {
    let count = |fits: fn(&What) -> bool| entries.iter().filter(|one| fits(&one.what)).count();
    let requests = count(|what| matches!(what, What::Request { .. }));
    let inputs = count(|what| matches!(what, What::Click { .. } | What::Key { .. }));
    let others = entries.len() - requests - inputs;
    let layout = if layout {
        " and the layout at your click"
    } else {
        ""
    };
    format!(
        "Sends the last {} ({}, {inputs} of your clicks and keys, and {}){layout}, {}.",
        settings::span(privacy::recent().as_secs()),
        ui::count(requests, "request"),
        ui::count(others, "other event"),
        match otel::has_contents() {
            true => "with the messages and names in them",
            false => "without messages or names",
        },
    )
}

/// An entry as the user reads it, with how long before the report it was.
fn line(entry: &Entry, to: i64) -> String {
    let ago = (to - entry.at).max(0) as f64 / 1000.0;
    let what = match &entry.what {
        What::Request {
            method,
            status,
            code,
            ms,
            ..
        } => {
            let status = status.map_or("no answer".to_owned(), |status| status.to_string());
            let code = code
                .as_ref()
                .map_or(String::new(), |code| format!(" {code}"));
            format!("{method}: {status}{code}, {ms} ms")
        }
        What::Problem { what, code } => format!("{what}: {code}"),
        What::Page(page) => format!("page {}", page.view),
        What::Error { source, place } => format!("{source} error at {place}"),
        What::Measure { name, value } => format!("{name}: {value:.1}"),
        What::Dialog { name: Some(name) } => format!("window {name} opened"),
        What::Dialog { name: None } => "window closed".to_owned(),
        What::Window { focused, size } => {
            let [width, height] = size;
            let focus = if *focused { "in use" } else { "not in use" };
            format!("Ruck {focus}, {width} × {height}")
        }
        What::Click {
            button, part, with, ..
        } => format!("{with}{button} click on {part}"),
        What::Key { keys, .. } => format!("key {keys}"),
        What::Step { feature, step } => format!("{feature}: {step}"),
    };
    let times = match entry.times {
        1 => String::new(),
        times => format!(", {times} times"),
    };
    format!("−{ago:.1} s  {what}{times}")
}

// ---- scenes ----

/// The form on the search field, for a snapshot.
pub fn scene(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.feedback.words = TextEdit::new("The search field keeps my last search after I leave it.");
    scene_with(s, &[("top-search", [359.0, 6.0, 592.0, 28.0])], tx);
}

/// The form for a wish, for a snapshot.
pub fn scene_request(s: &mut State, tx: &mut Tx) {
    s.feedback.words = TextEdit::new("Let me sort the sidebar by color.");
    request(s, tx);
    write(s, tx);
}

/// The same with two parts and pictures of the user.
pub fn scene_many(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.feedback.words = TextEdit::new("These two have different heights.");
    for color in [[224, 30, 90, 255], [46, 182, 125, 255]] {
        let image = rune::ClipboardImage::from_rgba(80, 60, &color.repeat(80 * 60));
        let content = ClipboardContent::new("").with_image(image.expect("it has a size"));
        paste(s, &content, tx);
    }
    let search = ("top-search", [359.0, 6.0, 592.0, 28.0]);
    scene_with(s, &[search, ("report-bug", [1212.0, 6.0, 30.0, 28.0])], tx);
}

/// The form about the whole window, for a snapshot.
pub fn scene_whole(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.feedback.words = TextEdit::new("The camera does not start.");
    scene_with(s, &[], tx);
}

fn scene_with(s: &mut State, parts: &[(&str, [f32; 4])], tx: &mut Tx) {
    // Nothing is drawn yet, so no part can be found.
    if let Some(form) = &mut s.feedback.form {
        let parts = parts.iter().map(|(key, rect)| Part {
            path: format!("root/shell/top-bar/{key}"),
            rect: *rect,
        });
        form.parts = parts.collect();
    }
    finish(s, tx.clock(), tx);
    write(s, tx);
}

/// The name of the part that the user chose, once they can write.
#[cfg(test)]
pub fn picked(s: &State) -> Option<&str> {
    let form = s.feedback.form.as_ref()?;
    let element = form.report.element.as_ref()?;
    (form.step == Step::Write).then_some(&*element.name)
}

#[cfg(test)]
mod tests {
    use rune::{Key, PhysicalInput};

    use super::*;
    use crate::testing::Window;

    #[test]
    fn a_name_has_nothing_that_belongs_to_the_user() {
        let cases = [
            (
                "root/shell/top-bar/top-search",
                "root / shell / top-bar / top-search",
            ),
            ("root/panes/channel-C0001GENERAL", "root / panes / channel"),
            ("root/rows/1797950126.658000/time", "root / rows / time"),
            (
                "root/preview-https://intra.example/salary/list",
                "root / preview",
            ),
            ("root/person-Orpheus Dino", "root / person"),
            ("root/quick-orpheus", "root / quick"),
        ];
        for (path, wanted) in cases {
            assert_eq!(name(path), wanted, "{path}");
        }
    }

    /// Opens the form with the keys and waits until the user can pick.
    fn opened() -> Window {
        let mut window = Window::new();
        window.run(open);
        window.until("the user can pick", |s| {
            s.feedback
                .form
                .as_ref()
                .is_some_and(|f| f.step == Step::Pick)
        });
        window
    }

    #[test]
    fn a_picked_part_and_the_words_reach_the_server() {
        let mut window = opened();
        // This happens after the form opened, but before the click.
        let name = "before_the_click";
        trace::note(What::Measure { name, value: 1.0 });
        let (x, y) = window.rt.find("top-search").expect("it shows");
        window.rt.pointer_move(x, y);
        window.frame();
        window.rt.pointer_down(x, y);
        window.rt.pointer_up(x, y);
        window.until("the part is known", |s| {
            let form = s.feedback.form.as_ref();
            form.is_some_and(|form| form.report.element.is_some() && form.step == Step::Write)
        });
        let form = window.rt.state.feedback.form.as_ref().expect("it is open");
        let element = form.report.element.as_ref().expect("a part");
        assert!(element.name.ends_with("top-search"), "{}", element.name);
        assert_eq!(element.window, [1280.0, 800.0]);
        assert!(!form.attach, "the user did not ask for a picture");
        let (id, report) = (form.report.id.clone(), form.report.clone());
        window.write("It is broken");
        // The first try finds no server.
        let (sender, answer) = channel();
        report.send(
            "http://127.0.0.1:1".into(),
            trace::key(),
            None,
            move |answer| {
                sender.send(answer).expect("the test waits");
            },
        );
        window
            .rt
            .state
            .feedback
            .form
            .as_mut()
            .expect("it is open")
            .answer = Some(answer);
        window.until("the form says that it failed", |s| {
            s.feedback
                .form
                .as_ref()
                .is_some_and(|form| form.error.is_some())
        });
        window.click("feedback-send");
        window.until("the report is out", |s| !is_open(s));
        assert!(overlay::news(&window.rt.state).contains("sent"));
        let reports = window.rt.state.mock.as_ref().expect("a mock").reports();
        let [(report, picture)] = &reports[..] else {
            panic!("{} reports", reports.len());
        };
        assert_eq!(report["id"], id);
        // The server starts an agent only for a device that it knows again.
        let key = &window.rt.state.prefs.report_key;
        assert_eq!((report["key"].as_str(), key.len()), (Some(&key[..]), 64));
        assert_eq!(report["description"], "It is broken");
        assert_eq!(report["element"]["role"], "button");
        assert_eq!((&report["screenshot"], picture.len()), (&false.into(), 0));
        let entries = report["context"]["entries"].as_array().expect("a list");
        assert!(entries.iter().any(|entry| entry["kind"] == "request"));
        assert!(
            entries
                .iter()
                .any(|entry| entry["name"] == "before_the_click")
        );
        let parts = report["snapshot"]["parts"].as_array().expect("a list");
        let names: Vec<_> = parts
            .iter()
            .filter_map(|one| one["name"].as_str())
            .collect();
        assert!(names.iter().any(|name| name.ends_with("top-search")));
        assert!(!names.iter().any(|name| name.contains("feedback")));
    }

    fn press(window: &mut Window, key: &str, mods: Mods) {
        let (x, y) = window.rt.find(key).expect("it shows");
        window.rt.physical_input(PhysicalInput::Modifiers(mods));
        window.rt.pointer_move(x, y);
        window.frame();
        window.rt.pointer_down(x, y);
        window.rt.pointer_up(x, y);
        window
            .rt
            .physical_input(PhysicalInput::Modifiers(Mods::NONE));
        window.frame();
        window.frame();
    }

    #[test]
    fn held_keys_stop_the_app_and_keep_what_closes() {
        let mut window = Window::new();
        let all = Mods {
            cmd: true,
            shift: true,
            alt: true,
            ..Mods::NONE
        };
        let let_go = |window: &mut Window| {
            window
                .rt
                .physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
            window.frame();
        };
        let hold = |window: &mut Window| {
            window.rt.physical_input(PhysicalInput::Modifiers(all));
            window.frame();
            // No screen gives a picture here.
            window.run(|s, _| {
                let shot = stack(&[(1, 1, vec![0; 4])]);
                let shown = Pixels::from_shared(1, 1, shot.rgba.clone());
                s.feedback.form.as_mut().expect("it is open").picture = Some((shot, shown));
            });
            window.until("the user can pick", |s| {
                let form = s.feedback.form.as_ref();
                form.is_some_and(|form| form.step == Step::Pick)
            });
        };
        window.click("help");
        window.frame();
        let field = |window: &Window| {
            let mut all = window.rt.elements().into_iter();
            all.find(|one| one.key.as_deref() == Some("help-query"))
        };
        let item = field(&window).expect("the help is open");
        // Without a click, nothing stays.
        hold(&mut window);
        let_go(&mut window);
        assert!(!is_open(&window.rt.state));
        assert!(field(&window).is_some());
        hold(&mut window);
        // The app goes on under the picture.
        window.run(|s, tx| s.open_pane(None, tx));
        assert!(field(&window).is_none());
        let [x, y, width, height] = item.rect;
        window.click_at(x + width / 2.0, y + height / 2.0);
        assert_eq!(picked(&window.rt.state), None);
        let_go(&mut window);
        let part = picked(&window.rt.state).expect("one click is enough");
        assert_eq!(part, name(&item.path));

        // They can also be a part of a longer shortcut.
        window.run(close);
        window.rt.physical_input(PhysicalInput::Modifiers(all));
        window.press_with(Key::Command('c'), all);
        window
            .rt
            .physical_input(PhysicalInput::Modifiers(Mods::NONE));
        window.frame();
        assert!(!is_open(&window.rt.state));
    }

    #[test]
    fn a_report_has_clicks_and_shortcuts_but_not_what_the_user_types() {
        let mut window = Window::new();
        window.click("composer");
        // Together no other test writes them, and all tests share one log.
        for letter in ["ž", "ů", "ř"] {
            window.press(Key::Text(letter.into()));
        }
        let altgr = Mods {
            cmd: true,
            ctrl: true,
            alt: true,
            ..Mods::NONE
        };
        window.press_with(Key::Text("ß".into()), altgr);
        window.click("tab-dms");
        let mods = Mods {
            shift: true,
            ..Mods::CMD
        };
        window.press_with(Key::Command('e'), mods);
        window.press(Key::Function(9));
        let entries = serde_json::to_value(Report::new().context.entries).expect("JSON");
        let all = entries.as_array().expect("a list");
        let has = |fits: &dyn Fn(&serde_json::Value) -> bool| all.iter().any(fits);
        assert!(has(&|one| one["kind"] == "click"
            && one["button"] == "primary"
            && one["part"]
                .as_str()
                .is_some_and(|it| it.ends_with("tab-dms"))));
        let command = if crate::keys::MAC { "Cmd" } else { "Ctrl" };
        assert!(has(&|one| one["keys"] == format!("{command}+Shift+E")));
        assert!(has(&|one| one["keys"] == "F9"));
        let written = entries.to_string();
        for letter in ["ž", "ů", "ř", "Ž", "Ů", "Ř", "ß"] {
            assert!(!written.contains(letter), "{letter} is in {written}");
        }
    }

    #[test]
    fn a_wish_says_so_and_needs_no_part() {
        let mut window = Window::new();
        window.click("request-feature");
        window.until("the user can write", |s| {
            let form = s.feedback.form.as_ref();
            form.is_some_and(|form| form.step == Step::Write)
        });
        window.frame();
        window.write("Sort by color");
        window.click("feedback-send");
        window.until("the wish is out", |s| !is_open(s));
        let reports = window.rt.state.mock.as_ref().expect("a mock").reports();
        let words = &reports[0].0["description"];
        assert_eq!(words, "Feature request: Sort by color");
    }

    #[test]
    fn several_parts_and_pasted_pictures_reach_the_server() {
        let mut window = opened();
        press(&mut window, "top-search", Mods::SHIFT);
        press(&mut window, "report-bug", Mods::CMD);
        press(&mut window, "tab-home", Mods::CMD);
        // Again takes it out.
        press(&mut window, "report-bug", Mods::CMD);
        let form = window.rt.state.feedback.form.as_ref();
        assert!(form.is_some_and(|form| form.step == Step::Pick && form.parts.len() == 2));
        // A click without a key is the last one.
        press(&mut window, "report-bug", Mods::NONE);
        window.until("the user can write", |s| {
            let form = s.feedback.form.as_ref();
            form.is_some_and(|form| form.report.element.is_some() && form.step == Step::Write)
        });
        window.frame();
        window.write("They overlap");
        for (width, height, color) in [(4, 2, [255, 0, 0, 255]), (2, 3, [0, 0, 255, 255])] {
            let pixels = color.repeat((width * height) as usize);
            let image = rune::ClipboardImage::from_rgba(width, height, &pixels).expect("a PNG");
            let content = ClipboardContent::new("").with_image(image);
            window.rt.paste_content(content);
            window.frame();
        }
        window.rt.paste(" a lot");
        window.frame();
        assert_eq!(window.rt.state.feedback.words.text, "They overlap a lot");
        window.click("feedback-send");
        window.until("the report is out", |s| !is_open(s));
        let reports = window.rt.state.mock.as_ref().expect("a mock").reports();
        let [(report, picture)] = &reports[..] else {
            panic!("{} reports", reports.len());
        };
        let element = &report["element"];
        let more = element["more"].as_array().expect("a list");
        let all = std::iter::once(element).chain(more);
        let names: Vec<_> = all.filter_map(|one| one["name"].as_str()).collect();
        let ends = ["top-search", "tab-home", "report-bug"];
        assert_eq!(names.len(), ends.len(), "{names:?}");
        for (name, end) in names.iter().zip(ends) {
            assert!(name.ends_with(end), "{name}");
        }
        assert_eq!(report["screenshot"], true);
        let limits = ImageLimits::new();
        let picture = rune::decode_rgba_scaled(picture.clone(), 100, limits);
        let runtime = tokio::runtime::Builder::new_current_thread().build();
        let (width, height, rgba) = runtime.unwrap().block_on(picture).expect("a PNG");
        assert_eq!((width, height), (4, 2 + GAP as u32 + 3));
        let pixel = |x: usize, y: usize| &rgba[(y * 4 + x) * 4..][..4];
        assert_eq!(pixel(3, 1), [255, 0, 0, 255]);
        assert_eq!(pixel(1, 2 + GAP), [0, 0, 255, 255]);
        assert!(window.rt.state.feedback.pasted.is_empty());
    }

    #[test]
    fn escape_closes_the_form_and_keeps_the_words() {
        let mut window = opened();
        window.click("feedback-whole");
        window.until("the user can write", |s| {
            let form = s.feedback.form.as_ref();
            form.is_some_and(|form| form.step == Step::Write)
        });
        window.frame();
        window.write("Half a sentence");
        window.press(Key::Escape);
        assert!(!is_open(&window.rt.state));
        assert_eq!(window.rt.state.feedback.words.text, "Half a sentence");
    }

    #[test]
    fn a_long_description_scrolls_in_its_box() {
        let mut window = opened();
        window.click("feedback-whole");
        window.until("the user can write", |s| {
            let form = s.feedback.form.as_ref();
            form.is_some_and(|form| form.step == Step::Write)
        });
        window.frame();
        window.write(&"One more line\n".repeat(30));
        window.frame();
        let all = window.rt.elements();
        let of = |key: &str| {
            let mut found = all.iter().filter(|it| it.path.ends_with(key));
            found.next().expect("it shows").rect
        };
        let (area, words) = (of("feedback-text"), of("feedback-words"));
        assert!(area[3] <= 200.0 && words[3] > area[3], "{area:?} {words:?}");
        // The end, where the user writes, shows.
        let (bottom, end) = (area[1] + area[3], words[1] + words[3]);
        assert!((bottom - end).abs() < 12.0, "{area:?} {words:?}");
    }
}

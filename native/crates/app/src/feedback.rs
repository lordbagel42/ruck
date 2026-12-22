//! Reports a bug from inside the app: the user points at what is wrong and says why. The report
//! takes the last seconds of [`trace`] and a snapshot of the app with it, from the moment when the
//! user clicked the part.

use std::rc::Rc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use rune::{
    Cursor, Cx, El, ElementInfo, FramePixels, Picked, Pixels, PointerEvent, SurfaceFit, TextEdit,
    Tx, col, el, row, spacer, text, text_input,
};
use taut_slack::trace::{self, Element, Entry, Report, Snapshot, What};

use crate::state::State;
use crate::ui::{self, Look};
use crate::{icons::Icon, overlay, settings, spelling, theme, update};

/// The layer over the app. Nothing under this key is ever picked.
const LAYER: &str = "feedback";
/// So long the form waits for the picture of the window. Without a screen none comes.
const PATIENCE: f64 = 0.5;
const WIDTH: f32 = 364.0;
/// The height next to a part that is enough for the card. Its middle scrolls when it is taller.
const ROOM: f32 = 400.0;

#[derive(Default)]
pub struct Ui {
    form: Option<Form>,
    /// What the user wrote. It stays when they close the form before they send it.
    words: TextEdit,
}

struct Form {
    /// Made again at each click on a part, so that it shows the app as it was at that moment.
    report: Report,
    step: Step,
    /// Where the pointer was last.
    at: [f32; 2],
    /// The part under the pointer, then the one that the user chose. `None` is the whole window.
    part: Option<Part>,
    picture: Option<(FramePixels, Pixels)>,
    /// Whether the picture goes with the report. It can show messages, so the user decides.
    attach: bool,
    /// Whether the form lists what it sends.
    lists: bool,
    answer: Option<Receiver<Result<String, String>>>,
    error: Option<String>,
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

pub fn is_open(s: &State) -> bool {
    s.feedback.form.is_some()
}

pub fn open(s: &mut State, _: &mut Tx) {
    if is_open(s) {
        return;
    }
    s.feedback.form = Some(Form {
        report: Report::new(),
        step: Step::Pick,
        at: [0.0; 2],
        part: None,
        picture: None,
        attach: false,
        lists: false,
        answer: None,
        error: None,
    });
}

/// Takes the picture of the window, without this form in it. `now` is the time of the click.
fn shoot(s: &mut State, now: f64, tx: &mut Tx) {
    // The sign-in form can hold a cookie.
    if s.engine.is_none() || s.sign_in.open {
        write(s, tx);
        return;
    }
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
        form.step = Step::Write;
        tx.focus_when_shown("feedback-words", false);
    }
}

pub fn close(s: &mut State, _: &mut Tx) {
    s.feedback.form = None;
}

/// Goes on without a picture that does not come, and takes the answer of the server. Returns
/// whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(form) = &mut s.feedback.form else {
        return false;
    };
    if let Step::Picture(until) = form.step {
        if now >= until {
            write(s, tx);
            return true;
        }
        return false;
    }
    let answer = match form.answer.as_ref().map(Receiver::try_recv) {
        None | Some(Err(TryRecvError::Empty)) => return false,
        Some(Ok(answer)) => answer,
        Some(Err(TryRecvError::Disconnected)) => Err("The report did not go out".into()),
    };
    form.answer = None;
    match answer {
        Ok(id) => {
            s.feedback = Ui::default();
            let short: String = id.chars().take(8).collect();
            let copy: overlay::Run = Rc::new(move |_, tx| tx.copy(id.clone()));
            let button = Some(("Copy ID", copy));
            overlay::toast_with(s, format!("Bug report {short} sent"), button, tx);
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

/// The names in a path that say which part it is. Keys also hold IDs, times, addresses and names
/// of people, and none of these pass.
fn name(path: &str) -> String {
    let word = |word: &&str| {
        (2..=20).contains(&word.len()) && word.bytes().all(|byte| byte.is_ascii_lowercase())
    };
    let mut names: Vec<String> = Vec::new();
    for key in path.split('/') {
        let words: Vec<_> = key.split('-').take_while(word).collect();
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

fn look(s: &mut State, at: PointerEvent, tx: &mut Tx) {
    if let Some(form) = &mut s.feedback.form {
        form.at = [at.window_x, at.window_y];
        tx.elements_at(at.window_x, at.window_y, |s: &mut State, found, _| {
            if let Some(form) = &mut s.feedback.form
                && form.step == Step::Pick
            {
                form.part = nearest(&found);
            }
        });
    }
}

fn pick(s: &mut State, tx: &mut Tx) {
    let Some(form) = &s.feedback.form else { return };
    let [x, y] = form.at;
    // The clock of an answer such as this one stands at zero.
    let now = tx.clock();
    tx.elements_at(x, y, move |s: &mut State, found, tx| {
        choose(s, nearest(&found), now, tx);
    });
}

/// Takes the state of the app at the click, then lets the user write.
fn choose(s: &mut State, part: Option<Part>, now: f64, tx: &mut Tx) {
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    form.report = Report::new();
    form.picture = None;
    form.error = None;
    form.part.clone_from(&part);
    tx.read_elements(move |s: &mut State, all, _| {
        let snapshot = snapshot(s, all);
        let Some(form) = &mut s.feedback.form else {
            return;
        };
        form.report.snapshot = Some(snapshot);
        let Some(part) = part else { return };
        // Only this list knows the role and how large the window is.
        let role = all.iter().find(|one| one.path == part.path);
        let window = all
            .first()
            .map_or([0.0; 2], |root| [root.rect[2], root.rect[3]]);
        form.report.element = Some(Element {
            role: role.map_or("", |one| one.role).to_owned(),
            name: name(&part.path),
            bounds: part.rect,
            window,
        });
    });
    shoot(s, now, tx);
}

fn snapshot(s: &State, all: &[ElementInfo]) -> Snapshot {
    let shown = |one: &&ElementInfo| {
        let own = one.path.split('/').any(|key| key == LAYER);
        one.key.is_some() && !own && one.visible[2] > 0.0 && one.visible[3] > 0.0
    };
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

// ---- sending ----

fn send(s: &mut State, _: &mut Tx) {
    let server = trace::server(s.engine.as_ref().map(|engine| engine.client()));
    let words = s.feedback.words.text.trim().to_owned();
    let Some(form) = &mut s.feedback.form else {
        return;
    };
    if words.is_empty() || form.answer.is_some() {
        return;
    }
    form.error = None;
    form.report.describe(&words);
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
        let png = picture.and_then(|shot| shot.to_png());
        report.send(server, key, png, move |answer| {
            // The user can close the form first.
            let _ = sender.send(answer);
            if let Some(waker) = waker {
                waker();
            }
        });
    });
}

// ---- the view ----

/// The button in the top bar.
pub fn button(s: &State) -> El {
    crate::chrome::small_button(s, "report-bug", "Report a bug in Taut Native", Icon::Bug)
        .help_keys([crate::keys::name("Shift+B")])
        .on_press(open)
}

/// Lies over everything else, also over an open dialog, because that can be what is wrong.
pub fn view(s: &State, cx: &Cx<State>) -> Option<El> {
    let form = s.feedback.form.as_ref()?;
    let layer = el()
        .key(LAYER)
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .role("dialog")
        .label("Report a bug")
        .modal_tx(false, close)
        .hit();
    let mark = form.part.as_ref().map(|part| {
        let [x, y, w, h] = part.rect;
        el().key("feedback-mark")
            .inert()
            .pin(Some(x), Some(y), None, None)
            .size(w, h)
            .radius(4.0)
            .border(2.0, theme::link())
            .fill(theme::link().alpha(0.12))
    });
    match form.step {
        Step::Picture(_) => None,
        Step::Pick => Some(
            layer
                .cursor(Cursor::Crosshair)
                .on_pointer_move_local(look)
                .on_press(pick)
                .children(mark)
                .child(guide()),
        ),
        Step::Write => {
            let card = card(s, form);
            let part = form.part.as_ref().map(|part| part.rect);
            Some(
                layer
                    .children(mark)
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

fn guide() -> El {
    let bar = ui::surface(row())
        .key("feedback-guide")
        .cursor(Cursor::Default)
        .hit()
        .pl(16.0)
        .pr(8.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Click what is wrong")
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .mr(8.0),
        )
        .child(
            ui::small_button("feedback-whole", "Whole window", Look::Plain)
                .on_press(|s: &mut State, tx: &mut Tx| choose(s, None, tx.clock(), tx)),
        )
        .child(ui::icon_button("feedback-close", "Close", Icon::Close).on_press(close));
    row()
        .pin(Some(0.0), None, Some(0.0), Some(24.0))
        .justify_center()
        .child(bar)
}

fn card(s: &State, form: &Form) -> El {
    let sending = form.answer.is_some();
    let words = &s.feedback.words;
    let input = text_input(words, theme::BODY)
        .key("feedback-words")
        .label("What is wrong?")
        .placeholder("What is wrong, and what did you expect?", theme::muted())
        .color(theme::text())
        .return_inserts_newline(true)
        .on_submit(send)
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
    let place = form.part.as_ref().map(|part| name(&part.path));
    let place = place.filter(|name| !name.is_empty());
    let small = |words: String| text(words).font(theme::LABEL).color(theme::muted());
    let about = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            small(place.unwrap_or_else(|| "Whole window".into()))
                .shrink()
                .truncate(),
        )
        .child(ui::link("feedback-again", "Change").on_press(again));
    let entries = &form.report.context.entries;
    let sent = col()
        .w_full()
        .gap(2.0)
        .items_start()
        .child(small(summary(entries)).wrap())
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
                    text("Report a bug")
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
        form.part = None;
    }
}

fn summary(entries: &[Entry]) -> String {
    let requests = entries
        .iter()
        .filter(|one| matches!(one.what, What::Request { .. }));
    let requests = requests.count();
    let others = entries.len() - requests;
    format!(
        "Sends the last {} seconds ({} and {}) and the layout at your click, without messages or names.",
        trace::RECENT.as_secs(),
        ui::count(requests, "request"),
        ui::count(others, "other event"),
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
    };
    format!("−{ago:.1} s  {what}")
}

// ---- scenes ----

/// The form on the search field, for a snapshot.
pub fn scene(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.feedback.words = TextEdit::new("The search field keeps my last search after I leave it.");
    // Nothing is drawn yet, so no part can be found.
    let part = Part {
        path: "root/shell/top-bar/top-search".into(),
        rect: [359.0, 6.0, 592.0, 28.0],
    };
    choose(s, Some(part), tx.clock(), tx);
    write(s, tx);
}

#[cfg(test)]
mod tests {
    use rune::Key;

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

//! Emails in messages: folded to a few lines, or with everything that the sender wrote.

use std::sync::{Arc, OnceLock};

use rune::{Cursor, El, Span, Tx, col, el, rich, row, text};
use rustc_hash::FxHashMap;
use taut_slack::Id;
use taut_slack::body::Block;
use taut_slack::email::{self, Part};
use taut_slack::model::{Address, Enclosed, File};

use super::body::{self, Paint};
use super::{files, media, when};
use crate::icons::Icon;
use crate::state::State;
use crate::{downloads, theme};

/// Longer emails show their start.
const MAX: usize = 4 << 20;
const FOLDED: f32 = 594.0;
const OPEN: f32 = 1000.0;
/// The most attachments that a folded email shows, and how many it shows when there are more.
const ATTACHMENTS: (usize, usize) = (4, 3);

#[derive(Default)]
pub struct Ui {
    /// The emails that the reader opened.
    open: FxHashMap<Id, Email>,
    loaded: usize,
}

struct Email {
    /// What came with the message, which can be only the start.
    start: Vec<Part>,
    /// All of a long email, from its file. Empty when that did not load.
    whole: Option<Arc<OnceLock<Vec<Part>>>>,
}

impl Ui {
    /// Changes whenever an email opens, folds or loads.
    pub fn version(&self) -> usize {
        self.open.len() * 1000 + self.count()
    }

    fn count(&self) -> usize {
        let whole = self.open.values().filter_map(|email| email.whole.as_ref());
        whole.filter(|whole| whole.get().is_some()).count()
    }
}

pub fn poll(s: &mut State) -> bool {
    let ui = &mut s.messages.emails;
    let loaded = ui.count();
    std::mem::replace(&mut ui.loaded, loaded) != loaded
}

fn open(s: &mut State, file: &File) {
    let whole = file.has_more.then(|| {
        let slot = Arc::new(OnceLock::new());
        if let Some((client, runtime)) = media::network(s) {
            // Slack's client asks for the same page.
            let url = format!("{}?iframe=1", file.url_private);
            let (slot, waker) = (slot.clone(), s.waker.clone());
            runtime.spawn(async move {
                let page = client.download(&url, MAX).await;
                let parts = page.map(|page| email::parse(&String::from_utf8_lossy(&page)));
                slot.get_or_init(|| parts.unwrap_or_default());
                if let Some(waker) = waker {
                    waker();
                }
            });
        }
        slot
    });
    let start = email::parse(&file.preview);
    let email = Email { start, whole };
    s.messages.emails.open.insert(file.id.clone(), email);
}

pub fn view(s: &State, file: &File) -> El {
    let shown = s.messages.emails.open.get(&file.id);
    let card = col()
        .key(format!("email-{}", file.id))
        .hover_group()
        .w_full()
        .padding(12.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border());
    let card = match shown {
        None => {
            let opened = file.clone();
            card.max_w(FOLDED)
                .role("button")
                .label(format!("Show more of {}", file.label()))
                .cursor(Cursor::Pointer)
                .child(summary(s, file))
                .children(attachments(file, true))
                .child(
                    pill("Show more")
                        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                        .inert(),
                )
                .on_press(move |s: &mut State| open(s, &opened))
        }
        Some(email) => {
            let id = file.id.clone();
            card.max_w(OPEN)
                .child(header(s, file))
                .children(content(s, &file.id, email))
                .children(attachments(file, false))
                .child(
                    pill("Show less")
                        .key(format!("email-less-{id}"))
                        .role("button")
                        .cursor(Cursor::Pointer)
                        .mt(12.0)
                        .on_press(move |s: &mut State| {
                            s.messages.emails.open.remove(&id);
                        }),
                )
        }
    };
    card.child(files::actions(file, None).group_opacity(0.0, 1.0))
}

/// Shows while the pointer is over the email.
fn pill(label: &'static str) -> El {
    row().w_full().center().group_opacity(0.0, 1.0).child(
        row()
            .h(24.0)
            .px(8.0)
            .gap(4.0)
            .items_center()
            .radius(12.0)
            .fill(theme::hex(0x61_60_61))
            .child(Icon::Expand.el(13.0, theme::white(1.0)))
            .child(text(label).font(theme::LABEL).color(theme::white(1.0))),
    )
}

fn date(s: &State, file: &File) -> Option<String> {
    (file.timestamp > 0).then(|| when::short(file.timestamp, s.store().prefs.hours_24))
}

fn summary(s: &State, file: &File) -> El {
    let from = file.from.first().map(|from| {
        let known = [&from.name, &from.address];
        let name = known.into_iter().find(|name| !name.is_empty());
        format!("From {}", name.map_or("", |name| name))
    });
    let words: Vec<&str> = file.preview_plain_text.split_whitespace().collect();
    let words = if words.is_empty() {
        "(No content)".to_owned()
    } else {
        words.join(" ")
    };
    let quiet = |words: String| text(words).font(theme::BODY).color(theme::muted());
    col()
        .w_full()
        .child(
            row()
                .w_full()
                .gap(8.0)
                .child(
                    text(file.label().to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .children(date(s, file).map(quiet)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .children(from.map(|from| quiet(from).max_w(FOLDED / 2.0).truncate()))
                .child(
                    text(words)
                        .font(theme::BODY)
                        .color(theme::body())
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                ),
        )
}

/// Who wrote to whom, about what and when.
fn header(s: &State, file: &File) -> El {
    // The addresses are grey after the names.
    let people = |people: &[Address]| {
        let (mut words, mut spans) = (String::new(), Vec::new());
        for one in people {
            if !words.is_empty() {
                words.push_str(", ");
            }
            if !one.name.is_empty() {
                words.push_str(&one.name);
                words.push(' ');
            }
            let start = words.len();
            words.push_str(&format!("<{}>", one.address));
            spans.push(Span::new(start, words.len()).color(theme::muted()));
        }
        (words, spans)
    };
    let plain = |words: &str| (words.to_owned(), Vec::new());
    let subject = match file.label() {
        "" => "(No Subject)",
        subject => subject,
    };
    let lines = [
        ("From", people(&file.from)),
        ("To", people(&file.to)),
        ("Cc", people(&file.cc)),
        ("Subject", plain(subject)),
        ("Date", plain(&date(s, file).unwrap_or_default())),
    ];
    let lines = lines
        .into_iter()
        .filter(|(_, (words, _))| !words.is_empty());
    let lines = lines.map(|(name, (words, spans))| {
        let font = if name == "Subject" {
            theme::BODY_BOLD
        } else {
            theme::BODY
        };
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(
                text(name)
                    .font(theme::BODY)
                    .color(theme::muted())
                    .align(rune::Align::End)
                    .w(52.0),
            )
            .child(
                rich(words, spans)
                    .font(font)
                    .color(theme::body())
                    .grow(1.0)
                    .shrink()
                    .wrap_anywhere()
                    .selectable(true),
            )
    });
    col()
        .w_full()
        .pb(12.0)
        .mb(12.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(lines)
}

fn content(s: &State, id: &Id, email: &Email) -> Vec<El> {
    let note = |words: &str| {
        let words = text(words.to_owned()).font(theme::LABEL);
        words.color(theme::muted()).mt(8.0)
    };
    let (parts, note) = match email.whole.as_ref().map(|whole| whole.get()) {
        None => (&email.start, None),
        Some(None) => (&email.start, Some(note("Loading the rest…"))),
        Some(Some(whole)) if !whole.is_empty() => (whole, None),
        Some(Some(_)) => {
            let failed = "The rest of this email did not load.";
            (&email.start, Some(note(failed)))
        }
    };
    let mut out = nest(s, id, parts, 0, 0);
    if out.is_empty() {
        out.push(text("(No content)").font(theme::BODY).color(theme::muted()));
    }
    out.extend(note);
    out
}

/// The parts that stand in this many quotes. Those in more get a bar for each. `from` is the place
/// of the first part in the email.
fn nest(s: &State, id: &Id, parts: &[Part], quotes: usize, from: usize) -> Vec<El> {
    let mut out = Vec::new();
    let mut at = from;
    for run in parts.chunk_by(|a, b| (a.quotes > quotes) == (b.quotes > quotes)) {
        if run[0].quotes > quotes {
            // Bars without end would leave no room for the words.
            let deeper = if quotes < 6 { quotes + 1 } else { usize::MAX };
            out.push(body::quote(nest(s, id, run, deeper, at)));
        } else {
            for (at, part) in (at..).zip(run) {
                out.push(match &part.block {
                    Block::Image { picture, .. } => row().w_full().my(4.0).child(
                        // One picture can come many times, such as in a signature.
                        files::picture(s, picture).key(format!("email-picture-{id}-{at}")),
                    ),
                    block => {
                        let paint = Paint {
                            jumbo: false,
                            ..Paint::default()
                        };
                        let space = if matches!(block, Block::List { .. }) {
                            0.0
                        } else {
                            4.0
                        };
                        let block = body::draw(s, &vec![block.clone()], paint);
                        col().w_full().my(space).children(block)
                    }
                });
            }
        }
        at += run.len();
    }
    out
}

fn attachments(file: &File, folded: bool) -> Option<El> {
    let all = &file.attachments;
    if all.is_empty() {
        return None;
    }
    let (most, some) = ATTACHMENTS;
    let shown = if folded && all.len() > most {
        some
    } else {
        all.len()
    };
    let hidden = all.len() - shown;
    let more = (hidden > 0).then(|| {
        text(format!("+ {hidden} attachments"))
            .font(theme::BODY)
            .color(theme::muted())
            .mt(12.0)
    });
    let line = |(at, one): (usize, &Enclosed)| {
        let (url, name) = (one.url.clone(), one.filename.clone());
        row()
            .key(format!("enclosed-{}-{at}", file.id))
            .role("button")
            .label(format!("Download {name}"))
            .cursor(Cursor::Pointer)
            .w_full()
            .mt(12.0)
            .padding(8.0)
            .gap(8.0)
            .items_center()
            .radius(4.0)
            .border(1.0, theme::border())
            .child(
                el().size(24.0, 24.0)
                    .center()
                    .radius(4.0)
                    .fill(theme::hex(0x1d_9b_d1))
                    .child(Icon::Paperclip.el(16.0, theme::white(1.0))),
            )
            .child(
                text(name.clone())
                    .font(theme::BODY_BOLD)
                    .color(theme::link())
                    .shrink()
                    .truncate(),
            )
            .child(
                text(format!("{} {}", files::size(one.size), one.mimetype))
                    .font(theme::LABEL)
                    .color(theme::muted()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                downloads::save(s, &url, &name, false, tx);
            })
    };
    Some(
        col()
            .w_full()
            .mt(12.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .children(all[..shown].iter().enumerate().map(line))
            .children(more),
    )
}

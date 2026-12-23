//! The window that writes a snippet: a text file, such as code, made in Slack.

use std::cell::RefCell;

use rune::{Align, Cx, El, Key, Side, TextEdit, Tx, col, el, row, text, text_input};
use rune_highlights::Highlighter;
use taut_slack::engine::Source;
use taut_slack::{Id, Ts};

use super::{Spot, upload};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::code;
use crate::overlay::{self, Overlay};
use crate::place::{self, Place};
use crate::state::State;
use crate::switcher::Target;
use crate::theme;
use crate::ui::{self, Look};

/// Slack's names for the kinds of text, and what its files end in.
const KINDS: &[(&str, &str, &str)] = &[
    ("Plain Text", "text", "txt"),
    ("AppleScript", "applescript", "applescript"),
    ("C", "c", "c"),
    ("C#", "csharp", "cs"),
    ("C++", "cpp", "cpp"),
    ("CSS", "css", "css"),
    ("CSV", "csv", "csv"),
    ("Clojure", "clojure", "clj"),
    ("CoffeeScript", "coffeescript", "coffee"),
    ("D", "d", "d"),
    ("Dart", "dart", "dart"),
    ("Diff", "diff", "diff"),
    ("Docker", "dockerfile", "dockerfile"),
    ("Erlang", "erlang", "erl"),
    ("F#", "fsharp", "fs"),
    ("Fortran", "fortran", "f90"),
    ("Go", "go", "go"),
    ("Groovy", "groovy", "groovy"),
    ("HTML", "html", "html"),
    ("Handlebars", "handlebars", "hbs"),
    ("Haskell", "haskell", "hs"),
    ("Haxe", "haxe", "hx"),
    ("JSON", "json", "json"),
    ("Java", "java", "java"),
    ("JavaScript", "javascript", "js"),
    ("Kotlin", "kotlin", "kt"),
    ("LaTeX/sTeX", "latex", "tex"),
    ("Lisp", "lisp", "lisp"),
    ("Lua", "lua", "lua"),
    ("Markdown (raw)", "markdown", "md"),
    ("MATLAB", "matlab", "m"),
    ("OCaml", "ocaml", "ml"),
    ("Objective-C", "objc", "m"),
    ("PHP", "php", "php"),
    ("Pascal", "pascal", "pas"),
    ("Perl", "perl", "pl"),
    ("PowerShell", "powershell", "ps1"),
    ("Puppet", "puppet", "pp"),
    ("Python", "python", "py"),
    ("R", "r", "r"),
    ("Ruby", "ruby", "rb"),
    ("Rust", "rust", "rs"),
    ("SQL", "sql", "sql"),
    ("Sass", "sass", "sass"),
    ("Scala", "scala", "scala"),
    ("Scheme", "scheme", "scm"),
    ("Shell", "shell", "sh"),
    ("Swift", "swift", "swift"),
    ("TSV", "tsv", "tsv"),
    ("TypeScript", "typescript", "ts"),
    ("VB.NET", "vb", "vb"),
    ("Verilog", "verilog", "v"),
    ("XML", "xml", "xml"),
    ("YAML", "yaml", "yml"),
];

pub struct Ui {
    title: TextEdit,
    /// The chosen kind in [`KINDS`]. `None` leaves it to the name, or to Slack.
    kind: Option<usize>,
    content: TextEdit,
    wrap: bool,
    share: bool,
    to: Place,
    thread: Option<Ts>,
    lexer: RefCell<Highlighter>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            title: TextEdit::default(),
            kind: None,
            content: TextEdit::default(),
            wrap: false,
            share: true,
            to: Place::default(),
            thread: None,
            lexer: RefCell::new(Highlighter::new()),
        }
    }
}

impl Ui {
    /// The chosen kind, or the one that the name ends in.
    fn known(&self) -> Option<&'static (&'static str, &'static str, &'static str)> {
        let by_name = || {
            let (_, ending) = self.title.text.trim().rsplit_once('.')?;
            let ending = ending.to_lowercase();
            KINDS.iter().find(|(.., known)| *known == ending)
        };
        self.kind.map(|at| &KINDS[at]).or_else(by_name)
    }

    fn name(&self) -> String {
        let title = self.title.text.trim();
        let ending = self.known().map_or("txt", |(.., ending)| ending);
        if title.is_empty() {
            format!("snippet.{ending}")
        } else {
            title.to_owned()
        }
    }
}

/// Opens the window. What the user wrote in the box moves into it.
pub fn open(s: &mut State, spot: &Spot, tx: &mut Tx) {
    s.composer.snippet = Ui {
        to: Place::of(Target::Channel(spot.channel.clone())),
        thread: spot.thread,
        ..Ui::default()
    };
    super::start_note(s, &spot.channel);
    tx.instant();
    overlay::push(s, Overlay::Snippet);
    tx.focus_when_shown("snippet-content", false);
}

fn create(s: &mut State, tx: &mut Tx) {
    let ui = &s.composer.snippet;
    if ui.content.text.trim().is_empty() {
        return;
    }
    let name = s.plugins.upload_name(&ui.name());
    let source = Source::Snippet {
        text: ui.content.text.as_str().into(),
        kind: ui.known().map(|(_, id, _)| (*id).to_owned()),
    };
    let to = ui.to.chosen.clone().filter(|_| ui.share);
    let here = s.shared.open.borrow().channel.clone();
    let thread = ui.thread;
    let comment = super::take_note(s);
    overlay::close(s, tx);
    let send = move |s: &mut State, channel: &Id| {
        let spot = Spot::new(
            s,
            channel,
            thread.filter(|_| here.as_ref() == Some(channel)),
        );
        let file = upload::made(s, name.clone(), source.clone());
        let draft = super::Draft {
            files: vec![file],
            ..Default::default()
        };
        upload::send(s, &spot, draft, comment.clone());
    };
    match to {
        // A file that nobody else sees has no conversation.
        None => {
            send(s, &Id::default());
            s.toast("The snippet is in your files".to_owned(), tx);
        }
        Some(Target::Channel(id)) => send(s, &id),
        Some(Target::User(user)) => {
            let params = vec![("users", user.to_string())];
            s.ask(
                "conversations.open",
                params,
                move |s, result, tx| match result
                    .as_ref()
                    .map(|found| found["channel"]["id"].as_str())
                {
                    Ok(Some(id)) => send(s, &id.into()),
                    _ => s.toast("Could not open the conversation".to_owned(), tx),
                },
            );
        }
    }
}

fn choose_kind(s: &mut State, tx: &mut Tx) {
    let now = s.composer.snippet.kind;
    let all = [("Auto Detect Type", None)].into_iter().chain(
        KINDS
            .iter()
            .enumerate()
            .map(|(at, (name, ..))| (*name, Some(at))),
    );
    let rows = all.map(|(name, kind)| {
        let item = Item::plain(name, move |s: &mut State, _| {
            s.composer.snippet.kind = kind;
        });
        item.checked(kind == now).into()
    });
    menus::show(s, rows.collect(), [0.0; 2], tx);
    menus::beside(s, "snippet-kind", Side::Bottom, Align::Start);
    menus::width(s, 220.0);
    menus::start_at(s, now.map_or(0, |at| at + 1), tx);
}

fn check(key: &str, label: &str, on: bool, set: fn(&mut State)) -> El {
    let mark = el().size(14.0, 14.0).center().radius(2.0).border(
        1.0,
        if on {
            theme::link()
        } else {
            theme::input_edge()
        },
    );
    let mark = if on {
        mark.fill(theme::link())
            .child(Icon::Check.el(12.0, theme::bg()))
    } else {
        mark
    };
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .gap(8.0)
        .center_y()
        .child(mark)
        .child(text(label).font(theme::LABEL).color(theme::body()))
        .on_press(set)
}

fn editor(s: &State) -> El {
    let ui = &s.composer.snippet;
    let source = &ui.content.text;
    let style = theme::CODE;
    let count = source.split('\n').count();
    let gutter = 12.0 + 8.0 * count.to_string().len().max(2) as f32;
    // The padding, the gutter and the edges of a window that is 705 wide.
    let room = 705.0 - 48.0 - gutter - 34.0;
    let mut numbers = String::new();
    for (at, line) in source.split('\n').enumerate() {
        numbers.push_str(&format!("{}\n", at + 1));
        if ui.wrap && !line.is_empty() {
            let (_, height) = rune::text::measure(line, &[], style, Some(room));
            let rows = (height / style.line_px()).round().max(1.0) as usize;
            numbers.extend(std::iter::repeat_n('\n', rows - 1));
        }
    }
    numbers.pop();
    let filetype = ui.known().map_or("", |(_, id, _)| id);
    let spans = code::spans(&mut ui.lexer.borrow_mut(), filetype, source);
    let mut input = text_input(&ui.content, style)
        .key("snippet-content")
        .label("Content")
        .color(theme::body())
        .caret(theme::text(), theme::selection())
        .no_focus_ring()
        .return_inserts_newline(true)
        .spellcheck(false)
        .spans(spans)
        .min_h(180.0)
        .on_input_key(|s: &mut State, event, tx: &mut Tx| match &event.key {
            Key::Tab if !event.mods.shift => {
                s.composer.snippet.content.insert("    ");
                true
            }
            Key::Escape => {
                tx.focus("snippet-ok", false);
                true
            }
            _ => false,
        })
        .on_edit_opt(|s: &mut State| Some(&mut s.composer.snippet.content));
    let slot = col().key("snippet-lines").grow(1.0).shrink().min_w(0.0);
    let slot = if ui.wrap {
        slot.child(input.w_full())
    } else {
        // A line stays whole, and the field scrolls to its side.
        let widest = source.split('\n').max_by_key(|line| line.len());
        let widest = widest.map_or(0.0, |line| {
            rune::text::measure(line, &[], style, None).0 + 24.0
        });
        input = input.min_w(widest.max(room));
        slot.scroll_x().child(input)
    };
    el().w_full()
        .h(194.0)
        .radius(6.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("snippet-content"))
        .child(
            ui::scroller("snippet-scroll").child(
                row()
                    .w_full()
                    .py(6.0)
                    .pr(12.0)
                    .items_start()
                    .child(
                        text(numbers)
                            .font(style)
                            .color(theme::faint())
                            .align(Align::End)
                            .w(gutter)
                            .mr(12.0),
                    )
                    .child(slot),
            ),
        )
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.composer.snippet;
    let hint = {
        let ending = ui.kind.map_or("txt", |at| KINDS[at].2);
        format!("snippet.{ending}")
    };
    let title = ui::labeled_field("snippet-title", "Title (optional)", &hint, &ui.title, |s| {
        Some(&mut s.composer.snippet.title)
    });
    let label = |words: &str| text(words).font(theme::BODY_BOLD).color(theme::text());
    let kind = ui.kind.map_or("Auto Detect Type", |at| KINDS[at].0);
    let kind = col()
        .w(220.0)
        .gap(8.0)
        .child(label("Type"))
        .child(ui::select("snippet-kind", kind).on_press(choose_kind));
    let written = !ui.content.text.trim().is_empty();
    let ready = written && (!ui.share || ui.to.chosen.is_some());
    let ok = ui::button("snippet-ok", "Create Snippet", Look::Primary);
    let ok = if ready {
        ok.on_press(create)
    } else {
        ui::off_button("snippet-ok", "Create Snippet")
    };
    let to = place::view(
        s,
        &ui.to,
        "snippet-to",
        "Search for channel or person",
        |s| &mut s.composer.snippet.to,
    );
    ui::modal(
        "snippet",
        "Create snippet",
        705.0,
        vec![
            row()
                .w_full()
                .gap(8.0)
                .child(el().w(0.0).grow(1.0).child(title))
                .child(kind),
            col()
                .w_full()
                .gap(6.0)
                .mt(6.0)
                .child(label("Content").mb(2.0))
                .child(editor(s))
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(check("snippet-wrap", "Wrap", ui.wrap, |s| {
                            let ui = &mut s.composer.snippet;
                            ui.wrap = !ui.wrap;
                        }))
                        .child(rune::spacer())
                        .child(
                            text("Press Esc to stop editing.")
                                .font(theme::LABEL)
                                .color(theme::body())
                                .mr(8.0),
                        ),
                ),
            super::note_view(s),
            col()
                .w_full()
                .gap(8.0)
                .child(check("snippet-share", "Share this file", ui.share, |s| {
                    let ui = &mut s.composer.snippet;
                    ui.share = !ui.share;
                }))
                .child(
                    row()
                        .w_full()
                        .gap(12.0)
                        .child(if ui.share {
                            el().w(0.0).grow(1.0).child(to)
                        } else {
                            rune::spacer()
                        })
                        .child(ok),
                ),
        ],
        Vec::new(),
        close,
    )
}

/// Asks before it throws away what the user wrote.
fn close(s: &mut State, tx: &mut Tx) {
    if s.composer.snippet.content.text.trim().is_empty() {
        super::take_note(s);
        return overlay::close(s, tx);
    }
    overlay::confirm(
        s,
        overlay::Confirm {
            title: "Discard this snippet?".into(),
            text: "What you wrote is lost.".into(),
            ok: "Discard".into(),
            danger: true,
            run: std::rc::Rc::new(|s: &mut State, tx: &mut Tx| {
                super::take_note(s);
                overlay::close(s, tx);
            }),
        },
    );
}

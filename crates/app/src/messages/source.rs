//! Shows a whole text file over the window.

use std::sync::{Arc, OnceLock};

use rune::{Align, El, Key, KeyEvent, ScrollSpec, Span, Tx, col, el, rich, row, text};
use taut_slack::model::File;

use super::{code, media};
use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::State;
use crate::{downloads, menus, theme, ui};

/// Longer files open in another app.
const MAX: usize = 8 << 20;
const LINE: f32 = 18.0;

#[derive(Default)]
pub struct Ui {
    file: File,
    text: Arc<OnceLock<Result<Source, String>>>,
    seen: bool,
}

struct Source {
    whole: String,
    /// Where each line starts, and its colours.
    lines: Vec<(usize, Vec<Span>)>,
}

impl Source {
    fn new(mut whole: String, filetype: &str) -> Self {
        whole.truncate(whole.trim_end_matches(['\n', '\r']).len());
        let mut lexer = rune_highlights::Highlighter::new();
        let mut spans = code::spans(&mut lexer, filetype, &whole)
            .into_iter()
            .peekable();
        let mut lines = Vec::new();
        let mut start = 0;
        for line in whole.split('\n') {
            let end = start + line.len();
            let mut own = Vec::new();
            while let Some(span) = spans.peek().filter(|span| (span.start as usize) < end) {
                let mut part = span.clone();
                part.start = (span.start as usize).max(start) as u32 - start as u32;
                part.end = (span.end as usize).min(end) as u32 - start as u32;
                if part.start < part.end {
                    own.push(part);
                }
                // A comment can go on in the next line.
                if span.end as usize > end {
                    break;
                }
                spans.next();
            }
            lines.push((start, own));
            start = end + 1;
        }
        Self { whole, lines }
    }

    fn line(&self, at: usize) -> &str {
        let end = self
            .lines
            .get(at + 1)
            .map_or(self.whole.len(), |next| next.0 - 1);
        self.whole[self.lines[at].0..end].trim_end_matches('\r')
    }
}

/// Whether the app can show a file as text.
pub fn fits(file: &File) -> bool {
    file.is_snippet() || (file.mimetype.starts_with("text/") && file.size < MAX as u64)
}

pub fn open(s: &mut State, file: &File, tx: &mut Tx) {
    let slot = Arc::new(OnceLock::new());
    if let Some((client, runtime)) = media::network(s) {
        let (url, filetype) = (file.url_private.clone(), file.filetype.clone());
        let (slot, waker) = (slot.clone(), s.waker.clone());
        runtime.spawn(async move {
            let source = client.download(&url, MAX).await;
            let source = source
                .map(|bytes| Source::new(String::from_utf8_lossy(&bytes).into(), &filetype))
                .map_err(|error| error.to_string());
            slot.get_or_init(|| source);
            if let Some(waker) = waker {
                waker();
            }
        });
    }
    s.messages.source = Ui {
        file: file.clone(),
        text: slot,
        seen: false,
    };
    s.overlay = Some(Overlay::Source);
    tx.focus("source", false);
}

pub fn poll(s: &mut State) -> bool {
    let ui = &mut s.messages.source;
    let news = !ui.seen && ui.text.get().is_some();
    ui.seen |= news;
    news
}

fn on_key(s: &mut State, event: &KeyEvent, _: &mut Tx) -> bool {
    if event.key == Key::Escape {
        s.overlay = None;
        return true;
    }
    false
}

pub fn view(s: &State) -> El {
    let ui = &s.messages.source;
    let file = &ui.file;
    let source = ui.text.get();
    let count = match source {
        Some(Ok(source)) => ui::count(source.lines.len(), "line"),
        _ => String::new(),
    };
    let (url, name) = (file.url_private.clone(), file.name.clone());
    let close = |s: &mut State| s.overlay = None;
    let header = row()
        .w_full()
        .h(64.0)
        .pl(20.0)
        .pr(12.0)
        .gap(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(file.label().to_owned())
                        .font(theme::NAME)
                        .color(theme::text())
                        .w_full()
                        .truncate(),
                )
                .child(text(count).font(theme::LABEL).color(theme::muted())),
        )
        .child(
            ui::icon_button("source-copy", "Copy all", Icon::Copy).on_press(
                |s: &mut State, tx: &mut Tx| {
                    let text = s.messages.source.text.clone();
                    if let Some(Ok(source)) = text.get() {
                        menus::copy(s, source.whole.clone(), "Copied the file", tx);
                    }
                },
            ),
        )
        .child(
            ui::icon_button("source-save", "Download", Icon::Download).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    downloads::save(s, &url, &name, false, tx);
                },
            ),
        )
        .child(ui::icon_button("source-close", "Close", Icon::Close).on_press(close));
    let body = match source {
        None => ui::loading("Loading"),
        Some(Err(error)) => ui::notice(Icon::Offline, "This file did not load", error),
        Some(Ok(source)) => lines(source.lines.len()),
    };
    el().key("source-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(32.0)
        .items_stretch()
        .fill(theme::scrim())
        .on_press(close)
        .child(
            col()
                .key("source")
                .role("dialog")
                .label(file.label().to_owned())
                .focusable(true)
                .no_focus_ring()
                .grow(1.0)
                .min_h(0.0)
                .radius(8.0)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .on_key(on_key)
                .on_press(|_: &mut State| {})
                .child(header)
                .child(
                    el().w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .items_stretch()
                        .child(body),
                ),
        )
}

fn lines(count: usize) -> El {
    let digits = count.to_string().len() as f32;
    let list = col()
        .key("source-lines")
        .growth(rune::GrowthSpec::default())
        .w_full()
        .py(8.0)
        .virtual_rows_key_with(
            count,
            LINE,
            |_: &State, at, out| out(&at.to_string()),
            move |s: &State, at| {
                let Some(Ok(source)) = s.messages.source.text.get() else {
                    return el();
                };
                row()
                    .w_full()
                    .items_start()
                    .child(
                        text((at + 1).to_string())
                            .font(theme::CODE)
                            .color(theme::faint())
                            .align(Align::End)
                            .w(digits * 8.0 + 24.0)
                            .pr(12.0)
                            .a11y_hidden(),
                    )
                    .child(
                        rich(source.line(at).to_owned(), source.lines[at].1.clone())
                            .font(theme::CODE)
                            .color(theme::text())
                            .grow(1.0)
                            .shrink()
                            .pr(16.0)
                            .wrap_anywhere()
                            .selectable(true),
                    )
            },
        );
    col()
        .key("source-scroll")
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .selection_group(true)
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_comment_over_lines_keeps_its_colour() {
        let source = Source::new("/* a\nb */\nlet x = 1;\r\n".into(), "rust");
        let ends = |at: usize| {
            let (_, spans) = &source.lines[at];
            spans.first().map(|span| (span.start, span.end, span.color))
        };
        let comment = Some(theme::code_comment());
        assert_eq!(ends(0), Some((0, 4, comment)));
        assert_eq!(ends(1), Some((0, 4, comment)));
        assert_eq!(ends(2).unwrap().2, Some(theme::code_keyword()));
        assert_eq!((source.line(2), source.lines.len()), ("let x = 1;", 3));
    }
}

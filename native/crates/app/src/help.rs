//! The side pane with help, as in Slack. The answers are pages of Slack's help center.

use rune::{Cursor, El, Key, KeyEvent, TextEdit, Tx, col, el, row, spacer, text};

use crate::icons::Icon;
use crate::messages::body;
use crate::state::{Pane, State};
use crate::ui::{self, Look};
use crate::{shortcuts, theme};

#[derive(Default)]
pub struct Ui {
    query: TextEdit,
}

pub const NEWS: &str = "https://slack.com/whats-new";
const HELP: &str = "https://slack.com/help";

/// The topics that Slack suggests: an emoji, the title and the page.
const TOPICS: [(&str, &str, &str); 5] = [
    ("bell", "Configure your Slack notifications", "201355156"),
    (
        "speech_balloon",
        "Set your Slack status and availability",
        "201864558",
    ),
    ("clock3", "Set a reminder", "208423427"),
    ("star-struck", "Use emoji reactions", "202931348"),
    ("clapper", "Slack video tutorials", "360059976673"),
];

/// Opens the pane, or closes it.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    s.enter_card(false);
    let open = s.pane == Some(Pane::Help);
    s.open_pane((!open).then_some(Pane::Help), tx);
    if !open {
        tx.focus_when_shown("help-query", false);
    }
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let query = s.help.query.text.trim();
    if event.key != Key::Enter || query.is_empty() {
        return false;
    }
    let safe = |byte: u8| match byte {
        b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' => char::from(byte).to_string(),
        byte => format!("%{byte:02X}"),
    };
    let query: String = query.bytes().map(safe).collect();
    s.open_url(&format!("{HELP}/search?query={query}"), tx);
    true
}

fn topic(s: &State, (emoji, title, page): (&str, &'static str, &'static str)) -> El {
    row()
        .key(format!("help-{page}"))
        .role("link")
        .label(title)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(62.0)
        .px(18.0)
        .gap(18.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::border())
        .hover_fill(theme::hover())
        .child(body::emoji(s, emoji, 24.0))
        .child(
            text(title)
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.open_url(&format!("{HELP}/articles/{page}"), tx);
        })
}

pub fn view(s: &State) -> El {
    let header = row()
        .w_full()
        .h(49.0)
        .pl(16.0)
        .pr(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Help")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(
            ui::icon_button("help-shortcuts", "Keyboard shortcuts", Icon::Keyboard)
                .on_press(shortcuts::toggle),
        )
        .child(
            ui::icon_button("help-news", "What’s new", Icon::Gift)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_url(NEWS, tx)),
        )
        .child(ui::icon_button("help-close", "Close", Icon::Close).on_press(toggle));
    let title = |words: &str| text(words).font(theme::LABEL_BOLD).color(theme::muted());
    let page = s.engine.as_ref().map(|engine| {
        let base = &engine.client().session().base_url;
        format!("{base}/help/requests")
    });
    let page = page.unwrap_or_else(|| HELP.to_owned());
    let write = format!("{page}/new");
    let footer = row()
        .w_full()
        .h(78.0)
        .pl(22.0)
        .pr(16.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            row()
                .key("help-requests")
                .role("link")
                .label("Help requests")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .gap(4.0)
                .center_y()
                .child(
                    text("Help requests")
                        .font(theme::BODY_BOLD)
                        .color(theme::link()),
                )
                .child(Icon::External.el(16.0, theme::link()))
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&page, tx)),
        )
        .child(spacer())
        .child(
            ui::button("help-contact", "Contact Us", Look::Plain)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&write, tx)),
        );
    col()
        .key("help-pane")
        .role("complementary")
        .label("Help")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(
            ui::scroller("help-topics")
                .grow(1.0)
                .px(17.0)
                .pt(14.0)
                .pb(16.0)
                .gap(6.0)
                .child(title("Find answers quickly").ml(1.0))
                .child(
                    ui::search_field(&s.help.query, "help-query", "How can we help?", |s| {
                        &mut s.help.query
                    })
                    .h(47.0)
                    .mt(4.0)
                    .on_key(on_key),
                )
                .child(
                    row()
                        .gap(4.0)
                        .my(8.0)
                        .center_y()
                        .child(Icon::Lifebuoy.el(14.0, theme::muted()))
                        .child(title("Explore help topics")),
                )
                .children(TOPICS.map(|known| topic(s, known))),
        )
        .child(el().w_full().child(footer))
}

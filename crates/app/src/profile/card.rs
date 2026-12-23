//! The card that opens when the pointer rests on a name, a photo or a link.

use rune::{Align, Cursor, Cx, El, Side, Tx, col, row, spacer, text};
use taut_slack::body::{Inline, Style};
use taut_slack::engine::Cmd;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::{cards, links, menus, routes, theme};

/// How many seconds the pointer rests before the card opens.
const REST: f64 = 0.45;
/// How many seconds it has to get from there to the card.
const LEAVE: f64 = 0.25;

pub struct Card {
    of: Of,
    at: At,
    page: Page,
    opens: f64,
    open: bool,
    inside: bool,
    closes: Option<f64>,
}

#[derive(Clone, PartialEq)]
enum Of {
    Person(Id),
    Message(Id, Ts),
    /// Any other link, by its address.
    Page(String),
}

impl Of {
    /// What the link with this ID opens a card of.
    fn link(s: &State, id: &str) -> Option<Self> {
        if let Some(user) = id.strip_prefix("u:") {
            return Some(Self::Person(Id::new(user)));
        }
        let address = links::address(id);
        if let Some(Inline::Message { channel, ts, .. }) =
            routes::own_message(s, address, Style::default())
        {
            return Some(Self::Message(channel, ts));
        }
        let is_page = ["https://", "http://", "mailto:"]
            .iter()
            .any(|scheme| address.starts_with(scheme));
        is_page.then(|| Self::Page(address.to_owned()))
    }
}

#[derive(Clone, PartialEq)]
enum At {
    /// A link in a text, in window points.
    Rect([f32; 4]),
    /// The key of a photo.
    Key(String),
}

/// The pointer came to a link in a message, or left it.
pub fn hover_link(s: &mut State, id: Option<&str>, rect: Option<[f32; 4]>, tx: &mut Tx) {
    let of = id.and_then(|id| Of::link(s, id));
    match (of, rect) {
        (Some(of), Some(rect)) => {
            if let Of::Message(channel, ts) = &of {
                // It loads while the pointer rests.
                s.store().linked(channel, *ts);
            }
            enter(s, of, At::Rect(rect), tx);
        }
        _ => leave(s, tx),
    }
}

/// The pointer came to the photo with this key, or left it.
pub fn hover_avatar(s: &mut State, user: &Id, key: &str, on: bool, tx: &mut Tx) {
    if on {
        enter(s, Of::Person(user.clone()), At::Key(key.to_owned()), tx);
    } else {
        leave(s, tx);
    }
}

fn enter(s: &mut State, of: Of, at: At, tx: &mut Tx) {
    if let Some(card) = &mut s.profile.card
        && card.of == of
        && card.at == at
    {
        card.closes = None;
        return;
    }
    let opens = tx.clock() + REST;
    s.profile.card = Some(Card {
        of,
        at,
        page: s.page.clone(),
        opens,
        open: false,
        inside: false,
        closes: None,
    });
    tx.wake_at(opens);
}

fn leave(s: &mut State, tx: &mut Tx) {
    match &mut s.profile.card {
        Some(card) if card.open => {
            let closes = tx.clock() + LEAVE;
            card.closes = Some(closes);
            tx.wake_at(closes);
        }
        card => *card = None,
    }
}

/// Opens or closes the card when its time comes. Returns whether it did.
pub fn tick(s: &mut State, now: f64) -> bool {
    let covered = s.overlay.is_some();
    let Some(card) = &mut s.profile.card else {
        return false;
    };
    let gone = !card.inside && card.closes.is_some_and(|at| at <= now);
    if gone || covered || card.page != s.page {
        let was = card.open;
        s.profile.card = None;
        return was;
    }
    if !card.open && card.opens <= now {
        card.open = true;
        return true;
    }
    false
}

/// Whether the pointer is over the open card.
pub fn is_over_card(s: &State) -> bool {
    let card = s.profile.card.as_ref();
    card.is_some_and(|card| card.open && card.inside)
}

/// The person on the open card, whose dot must be right.
pub fn person(s: &State) -> Option<&Id> {
    let card = s.profile.card.as_ref();
    match &card.filter(|card| card.open)?.of {
        Of::Person(user) => Some(user),
        Of::Message(..) | Of::Page(_) => None,
    }
}

pub fn close(s: &mut State) {
    s.profile.card = None;
}

pub fn view(s: &State, cx: &mut Cx<State>) -> Option<El> {
    let card = s.profile.card.as_ref().filter(|card| card.open)?;
    let out = match &card.of {
        Of::Person(user) => profile(s, user, cx)?,
        Of::Message(channel, ts) => cards::over_link(s, channel, *ts)?,
        Of::Page(address) => page(address),
    };
    let out = out.on_hover_change(|s: &mut State, on, tx| {
        if let Some(card) = &mut s.profile.card {
            card.inside = on;
        }
        if !on {
            leave(s, tx);
        }
    });
    let out = match (&card.at, &card.of) {
        (At::Rect(rect), Of::Person(_)) => {
            out.anchored_rect(*rect, Side::Bottom, Align::Start, 6.0)
        }
        (At::Rect(rect), Of::Message(..)) => {
            out.anchored_rect(*rect, Side::Top, Align::Start, 12.0)
        }
        (At::Rect(rect), Of::Page(_)) => out.anchored_rect(*rect, Side::Top, Align::Center, 12.0),
        (At::Key(key), _) => out.anchored(key.clone(), Side::Right, Align::Start, 6.0),
    };
    // Keeps presses on the card away from the messages under it.
    Some(out.cursor(Cursor::Default).on_press(|_: &mut State| {}))
}

/// Where a link leads, with a button that opens it and one that copies it.
fn page(address: &str) -> El {
    let (opened, copied) = (address.to_owned(), address.to_owned());
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(Icon::Link.el(16.0, theme::body()))
        .child(text("Link").font(theme::BODY_BOLD).color(theme::body()))
        .child(spacer())
        .child(
            ui::icon_button("link-card-open", "Open in browser", Icon::External).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    close(s);
                    s.browse(&opened, tx);
                },
            ),
        )
        .child(
            ui::icon_button("link-card-copy", "Copy link", Icon::Copy).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    menus::copy(s, copied.clone(), "the link", tx);
                },
            ),
        );
    ui::surface(col())
        .key("link-card")
        .role("dialog")
        .label("Link")
        .w_fit()
        .min_w(280.0)
        .max_w(400.0)
        .padding(16.0)
        .gap(8.0)
        .radius(8.0)
        .fill(theme::bg())
        .child(head)
        .child(
            text(address.to_owned())
                .font(theme::BODY)
                .color(theme::body())
                .wrap_anywhere()
                .max_lines(5)
                .selectable(true),
        )
}

fn profile(s: &State, user: &Id, cx: &mut Cx<State>) -> Option<El> {
    let user = s.store().user(user).cloned()?;
    let me = user.id == s.store().me;
    let active = s.store().is_active(&user.id);
    let quiet = |words: &str, font, color| {
        (!words.is_empty()).then(|| text(words).font(font).color(color).w_full().truncate())
    };
    let name = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(user.full_name())
                .key("card-name")
                .font(theme::NAME)
                .color(theme::body())
                .shrink()
                .truncate(),
        )
        .child(ui::presence_dot(active, 9.0))
        .children(super::kind(&user))
        .children(
            s.plugins
                .member_tags(&user)
                .into_iter()
                .map(|tag| ui::tag(&tag)),
        );
    let opened = user.id.clone();
    let top = row()
        .w_full()
        .px(16.0)
        .pt(16.0)
        .pb(20.0)
        .gap(12.0)
        .items_start()
        .child(
            ui::avatar(&s.pictures, Some(&user), 72.0)
                .radius(12.0)
                .key("card-photo")
                .role("button")
                .label("View full profile")
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&opened, tx)),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(72.0)
                .justify_center()
                .child(name)
                .children(quiet(&user.title, theme::BODY, theme::time()))
                .children(quiet(&user.pronouns, theme::LABEL, theme::time())),
        );
    let lines = [super::status_line(s, &user), super::time_line(&user, cx)];
    let mut bottom = col()
        .w_full()
        .px(16.0)
        .pt(16.0)
        .pb(16.0)
        .gap(4.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .children(lines.into_iter().flatten());
    let small = |button: El| button.h(28.0).min_w(56.0).radius(4.0);
    let mut buttons = row().w_full().px(2.0).pt(4.0).gap(8.0);
    if me {
        buttons = buttons
            .child(
                ui::small_button("card-status", "Set a status", Look::Plain)
                    .radius(4.0)
                    .grow(1.0)
                    .on_press(super::open_status),
            )
            .child(
                ui::small_button("card-edit", "Edit profile", Look::Plain)
                    .radius(4.0)
                    .grow(1.0)
                    .on_press(|s: &mut State, tx: &mut Tx| super::open_edit(s, tx)),
            );
    } else if !user.deleted {
        let (dm, id) = (user.id.clone(), user.id.clone());
        buttons = buttons.child(
            small(ui::icon_text_button(
                "card-message",
                Icon::Bubble,
                "Message",
            ))
            .grow(1.0)
            .on_press(move |s: &mut State, _: &mut Tx| {
                close(s);
                s.send(Cmd::OpenDm(vec![dm.clone()]));
            }),
        );
        if active && !user.is_bot {
            buttons = buttons.child(
                small(ui::icon_text_button(
                    "card-huddle",
                    Icon::Headphones,
                    "Huddle",
                ))
                .grow(1.0)
                .child(Icon::Down.el(12.0, theme::text()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    crate::huddle::enter_with(s, std::slice::from_ref(&id), tx)
                }),
            );
        } else if !user.is_bot {
            buttons = buttons.child(
                ui::small_button("card-files", "View Files", Look::Plain)
                    .radius(4.0)
                    .grow(1.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        super::open_files(s, &id, tx);
                    }),
            );
        }
        if super::can_be_vip(s, &user) {
            buttons = buttons.child(small(super::vip_button(s, &user.id, "card-vip")));
        }
    }
    bottom = bottom.child(buttons);
    let out = ui::surface(col())
        .key("profile-card")
        .role("dialog")
        .label(user.full_name())
        .w(340.0)
        .radius(8.0)
        .fill(theme::bg())
        .child(top)
        .child(bottom);
    Some(out)
}

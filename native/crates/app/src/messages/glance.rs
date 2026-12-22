//! The larger card that opens over the card of a link while the pointer rests on it.

use rune::{Align, Cursor, El, Side, SurfaceFit, Tx, col, row, text};
use taut_slack::Ts;
use taut_slack::model::{Attachment, Message};

use super::{Spot, body, links};
use crate::state::State;
use crate::{theme, ui};

const WIDTH: f32 = 340.0;
const PICTURE: f32 = 192.0;
/// How many seconds the pointer rests before the card opens.
const REST: f64 = 0.35;
/// How many seconds it has to get from the link to the card.
const LEAVE: f64 = 0.25;
/// Slack cuts the words of the page here.
const MOST: usize = 500;

pub struct Glance {
    spot: Spot,
    ts: Ts,
    id: u32,
    opens: f64,
    open: bool,
    inside: bool,
    closes: Option<f64>,
}

/// The key of the card in the message.
pub fn key(spot: &Spot, ts: Ts, id: u32) -> String {
    format!("link-{}-{id}", spot.key(ts))
}

/// Whether the card in the message leaves something out.
pub fn is_worth_it(attachment: &Attachment) -> bool {
    let picture = attachment.image.is_some() || attachment.thumb.is_some();
    picture || !attachment.body.is_empty() || !attachment.fields.is_empty()
}

/// The pointer came to the card of a link, or left it.
pub fn hover(s: &mut State, spot: &Spot, ts: Ts, id: u32, on: bool, tx: &mut Tx) {
    if !on {
        return leave(s, tx);
    }
    if let Some(glance) = &mut s.messages.glance
        && (&glance.spot, glance.ts, glance.id) == (spot, ts, id)
    {
        glance.closes = None;
        return;
    }
    let opens = tx.clock() + REST;
    s.messages.glance = Some(Glance {
        spot: spot.clone(),
        ts,
        id,
        opens,
        open: false,
        inside: false,
        closes: None,
    });
    tx.wake_at(opens);
}

fn leave(s: &mut State, tx: &mut Tx) {
    match &mut s.messages.glance {
        Some(glance) if glance.open => {
            let closes = tx.clock() + LEAVE;
            glance.closes = Some(closes);
            tx.wake_at(closes);
        }
        glance => *glance = None,
    }
}

/// Opens the card without a pointer.
pub fn open(s: &mut State, spot: &Spot, message: &Message) {
    let attachment = message.attachments.first();
    s.messages.glance = attachment.map(|attachment| Glance {
        spot: spot.clone(),
        ts: message.ts,
        id: attachment.id,
        opens: 0.0,
        open: true,
        inside: false,
        closes: None,
    });
}

/// Returns whether a card was open.
pub fn close(s: &mut State) -> bool {
    s.messages.glance.take().is_some_and(|glance| glance.open)
}

/// Opens or closes the card when its time comes. Returns whether it did.
pub fn tick(s: &mut State, now: f64) -> bool {
    let covered = s.overlay.is_some();
    let Some(glance) = &mut s.messages.glance else {
        return false;
    };
    let gone = !glance.inside && glance.closes.is_some_and(|at| at <= now);
    if gone || covered {
        return close(s);
    }
    if !glance.open && glance.opens <= now {
        glance.open = true;
        return true;
    }
    false
}

pub fn view(s: &State) -> Option<El> {
    let glance = s.messages.glance.as_ref().filter(|glance| glance.open)?;
    let store = s.store();
    let messages = &super::timeline(&store, &glance.spot)?.messages;
    let at = messages.binary_search_by_key(&glance.ts, |message| message.ts);
    let mut attachments = messages.get(at.ok()?)?.attachments.iter();
    let attachment = attachments.find(|attachment| attachment.id == glance.id)?;

    let title = attachment.title.as_deref().unwrap_or_default();
    let title = text(taut_slack::emoji::replace_shortcodes(title))
        .font(theme::CARD_TITLE)
        .color(theme::text())
        .w_full()
        .wrap();
    let mut words = body::plain(s, &attachment.body);
    if let Some((end, _)) = words.char_indices().nth(MOST) {
        words.truncate(end);
    }
    let words = (!words.trim().is_empty()).then(|| {
        text(words.trim().to_owned())
            .font(theme::CAPTION)
            .color(theme::muted())
            .w_full()
            .wrap()
            .max_lines(5)
    });
    let head = col()
        .w_full()
        .px(12.0)
        .pt(12.0)
        .child(title.mb(2.0))
        .children(words)
        .children((!attachment.fields.is_empty()).then(|| fields(s, attachment)))
        .children(links::site(s, attachment, None, None).map(|site| site.pt(8.0)));

    let picture = attachment.image.as_ref().map(|image| image.url.as_str());
    let picture = picture.or(attachment.thumb.as_deref());
    let picture = picture
        .filter(|_| store.prefs.show_linked_media)
        .map(|url| {
            let place = rune::el().w_full().h(PICTURE).mt(12.0);
            let place = place.fill(theme::surface());
            match s.pictures.get(url) {
                Some(picture) => place.pixels_fit(picture.pixels(), SurfaceFit::Fill),
                None => place,
            }
        });
    let end = picture.unwrap_or_else(|| rune::el().h(12.0));
    let card = ui::surface(col())
        .key("glance")
        .role("dialog")
        .label("Preview of the link")
        .w(WIDTH)
        .radius(8.0)
        .clip_rounded(8.0)
        .cursor(Cursor::Default)
        .on_hover_change(|s: &mut State, on, tx| {
            if let Some(glance) = &mut s.messages.glance {
                glance.inside = on;
            }
            if !on {
                leave(s, tx);
            }
        })
        // Keeps presses away from what is under the card.
        .on_press(|_: &mut State| {})
        .child(head)
        .child(end);
    let key = key(&glance.spot, glance.ts, glance.id);
    Some(card.anchored(key, Side::Top, Align::Center, 12.0))
}

fn fields(s: &State, attachment: &Attachment) -> El {
    let field = |(name, content): &(String, _)| {
        let line = |words: String, font, color| {
            let line = text(words).font(font).color(color);
            line.w_full().wrap()
        };
        col()
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .child(line(name.clone(), theme::SMALL_BOLD, theme::text()))
            .child(line(body::plain(s, content), theme::SMALL, theme::muted()))
    };
    let lines = attachment.fields.chunks(2).map(|pair| {
        let filler = (pair.len() < 2).then(|| rune::el().grow(1.0).flex_basis(0.0));
        let line = row().w_full().gap(8.0).items_start();
        line.children(pair.iter().map(field)).children(filler)
    });
    col().w_full().mt(4.0).pt(2.0).children(lines)
}

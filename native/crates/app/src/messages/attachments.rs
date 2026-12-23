//! Link previews, quoted messages and what bots attach.

use rune::{Color, Cursor, El, Tx, col, el, row, text};
use taut_slack::body::{Block, cut};
use taut_slack::model::{Attachment, ChannelKind, Field, Message};
use taut_slack::{Id, Ts};

use super::body::{self, Paint};
use super::{Spot, files, links, when};
use crate::blocks::Host;
use crate::icons::Icon;
use crate::state::State;
use crate::{blocks, theme, ui};

const MAX_WIDTH: f32 = 600.0;
const CARD_WIDTH: f32 = 716.0;
/// What Slack shows of a shared message before "Show more".
const MOST_CHARS: usize = 700;
const MOST_LINES: usize = 5;

pub fn view(s: &State, spot: &Spot, message: &Message, held: Option<&str>) -> Vec<El> {
    let key = (spot.channel.clone(), message.ts);
    if let Some(label) = held
        && !message.attachments.is_empty()
        && !s.messages.released.contains(&key)
    {
        return vec![
            ui::button("show-previews", label, ui::Look::Plain)
                .self_start()
                .my(4.0)
                .on_press(move |s: &mut State| {
                    s.messages.released.insert(key.clone());
                }),
        ];
    }
    message
        .attachments
        .iter()
        .filter(|attachment| shows(s, attachment))
        .enumerate()
        .map(|(at, attachment)| {
            let card = one(s, spot, message, attachment);
            let first = at == 0 && links::kind(attachment).is_some();
            let card = if first { card.mt(4.0) } else { card };
            if attachment.pretext.is_empty() {
                return card;
            }
            let paint = Paint {
                color: theme::text(),
                ..Paint::default()
            };
            let above = body::draw(s, &attachment.pretext, paint);
            col().w_full().items_start().children(above).child(card)
        })
        .collect()
}

/// Slack's 20 MB, over which a linked picture stays closed.
const MOST_BYTES: u64 = 20 << 20;

/// Whether the user wants to see this preview of a link.
fn shows(s: &State, attachment: &Attachment) -> bool {
    let prefs = s.store().prefs;
    let linked = attachment.from_url.is_some() && attachment.quoted_ts.is_none();
    let media = attachment.image.is_some() || attachment.player.is_some();
    !linked || prefs.show_previews || media && prefs.show_linked_media
}

fn one(s: &State, spot: &Spot, message: &Message, attachment: &Attachment) -> El {
    if let Some(kind) = links::kind(attachment) {
        let media = s.store().prefs.show_linked_media;
        return links::view(s, spot, message, attachment, kind, media);
    }
    // The card of a person stands alone.
    if let [Block::Contact(user)] = &attachment.body[..] {
        return super::apps::contact(s, user);
    }
    let bar = attachment
        .color
        .as_deref()
        .and_then(theme::color)
        .unwrap_or(theme::border());
    let quoted = attachment.quoted_ts.is_some() && attachment.quoted_channel.is_some();
    let mut content = col().grow(1.0).shrink().min_w(0.0).items_start();
    content = if quoted {
        content.gap(4.0).child(header(s, attachment))
    } else {
        content.pl(12.0).children(author(s, attachment))
    };
    if let Some(title) = &attachment.title {
        content = content.child(heading(title, attachment));
    }
    let paint = Paint {
        color: theme::text(),
        jumbo: false,
        host: Some(Host::Message(&spot.channel, message)),
        ..Paint::default()
    };
    let user = attachment.quoted_user.as_ref().filter(|_| quoted);
    let veiled = user.is_some_and(|user| s.store().is_hidden(user));
    if veiled {
        let words = text(super::row::HIDDEN)
            .font(theme::BODY)
            .color(theme::muted());
        return card(attachment, content.child(words.w_full().wrap()));
    }
    let opened = (spot.channel.clone(), message.ts, attachment.id);
    let is_open = s.messages.opened.contains(&opened);
    let short = quoted
        .then(|| cut(&attachment.body, MOST_CHARS, MOST_LINES))
        .flatten();
    let shown = short.as_ref().filter(|_| !is_open);
    let mut text = body::draw(s, shown.unwrap_or(&attachment.body), paint);
    if short.is_some() {
        text.push(more(is_open, opened));
    }
    if quoted {
        text = vec![col().w_full().items_start().children(text)];
    }
    content = match &attachment.thumb {
        Some(thumb) if attachment.image.is_none() => content.child(
            row()
                .w_full()
                .gap(16.0)
                .items_start()
                .child(col().grow(1.0).shrink().children(text))
                .child(files::square(s, thumb, 80.0, 8.0).mt(5.0)),
        ),
        _ => content.children(text),
    };
    if !attachment.fields.is_empty() {
        content = content.child(fields(s, attachment));
    }
    let prefs = s.store().prefs;
    let key = (spot.channel.clone(), message.ts);
    let fits = prefs.show_large_media
        || attachment.image_bytes <= MOST_BYTES
        || s.messages.released.contains(&key);
    let linked = attachment.from_url.is_some();
    let shown = !linked || prefs.show_linked_media && fits;
    if linked && prefs.show_linked_media && !fits {
        let size = attachment.image_bytes >> 20;
        content = content.child(
            ui::link("show-large", &format!("Show the picture ({size} MB)"))
                .mt(4.0)
                .on_press(move |s: &mut State| {
                    s.messages.released.insert(key.clone());
                }),
        );
    }
    if let Some(image) = attachment.image.as_ref().filter(|_| shown) {
        content = content.child(files::picture(s, image).mt(5.0));
    }
    content = content.children(files::of_attachment(s, spot, message.ts, attachment));
    if !attachment.actions.is_empty() {
        let controls = attachment.actions.iter();
        let controls = controls.map(|control| blocks::control(s, paint.host, control, false));
        let row = row().w_full().flex_wrap().gap(8.0).my(4.0).items_start();
        content = content.child(row.children(controls));
    }
    let mut out = if quoted {
        card(attachment, content)
    } else {
        frame(bar, content.children(footer(s, attachment)))
    };
    // Slack lets authors take the preview of a link away again.
    let mine = message.user.as_ref() == Some(&s.store().me);
    if mine && attachment.from_url.is_some() {
        let (channel, ts, id) = (spot.channel.clone(), message.ts, attachment.id);
        out = out.child(
            el().key(format!("remove-preview-{id}"))
                .role("button")
                .label("Remove the preview")
                .help("Remove the preview")
                .cursor(Cursor::Pointer)
                .pin(Some(-20.0), Some(2.0), None, None)
                .size(18.0, 18.0)
                .center()
                .group_opacity(0.0, 1.0)
                .child(Icon::Close.el(14.0, theme::faint()))
                .on_press(move |s: &mut State| {
                    let cmd = s.store_mut().remove_attachment(&channel, ts, id);
                    s.send(cmd);
                }),
        );
    }
    out
}

/// The bar at the left side and what stands beside it.
fn frame(bar: Color, content: El) -> El {
    row()
        .w_full()
        .max_w(MAX_WIDTH)
        .mt(4.0)
        .mb(4.0)
        .hover_group()
        .child(el().w(4.0).self_stretch().radius(8.0).fill(bar))
        .child(content)
}

/// The card of a shared message. A press on it opens the message.
fn card(attachment: &Attachment, content: El) -> El {
    let url = attachment.from_url.clone();
    let place = attachment.quoted_channel.clone().zip(attachment.quoted_ts);
    row()
        .w_full()
        .max_w(CARD_WIDTH)
        .mt(4.0)
        .mb(8.0)
        .hover_group()
        .padding(13.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .hover_border(theme::edge())
        .key(format!("quoted-open-{}", attachment.id))
        .role("link")
        .label("View message")
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| match (&url, &place) {
            (Some(url), _) => body::follow(s, url, tx),
            (None, Some((channel, ts))) => s.open_message(channel, *ts, tx),
            _ => {}
        })
        .child(content)
}

fn more(is_open: bool, key: (Id, Ts, u32)) -> El {
    let (label, icon) = if is_open {
        ("Show less", Icon::Up)
    } else {
        ("Show more", Icon::Down)
    };
    row()
        .key(format!("quoted-more-{}", key.2))
        .role("button")
        .label(label)
        .cursor(Cursor::Pointer)
        .h(20.0)
        .mt(4.0)
        .items_center()
        .child(text(label).font(theme::CAPTION_BOLD).color(theme::link()))
        .child(icon.el(20.0, theme::link()))
        .on_press(move |s: &mut State| {
            if !s.messages.opened.remove(&key) {
                s.messages.opened.insert(key.clone());
            }
        })
}

/// Who wrote a shared message, when and where.
fn header(s: &State, attachment: &Attachment) -> El {
    let user = attachment.quoted_user.clone();
    let veiled = user.as_ref().is_some_and(|user| s.store().is_hidden(user));
    let known = user.as_ref().and_then(|user| s.store().user(user).cloned());
    let picture = match &attachment.author_icon {
        _ if veiled => el()
            .size(36.0, 36.0)
            .center()
            .child(Icon::PersonOff.el(20.0, theme::time())),
        Some(icon) if known.is_none() => files::square(s, icon, 36.0, 8.0),
        _ => ui::avatar(&s.pictures, known.as_deref(), 36.0),
    };
    let name = match &user {
        _ if veiled => "Name hidden".to_owned(),
        Some(user) => s.user_name(user).to_string(),
        None => attachment.author.clone().unwrap_or_default(),
    };
    let name = text(name)
        .font(theme::NAME)
        .color(theme::text())
        .shrink()
        .truncate();
    let name = match user.filter(|_| !veiled) {
        Some(user) => name
            .key("quoted-author")
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&user, tx)),
        None => name,
    };
    let hours_24 = s.store().prefs.hours_24;
    let time = attachment.quoted_ts.map(|ts| {
        text(when::compact(ts.secs(), hours_24))
            .font(theme::SMALL)
            .color(theme::faint())
            .help(when::short(ts.secs(), hours_24))
    });
    let byline = row().w_full().gap(8.0).items_baseline();
    let words = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .mt(-4.0)
        .child(byline.child(name).children(time))
        .child(source(s, attachment));
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(picture)
        .child(words)
}

/// Where a shared message is from.
fn source(s: &State, attachment: &Attachment) -> El {
    let part = |words: String| text(words).font(theme::CAPTION).color(theme::faint());
    let line = row().w_full().h(19.5).gap(3.0).mb(4.0).items_center();
    let id = attachment.quoted_channel.as_ref();
    let known = id.and_then(|id| s.store().channel(id).cloned());
    let Some(channel) = known else {
        let words = attachment.footer.clone();
        return line.child(
            part(words.unwrap_or_else(|| "From a private conversation".into()))
                .shrink()
                .truncate(),
        );
    };
    if channel.is_dm() {
        return line.child(part("Direct Message".into()));
    }
    let start = match attachment {
        _ if attachment.is_reply => "From a thread in",
        _ if attachment.is_root => "Thread in",
        _ => "Posted in",
    };
    let icon = match channel.kind {
        ChannelKind::Private => Some(Icon::LockFilled),
        ChannelKind::Public => Some(Icon::Hash),
        _ => None,
    };
    let name = row()
        .shrink()
        .min_w(0.0)
        .gap(2.0)
        .items_center()
        .children(icon.map(|icon| icon.el(13.0, theme::faint())))
        .child(
            part(s.channel_name(&channel.id).to_string())
                .shrink()
                .truncate(),
        );
    line.child(part(start.into())).child(name)
}

fn author(s: &State, attachment: &Attachment) -> Option<El> {
    let icon = attachment.author_icon.as_ref();
    let name = text(attachment.author.clone()?)
        .font(if icon.is_some() {
            theme::BODY_BOLD
        } else {
            theme::NAME
        })
        .color(theme::text())
        .shrink()
        .truncate();
    let name = match attachment.author_link.clone() {
        Some(url) => name
            .key(format!("author-{}", attachment.id))
            .role("link")
            .help(url.clone())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| body::follow(s, &url, tx)),
        None => name,
    };
    let line = row().w_full().gap(8.0).items_center();
    let icon = icon.map(|icon| files::square(s, icon, 16.0, 2.0));
    Some(line.children(icon).child(name))
}

fn heading(title: &str, attachment: &Attachment) -> El {
    let title = taut_slack::emoji::replace_shortcodes(title);
    let link = attachment.title_link.clone();
    let color = if link.is_some() {
        theme::link()
    } else {
        theme::text()
    };
    let label = text(title)
        .font(theme::BODY_BOLD)
        .color(color)
        .max_w_full()
        .wrap_anywhere();
    match link {
        Some(url) => label
            .key(format!("title-{}", attachment.id))
            .role("link")
            .help(url.clone())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| body::follow(s, &url, tx)),
        None => label.selectable(true),
    }
}

fn fields(s: &State, attachment: &Attachment) -> El {
    let mut grid = col().w_full().gap(8.0).my(4.0);
    let paint = Paint {
        color: theme::text(),
        jumbo: false,
        ..Paint::default()
    };
    let field = |field: &Field| {
        col()
            .grow(1.0)
            .shrink()
            .child(
                text(field.title.clone())
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .w_full()
                    .wrap()
                    .selectable(true),
            )
            .children(body::draw(s, &field.text, paint))
    };
    for pair in attachment.field_rows() {
        let mut line = row().w_full().gap(12.0).items_start();
        for one in pair {
            line = line.child(field(one));
        }
        if pair.len() == 1 && pair[0].is_short {
            line = line.child(el().grow(1.0));
        }
        grid = grid.child(line);
    }
    grid
}

fn footer(s: &State, attachment: &Attachment) -> Option<El> {
    let time = attachment
        .footer_time
        .filter(|_| attachment.quoted_ts.is_none());
    let time = time.map(|secs| {
        // Only the last days are worth a clock.
        if when::today() - when::day(secs) > 1 {
            return when::month_day(secs);
        }
        when::short(secs, s.store().prefs.hours_24)
    });
    let words = match (attachment.footer.clone(), time) {
        (Some(footer), Some(time)) => format!("{footer} | {time}"),
        (footer, time) => footer.or(time)?,
    };
    let icon = attachment.footer_icon.as_ref();
    let line = row().w_full().pt(5.0).pb(2.5).gap(4.0).items_center();
    Some(
        line.children(icon.map(|icon| files::square(s, icon, 16.0, 2.0)))
            .child(
                text(taut_slack::emoji::replace_shortcodes(&words))
                    .font(theme::SMALL)
                    .color(theme::faint())
                    .shrink()
                    .wrap()
                    .selectable(true),
            ),
    )
}

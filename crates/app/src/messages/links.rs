//! The cards that Slack draws for links to other sites.

use rune::{Cursor, El, SurfaceFit, Tx, col, el, row, text};
use taut_slack::model::{Attachment, Message};

use super::{Spot, body, files, glance};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::theme;

const WIDTH: f32 = 716.0;
const SIDE: f32 = 106.0;
/// The side of the picture's place where there is no text.
const SHORT: f32 = 80.0;
/// Posts and videos have their picture below the words.
const TALL_WIDTH: f32 = 358.0;
const TALL_PICTURE: f32 = 200.0;

/// Which card a link gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The picture stands at the right side of the words.
    Page,
    Video,
    Music,
    Post,
    /// Only a picture.
    Picture,
}

/// The same choice as in Slack's client. None for what apps attach and for quoted messages.
pub fn kind(attachment: &Attachment) -> Option<Kind> {
    let original = attachment.original_url.as_ref()?;
    if attachment.is_built || attachment.quoted_ts.is_some() && attachment.quoted_channel.is_some()
    {
        return None;
    }
    let service = attachment.service.as_deref().unwrap_or_default();
    let service = service.to_lowercase();
    let has = |names: &[&str]| names.iter().any(|name| service.contains(name));
    if has(&["twitter", "bluesky"]) {
        return Some(Kind::Post);
    }
    if service == "youtube" || service == "loom" || has(&["vimeo", "wistia"]) {
        return Some(Kind::Video);
    }
    if service == "spotify" || service == "bandcamp" || has(&["apple music", "applemusic"]) {
        return Some(Kind::Music);
    }
    let bare = attachment.body.is_empty();
    let picture = attachment.image.as_ref().filter(|_| !attachment.is_video);
    if let Some(picture) = picture.filter(|_| bare && attachment.actions.is_empty()) {
        let path = picture.url.split(['?', '#']).next().unwrap_or_default();
        if attachment.title.is_none() || path.to_lowercase().ends_with(".gif") {
            return Some(Kind::Picture);
        }
    }
    let named = attachment.author.is_some() || attachment.author_icon.is_some();
    let worded = attachment.title.is_some() || !bare && named;
    let foreign = attachment.by_app || original.contains("//grafana.");
    (worded && !foreign && attachment.actions.is_empty()).then_some(Kind::Page)
}

/// `media` is false where the user does not want to see pictures from links.
pub fn view(
    s: &State,
    spot: &Spot,
    message: &Message,
    attachment: &Attachment,
    kind: Kind,
    media: bool,
) -> El {
    let picture = attachment.image.as_ref().map(|image| image.url.as_str());
    let picture = picture.or(attachment.thumb.as_deref()).filter(|_| media);
    let card = match kind {
        Kind::Page => page(s, attachment, picture, spot.is_narrow(s)),
        Kind::Video | Kind::Music | Kind::Post => tall(s, attachment, kind, picture),
        Kind::Picture => {
            let Some(image) = attachment.image.as_ref().filter(|_| media) else {
                return el();
            };
            files::fitted(s, image, [TALL_WIDTH; 2], 12.0)
        }
    };
    let title = attachment.title.clone().unwrap_or_default();
    let link = attachment.title_link.clone();
    let link = link.or(attachment.original_url.clone()).unwrap_or_default();
    let copied = link.clone();
    let id = attachment.id;
    let remove = is_removable(s, message, attachment).then(|| remover(spot, message, id));
    let card = card
        .mb(6.0)
        .on_secondary_press(move |s: &mut State, at, tx| {
            let link = copied.clone();
            let copy = Item::plain("Copy link", move |s, tx| {
                menus::copy(s, link.clone(), "the link", tx);
            });
            let mut rows = Vec::new();
            if let Some(remove) = remove.clone() {
                rows.push(Item::plain("Remove preview", move |s, _| remove(s)).into());
                rows.push(Row::Line);
            }
            rows.push(copy.into());
            menus::show(s, rows, [at.x, at.y], tx);
        });
    if kind == Kind::Picture {
        return removable(s, spot, message, attachment, card);
    }
    let card = card
        .key(glance::key(spot, message.ts, id))
        .role("link")
        .label(title)
        .radius(12.0)
        .border(1.0, theme::border())
        .fill(theme::bg())
        .hover_border(theme::edge())
        .hover_group()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            glance::close(s);
            body::follow(s, &link, tx);
        });
    let card = if kind == Kind::Page && glance::is_worth_it(attachment) {
        let (spot, ts) = (spot.clone(), message.ts);
        card.on_hover_change(move |s: &mut State, on, tx| glance::hover(s, &spot, ts, id, on, tx))
    } else {
        card
    };
    removable(s, spot, message, attachment, card)
}

/// Slack lets authors take the preview of a link away again.
fn is_removable(s: &State, message: &Message, attachment: &Attachment) -> bool {
    message.user.as_ref() == Some(&s.store().me) && attachment.from_url.is_some()
}

fn remover(spot: &Spot, message: &Message, id: u32) -> impl Fn(&mut State) + Clone + 'static {
    let (channel, ts) = (spot.channel.clone(), message.ts);
    move |s| {
        let cmd = s.store_mut().remove_attachment(&channel, ts, id);
        s.send(cmd);
    }
}

/// Puts a button on the corner of a preview that takes it away, where the user may do that.
/// Slack's button is white in the dark theme. This one has the look of the buttons over a message.
pub(super) fn removable(
    s: &State,
    spot: &Spot,
    message: &Message,
    attachment: &Attachment,
    preview: El,
) -> El {
    if !is_removable(s, message, attachment) {
        return preview;
    }
    let id = attachment.id;
    let remove = remover(spot, message, id);
    let cross = cross(format!("remove-preview-{id}"), "Remove preview");
    let cross = cross.on_press(move |s: &mut State| remove(s));
    preview.hover_group().child(cross)
}

/// The button on the corner of what a message holds, which shows under the pointer.
pub(super) fn cross(key: String, label: &str) -> El {
    el().key(key)
        .role("button")
        .label(label.to_owned())
        .help(label.to_owned())
        .cursor(Cursor::Pointer)
        .pin(None, Some(-9.0), Some(-9.0), None)
        .size(20.0, 20.0)
        .radius(10.0)
        .center()
        .fill(theme::bg())
        .hover_fill(theme::surface())
        .border(1.0, theme::border())
        .hover_border(theme::edge())
        .group_opacity(0.0, 1.0)
        .child(Icon::Close.el(12.0, theme::time()))
}

pub(super) fn name(attachment: &Attachment) -> El {
    let title = attachment.title.as_deref().unwrap_or_default();
    text(taut_slack::emoji::replace_shortcodes(title))
        .font(theme::CARD_TITLE)
        .color(theme::text())
}

fn title(attachment: &Attachment) -> El {
    name(attachment).shrink().truncate()
}

fn words(s: &State, attachment: &Attachment, lines: usize) -> Option<El> {
    let words = body::plain(s, &attachment.body);
    let words = words.trim();
    (!words.is_empty()).then(|| {
        text(words.to_owned())
            .font(theme::CAPTION)
            .color(theme::muted())
            .w_full()
            .wrap()
            .max_lines(lines)
    })
}

/// The site, with its picture.
pub(super) fn site(
    s: &State,
    attachment: &Attachment,
    sign: Option<Icon>,
    name: Option<&str>,
) -> Option<El> {
    let name = name.or(attachment.footer.as_deref());
    let name = name.or(attachment.service.as_deref());
    let name = name.or(attachment.author.as_deref())?;
    let icon = attachment.service_icon.as_deref();
    let icon = icon.or(attachment.author_icon.as_deref().filter(|_| sign.is_none()));
    let icon = icon.map(|url| files::square(s, url, 16.0, 4.0));
    let icon = icon.or_else(|| sign.map(|sign| sign.el(16.0, theme::faint())));
    Some(
        row().w_full().gap(8.0).items_center().children(icon).child(
            text(name.to_owned())
                .font(theme::CAPTION)
                .color(theme::faint())
                .shrink()
                .truncate(),
        ),
    )
}

fn page(s: &State, attachment: &Attachment, picture: Option<&str>, narrow: bool) -> El {
    let words = words(s, attachment, 2);
    let short = words.is_none() && picture.is_none();
    let words = words.filter(|_| !narrow);
    let title = if narrow {
        name(attachment).wrap().max_lines(2)
    } else {
        title(attachment)
    };
    let side = if short { SHORT } else { SIDE };
    let gap = if words.is_some() { 4.0 } else { 0.0 };
    let left = col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(side)
        .px(12.0)
        .justify_center()
        .child(title.w_full().mb(4.0))
        .children(words)
        .children(site(s, attachment, None, None).map(|site| site.pt(gap)));
    let right = el()
        .size(side, side)
        .center()
        .clip_corners([0.0, 11.0, 11.0, 0.0]);
    let right = match picture {
        Some(url) => {
            let right = right.fill(theme::surface());
            match s.pictures.get(url) {
                Some(picture) => right.pixels_fit(picture.pixels(), SurfaceFit::Fill),
                None => right,
            }
        }
        None => right
            .fill(theme::hex(0xe8_e8_e8))
            .child(Icon::Image.el(if short { 18.0 } else { 24.0 }, theme::hex(0x9a_9b_9e))),
    };
    let line = el().w(1.0).self_stretch().fill(theme::border());
    row()
        .w_full()
        .max_w(WIDTH)
        .px(1.0)
        .py(1.0)
        .child(left)
        .child(line)
        .child(right)
}

fn tall(s: &State, attachment: &Attachment, kind: Kind, picture: Option<&str>) -> El {
    let faint = |words: &str| {
        text(words.to_owned())
            .font(theme::CAPTION)
            .color(theme::faint())
            .truncate()
    };
    let author = attachment.by.as_deref();
    let service = attachment.service.as_deref().unwrap_or_default();
    let top = if kind == Kind::Post {
        let bluesky = service.eq_ignore_ascii_case("bluesky");
        let (name, by) = if bluesky {
            (author.unwrap_or(service), attachment.by_sub.as_deref())
        } else {
            (attachment.title.as_deref().unwrap_or(service), author)
        };
        let name = text(name.to_owned())
            .font(theme::CARD_TITLE)
            .color(theme::text())
            .shrink()
            .truncate();
        row()
            .w_full()
            .gap(4.0)
            .items_center()
            .child(name)
            .children(by.map(|by| faint(&format!("| {by}")).shrink()))
    } else {
        col()
            .w_full()
            .child(title(attachment).w_full())
            .children(author.map(|by| faint(by).w_full()))
    };
    let (sign, name) = match kind {
        Kind::Post if service.eq_ignore_ascii_case("bluesky") => (Icon::Globe, Some("bsky.app")),
        Kind::Post => (Icon::Globe, Some("x.com")),
        _ => (Icon::Play, attachment.service.as_deref()),
    };
    let gap = if kind == Kind::Post { 8.0 } else { 4.0 };
    let above = if kind == Kind::Post { 8.0 } else { 0.0 };
    let words = words(s, attachment, 6);
    let below = if words.is_some() { gap } else { 0.0 };
    let words = words.map(|words| words.mt(above));
    let site = site(s, attachment, Some(sign), name).map(|site| site.pt(below));
    let head = col()
        .w_full()
        .px(12.0)
        .py(12.0)
        .child(top.mb(4.0))
        .children(words)
        .children(site);
    let below = picture.map(|url| {
        let place = el()
            .w_full()
            .h(TALL_PICTURE)
            .center()
            .fill(theme::surface())
            .clip_corners([0.0, 0.0, 11.0, 11.0]);
        let place = match s.pictures.get(url) {
            Some(picture) => place.pixels_fit(picture.pixels(), SurfaceFit::Fill),
            None => place,
        };
        if kind == Kind::Post && !attachment.is_video {
            return place;
        }
        place.child(
            el().size(100.0, 88.0)
                .center()
                .radius(12.0)
                .fill(theme::alpha(theme::hex(0), 0.4))
                .child(Icon::Play.el(50.0, theme::white(0.7))),
        )
    });
    col()
        .w_full()
        .max_w(TALL_WIDTH)
        .px(1.0)
        .py(1.0)
        .child(head)
        .children(below)
}

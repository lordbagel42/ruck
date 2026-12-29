//! Files and pictures in messages.

use ruck_slack::model::{Attachment, File, Message};
use ruck_slack::{Id, Ts, body};
use rune::{Cursor, El, Shape, SurfaceFit, Tx, canvas, col, el, rich, row, text};

use super::{Spot, code, email, links, media, source, viewer};
use crate::icons::Icon;
use crate::state::State;
use crate::{downloads, theme, ui};

/// The room a picture gets in a message.
const MAX: [f32; 2] = [600.0, 235.0];
/// The height of a line of pictures.
const GROUP_HEIGHT: f32 = 240.0;
const GROUP_CARD: f32 = 328.0;
const CARD: f32 = 426.0;
const CANVAS_CARD: f32 = 594.0;
/// Lines of a snippet that show before the reader asks for more.
const SNIPPET_LINES: usize = 10;

/// The size a picture gets inside `max`. It never grows.
fn fit([width, height]: [u32; 2], max: [f32; 2]) -> [f32; 2] {
    let (width, height) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max[0] / width).min(max[1] / height).min(1.0);
    [(width * scale).max(24.0), (height * scale).max(24.0)]
}

/// A picture in its place, which has the right size before the picture arrives.
fn image(s: &State, url: &str, size: [u32; 2], max: [f32; 2], radius: f32) -> El {
    let known = size[0] > 0 && size[1] > 0;
    let size = if known {
        size
    } else {
        s.pictures
            .get(url)
            .and_then(|picture| picture.size())
            .unwrap_or([360, 240])
    };
    let [width, height] = fit(size, max);
    let place = el().w(width).max_w_full().aspect_ratio(width / height);
    paint(s, url, place, radius)
}

/// Fills a place with a picture and an edge.
pub fn paint(s: &State, url: &str, place: El, radius: f32) -> El {
    let mut out = place.radius(radius).fill(theme::surface());
    match s.pictures.get(url) {
        Some(picture) if picture.failed() => {
            out = out.center().child(Icon::Image.el(24.0, theme::faint()));
        }
        Some(picture) => out = out.pixels_fit(picture.pixels(), SurfaceFit::Fill),
        None => {}
    }
    // A child draws the edge, because the picture would cover the element's own.
    out.child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(radius)
            .border(1.0, theme::border())
            .a11y_hidden(),
    )
}

/// A small picture that is cropped to a square. It has no role, because the words beside it say
/// what it is.
pub fn square(s: &State, url: &str, size: f32, radius: f32) -> El {
    let square = el().size(size, size).radius(radius).fill(theme::surface());
    match s.pictures.get(url) {
        Some(picture) => square.pixels_fit(picture.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

/// A picture of a message, small and without a press of its own.
pub fn small(s: &State, file: &File, max: [f32; 2]) -> El {
    let size = [file.original_w, file.original_h];
    image(s, file.picture_url(), size, max, 6.0)
        .role("img")
        .label(file.spoken().to_owned())
}

/// A picture from a block or a link preview. A press shows it large.
pub fn picture(s: &State, picture: &body::Picture) -> El {
    fitted(s, picture, MAX, 8.0)
}

/// The same with another largest size and other corners.
pub fn fitted(s: &State, picture: &body::Picture, max: [f32; 2], radius: f32) -> El {
    let shown = picture.clone();
    image(
        s,
        &picture.url,
        [picture.width, picture.height],
        max,
        radius,
    )
    .key(format!("picture-{}", picture.url))
    .role("button")
    .label(picture.alt.clone())
    .cursor(Cursor::ZoomIn)
    .on_press(move |s: &mut State, tx: &mut Tx| viewer::open_picture(s, &shown, tx))
}

/// The files of a message. `under_words` tells whether its text stands above them.
pub fn view(s: &State, spot: &Spot, message: &Message, under_words: bool) -> Vec<El> {
    let own = message.user.as_ref() == Some(&s.store().me) && !message.ephemeral;
    list(s, spot, message, &message.files, under_words, own)
}

/// The files of a quoted message.
pub fn of_attachment(
    s: &State,
    spot: &Spot,
    message: &Message,
    attachment: &Attachment,
) -> Vec<El> {
    list(s, spot, message, &attachment.files, true, false)
}

/// A file on its own, outside a message.
pub fn single(s: &State, file: &File) -> El {
    large(s, file, MAX)
}

/// The same with another largest size for a picture.
pub fn large(s: &State, file: &File, max: [f32; 2]) -> El {
    if file.file_access == "check_file_info" {
        s.store().want(&file.id);
    }
    if file.is_image() {
        let shown = body::Picture {
            url: file.picture_url().to_owned(),
            alt: file.spoken().to_owned(),
            width: file.original_w,
            height: file.original_h,
        };
        fitted(s, &shown, max, 8.0)
    } else {
        card(s, file, CARD)
    }
}

/// `own` puts a button on each file that takes it away.
fn list(
    s: &State,
    spot: &Spot,
    message: &Message,
    files: &[File],
    under_words: bool,
    own: bool,
) -> Vec<El> {
    let (channel, ts) = (&spot.channel, message.ts);
    let me = s.store().me.clone();
    let removable = |file: &File, shown: El| match own && file.trouble().is_none() {
        true => shown.hover_group().child(remover(spot, message, file, &me)),
        false => shown,
    };
    let Some(first) = files.first() else {
        return Vec::new();
    };
    for file in files {
        if file.file_access == "check_file_info" {
            s.store().want(&file.id);
        }
    }
    // Without pictures in line, the reader opens each one.
    let folded = s.messages.folded.contains(&first.id) == s.store().prefs.show_files;
    let mut out = vec![files_title(files, folded, under_words)];
    if folded {
        return out;
    }
    let images: Vec<&File> = files.iter().filter(|file| file.is_image()).collect();
    match images.as_slice() {
        [] => {}
        [file] => {
            let size = [file.original_w, file.original_h];
            let picture = image(s, file.picture_url(), size, MAX, 8.0);
            let picture = removable(file, thumbnail(channel, ts, file, picture));
            out.push(row().w_full().child(picture));
        }
        images => {
            for line in lines(images) {
                if let [file] = line.as_slice() {
                    let size = [file.original_w, file.original_h];
                    let picture = image(s, file.picture_url(), size, MAX, 8.0);
                    let picture = removable(file, thumbnail(channel, ts, file, picture));
                    out.push(row().w_full().mb(8.0).child(picture));
                    continue;
                }
                let shapes: f32 = line.iter().map(|file| shape(file)).sum();
                let mut group = row()
                    .w_full()
                    .max_w(GROUP_HEIGHT * shapes)
                    .aspect_ratio(shapes)
                    .gap(8.0)
                    .mb(8.0)
                    .items_stretch();
                for file in line {
                    let place = el().w(0.0).grow(shape(file));
                    let picture = paint(s, file.picture_url(), place, 8.0);
                    group = group.child(removable(file, thumbnail(channel, ts, file, picture)));
                }
                out.push(group);
            }
        }
    }
    let mut cards = row().w_full().flex_wrap().gap(8.0);
    let mut count = 0;
    let width = if files.len() == 1 { CARD } else { GROUP_CARD };
    for file in files.iter().filter(|file| !file.is_image()) {
        if file.is_snippet() {
            out.push(removable(file, snippet(s, file)));
            continue;
        }
        if file.is_email() && file.trouble().is_none() {
            out.push(removable(file, email::view(s, file)));
            continue;
        }
        if file.is_audio() && file.trouble().is_none() {
            out.push(removable(file, media::audio(s, spot, ts, file, CARD)));
            continue;
        }
        if file.is_video() && file.trouble().is_none() {
            let size = file.video_size();
            let picture = image(s, &file.thumb_video, size, MAX, 8.0);
            let width = fit(size, MAX)[0];
            out.push(row().w_full().child(removable(
                file,
                media::video(s, spot, ts, file, picture, width),
            )));
            out.extend(media::transcript(file, &spot.key(ts)));
            continue;
        }
        count += 1;
        cards = cards.child(if let Some(trouble) = file.trouble() {
            gone(file, trouble, width)
        } else {
            let width = match file.filetype.as_str() {
                "quip" if files.len() == 1 => CANVAS_CARD,
                "list" => GROUP_CARD,
                _ => width,
            };
            removable(file, card(s, file, width))
        });
    }
    if count > 0 {
        out.push(cards);
    }
    let last = out.pop();
    out.extend(last.map(|last| last.mb(4.0)));
    out
}

/// The button that deletes a file of the user, or takes another one out of their message.
fn remover(spot: &Spot, message: &Message, file: &File, me: &Id) -> El {
    // Canvases and lists live on their own. A message only shows them.
    let shared = crate::files::is_canvas(file) || crate::files::is_list(file);
    let delete = file.user == *me && !shared;
    let label = match delete {
        true => format!("Delete {}", file.label()),
        false => format!("Remove {} from message", file.label()),
    };
    // Slack has no message without content.
    let last = message.files.len() == 1
        && message.text.trim().is_empty()
        && message.attachments.is_empty();
    let (channel, ts, gone) = (spot.channel.clone(), message.ts, file.clone());
    links::cross(format!("remove-file-{}", file.id), &label).on_press(move |s: &mut State| {
        if delete {
            crate::files::confirm_delete(s, &gone);
        } else if last {
            crate::menus::confirm_delete(s, &channel, ts);
        } else {
            crate::files::confirm_remove(s, &channel, ts, &gone);
        }
    })
}

/// How wide a picture of a group is for its height. Panoramas are cropped.
fn shape(file: &File) -> f32 {
    let (width, height) = (file.original_w.max(1) as f32, file.original_h.max(1) as f32);
    if file.original_w == 0 {
        return 4.0 / 3.0;
    }
    (width / height).clamp(0.5, 4.0 / 3.0)
}

/// Splits pictures into lines that are about [`GROUP_HEIGHT`] high in a wide window.
fn lines<'a>(images: &[&'a File]) -> Vec<Vec<&'a File>> {
    let mut out: Vec<Vec<&File>> = vec![Vec::new()];
    let mut width = 0.0;
    for image in images {
        let shape = shape(image);
        if width + shape > 3.6 {
            out.push(Vec::new());
            width = 0.0;
        }
        width += shape;
        if let Some(line) = out.last_mut() {
            line.push(image);
        }
    }
    out
}

/// The name of a file, or how many there are, over the files. It folds them away.
fn files_title(files: &[File], folded: bool, under_words: bool) -> El {
    let label = match files {
        [file] if file.is_audio() => "Audio".to_owned(),
        [file] if file.is_image() || file.is_video() || file.is_snippet() => {
            file.label().to_owned()
        }
        [file] => kind_name(file),
        files => format!("{} attachments", files.len()),
    };
    // Slack leaves 4 points under words, and none under the name of the author.
    let space = if under_words { 5.0 } else { 1.0 };
    let mut line = fold(&files[0].id, label, folded).mt(space);
    if files.len() > 1 {
        let all: Vec<(String, String)> = files
            .iter()
            .filter(|file| file.trouble().is_none())
            .map(|file| (file.url_private.clone(), file.name.clone()))
            .collect();
        line = line
            .child(el().w(1.0).h(13.0).mx(7.5).fill(theme::edge()))
            .child(
                row()
                    .key(format!("save-all-{}", files[0].id))
                    .role("button")
                    .cursor(Cursor::Pointer)
                    .items_center()
                    .px(4.0)
                    .gap(4.0)
                    .child(Icon::Download.el(13.0, theme::time()))
                    .child(text("Download all").font(theme::LABEL).color(theme::time()))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        downloads::save_all(s, &all, tx);
                    }),
            );
    }
    line
}

/// A line of small text that folds away what is below it.
pub fn fold(id: &Id, label: String, folded: bool) -> El {
    let id = id.clone();
    row().w_full().h(19.5).mb(6.0).items_center().child(
        row()
            .key(format!("fold-{id}"))
            .role("button")
            .label(if folded { "Show" } else { "Hide" })
            .cursor(Cursor::Pointer)
            .items_center()
            .gap(4.0)
            .shrink()
            .child(
                text(label)
                    .font(theme::LABEL)
                    .color(theme::time())
                    .shrink()
                    .truncate(),
            )
            .child(triangle(folded))
            .on_press(move |s: &mut State| {
                if !s.messages.folded.remove(&id) {
                    s.messages.folded.insert(id.clone());
                }
            }),
    )
}

/// The mark that folds what is below it, on its own.
pub fn fold_button(id: &Id, folded: bool) -> El {
    let key = format!("fold-{id}");
    let id = id.clone();
    triangle(folded)
        .key(key)
        .role("button")
        .label(if folded { "Show" } else { "Hide" })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| {
            if !s.messages.folded.remove(&id) {
                s.messages.folded.insert(id.clone());
            }
        })
}

/// The mark on a video, with its length.
pub fn pill(icon: Icon, label: &str) -> El {
    row()
        .h(30.5)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .radius(4.0)
        .fill(theme::alpha(theme::hex(0x1d_1c_1d), 0.8))
        .child(icon.el(18.0, theme::white(1.0)))
        .child(
            text(label.to_owned())
                .font(theme::BODY_BOLD)
                .color(theme::white(1.0)),
        )
}

/// A picture of an app's message under its title.
pub fn block(s: &State, shown: &body::Picture, title: Option<&str>) -> El {
    let out = col().w_full().mt(8.0).mb(4.0);
    let id = Id::new(&shown.url);
    let folded = s.messages.folded.contains(&id);
    let title = title.map_or_else(|| "Image".to_owned(), ruck_slack::emoji::replace_shortcodes);
    let out = out.child(fold(&id, title, folded));
    if folded {
        out
    } else {
        out.child(picture(s, shown))
    }
}

/// The mark of something that folds.
fn triangle(folded: bool) -> El {
    let path = if folded {
        "M7.5 5.5v9l6-4.5z"
    } else {
        "M5.5 7.5h9L10 13.5z"
    };
    let shape = Shape::new().view_box(20.0, 20.0);
    canvas(shape.fill_svg(path, theme::muted()))
        .size(20.0, 20.0)
        .a11y_hidden()
}

/// Makes the picture of a file open large.
fn thumbnail(channel: &Id, ts: Ts, file: &File, picture: El) -> El {
    let (channel, id) = (channel.clone(), file.id.clone());
    picture
        .key(format!("image-{}", file.id))
        .role("button")
        .label(file.spoken().to_owned())
        .cursor(Cursor::ZoomIn)
        .hover_group()
        .on_press(move |s: &mut State, tx: &mut Tx| {
            viewer::open(s, &channel, ts, &id, tx);
        })
        .child(actions(file, None).group_opacity(0.0, 1.0))
}

/// Buttons in the corner of a file.
pub fn actions(file: &File, large: Option<(Spot, Ts)>) -> El {
    let (url, name) = (file.url_private.clone(), file.name.clone());
    let mut out = row()
        .key("actions")
        .pin(None, Some(8.0), Some(8.0), None)
        .padding(2.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(
            ui::icon_button(
                format!("save-{}", file.id),
                &format!("Download ({})", size(file.size)),
                Icon::Download,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                downloads::save(s, &url, &name, false, tx);
            }),
        );
    if file.is_snippet() {
        let shown = file.clone();
        out = out.child(
            ui::icon_button(format!("open-{}", file.id), "Expand", Icon::Expand)
                .on_press(move |s: &mut State, tx: &mut Tx| source::open(s, &shown, tx)),
        );
    }
    if let Some((spot, ts)) = large {
        let id = file.id.clone();
        out = out.child(
            ui::icon_button(format!("large-{id}"), "View full screen", Icon::Expand).on_press(
                move |s: &mut State, tx: &mut Tx| viewer::open(s, &spot.channel, ts, &id, tx),
            ),
        );
    }
    out
}

pub fn size(bytes: u64) -> String {
    match bytes {
        0..1000 => format!("{bytes} bytes"),
        1000..1_000_000 => format!("{} kB", bytes.div_ceil(1000)),
        1_000_000..1_000_000_000 => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

/// The colour and icon of a kind of file.
fn kind(file: &File) -> (rune::Color, Icon) {
    let color = |name| theme::color(name).unwrap_or(theme::selected());
    match file.filetype.as_str() {
        "pdf" => (color("#e01e5a"), Icon::Pdf),
        "doc" | "docx" | "gdoc" | "odt" | "rtf" | "pages" => (color("#1d9bd1"), Icon::Document),
        "xls" | "xlsx" | "csv" | "gsheet" | "ods" | "numbers" => (color("#2bac76"), Icon::Table),
        "ppt" | "pptx" | "gpres" | "odp" | "key" => (color("#e8912d"), Icon::Image),
        "list" => (color("#aa6c00"), Icon::CheckList),
        "quip" => (color("#2ba5ce"), Icon::Canvas),
        "zip" | "gz" | "tar" | "7z" | "rar" => (color("#616061"), Icon::Archive),
        _ if file.is_video() => (color("#1d9bd1"), Icon::Play),
        _ if file.is_audio() => (color("#1d9bd1"), Icon::Audio),
        _ if file.is_image() => (color("#1d9bd1"), Icon::Image),
        _ => (color("#1d9bd1"), Icon::File),
    }
}

fn kind_name(file: &File) -> String {
    if file.pretty_type.is_empty() {
        file.filetype.to_uppercase()
    } else {
        file.pretty_type.clone()
    }
}

/// The coloured square with the icon of a kind of file.
pub fn tile(file: &File) -> El {
    let (color, icon) = kind(file);
    el().size(36.0, 36.0)
        .center()
        .radius(8.0)
        .fill(color)
        .child(icon.el(20.0, theme::white(1.0)))
}

/// The same for a line of a list.
pub fn small_tile(file: &File) -> El {
    let (color, icon) = kind(file);
    el().size(20.0, 20.0)
        .center()
        .radius(4.0)
        .fill(color)
        .child(icon.el(12.0, theme::white(1.0)))
}

fn card(s: &State, file: &File, width: f32) -> El {
    let opened = file.clone();
    let head = row()
        .w_full()
        .h(60.0)
        .px(12.0)
        .gap(12.0)
        .items_center()
        .child(tile(file))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(file.label().to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .w_full()
                        .truncate(),
                )
                .child(
                    text(kind_name(file))
                        .font(theme::LABEL)
                        .color(theme::time())
                        .w_full()
                        .truncate(),
                ),
        );
    let mut card = col()
        .key(format!("file-{}", file.id))
        .role("button")
        .label(format!("Open {}", file.label()))
        .cursor(Cursor::Pointer)
        .hover_group()
        .w(width)
        .max_w_full()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .hover_border(theme::edge())
        .child(head);
    if !file.thumb_pdf.is_empty() {
        let shape = file.thumb_pdf_w.max(1) as f32 / file.thumb_pdf_h.max(1) as f32;
        let mut page = el().w_full().aspect_ratio(shape).fill(theme::white(1.0));
        if let Some(picture) = s.pictures.get(&file.thumb_pdf) {
            page = page.pixels_fit(picture.pixels(), SurfaceFit::Fill);
        }
        // The top of the page shows.
        card = card.child(
            el().w_full()
                .h(200.0)
                .clip_corners([0.0, 0.0, 11.0, 11.0])
                .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
                .child(page),
        );
    }
    card.on_press(move |s: &mut State, tx: &mut Tx| crate::files::show(s, &opened, tx))
        .child(actions(file, None).group_opacity(0.0, 1.0))
}

fn gone(file: &File, trouble: &str, width: f32) -> El {
    let label = if file.is_deleted() && !file.name.is_empty() {
        format!("{} was deleted.", file.name)
    } else {
        trouble.to_owned()
    };
    let icon = if file.is_deleted() {
        Icon::Trash
    } else {
        Icon::Info
    };
    row()
        .w(width)
        .max_w_full()
        .padding(12.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .border(1.0, theme::border())
        .child(icon.el(20.0, theme::faint()))
        .child(
            text(label)
                .font(theme::BODY)
                .color(theme::muted())
                .shrink()
                .truncate(),
        )
}

/// The start of a text file with line numbers.
fn snippet(s: &State, file: &File) -> El {
    let open = s.messages.unfolded.contains(&file.id);
    let shown = if open { usize::MAX } else { SNIPPET_LINES };
    let total = file.preview.lines().count();
    let lines: Vec<&str> = file.preview.lines().take(shown).collect();
    let numbers: Vec<String> = (1..=lines.len()).map(|line| line.to_string()).collect();
    let shown = lines.join("\n");
    let spans = code::spans(&mut s.messages.lexer.borrow_mut(), &file.filetype, &shown);
    let code = row()
        .w_full()
        .items_start()
        .child(
            text(numbers.join("\n"))
                .font(theme::CODE)
                .color(theme::faint())
                .align(rune::Align::End)
                .w(36.0)
                .pr(10.0)
                .py(8.0)
                .a11y_hidden(),
        )
        .child(
            rich(shown, spans)
                .font(theme::CODE)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .py(8.0)
                .pr(8.0)
                .truncate()
                .max_lines(usize::MAX)
                .selectable(true),
        );
    let mut out = col()
        .key(format!("snippet-{}", file.id))
        .hover_group()
        .w_full()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(code);
    let hidden = total - lines.len();
    let more = hidden as u32 + file.lines_more;
    if more > 0 {
        let (id, whole) = (file.id.clone(), file.clone());
        let label = if hidden > 0 {
            format!("Show {more} more lines")
        } else {
            format!("Open the whole file ({more} more lines)")
        };
        out = out.child(
            row()
                .key("more")
                .role("button")
                .label(label.clone())
                .cursor(Cursor::Pointer)
                .w_full()
                .px(12.0)
                .py(6.0)
                .hover_fill(theme::surface())
                .child(text(label).font(theme::LABEL).color(theme::link()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if hidden > 0 {
                        s.messages.unfolded.insert(id.clone());
                    } else {
                        source::open(s, &whole, tx);
                    }
                }),
        );
    }
    out.child(actions(file, None).group_opacity(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_keep_their_shape_and_never_grow() {
        assert_eq!(fit([960, 540], [480.0, 360.0]), [480.0, 270.0]);
        assert_eq!(fit([1000, 2000], [480.0, 360.0]), [180.0, 360.0]);
        assert_eq!(fit([200, 100], [480.0, 360.0]), [200.0, 100.0]);
    }
}

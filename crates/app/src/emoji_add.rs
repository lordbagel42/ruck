//! The dialog that adds a custom emoji to the workspace.

use rune::{El, FileDialogOptions, SurfaceFit, TextEdit, Tx, col, el, row, text, text_input};
use taut_slack::emoji;
use taut_slack::engine::Source;

use crate::icons::Icon;
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{theme, ui};

#[derive(Default)]
pub struct Ui {
    picture: Option<Picture>,
    name: TextEdit,
    error: Option<String>,
    sends: bool,
}

struct Picture {
    /// Its number among the pictures on this machine.
    id: u64,
    file: String,
    source: Source,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.emoji_add = Ui::default();
    overlay::push(s, Overlay::AddEmoji);
    tx.focus("emoji-name", false);
}

fn choose(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a picture".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| {
        let path = match answer {
            Ok(paths) => paths.and_then(|paths| paths.into_iter().next()),
            Err(error) => return s.toast(format!("The file picker did not open: {error}"), tx),
        };
        let Some(path) = path else { return };
        let file = path.file_name().unwrap_or(path.as_os_str());
        let file = file.to_string_lossy().into_owned();
        take(s, file, Source::Path(path));
        tx.focus("emoji-name", true);
    });
}

/// Uses a picture, and its file name as the name where the user wrote none.
pub fn take(s: &mut State, file: String, source: Source) {
    let id = s.composer.next_file();
    let ui = &mut s.emoji_add;
    if ui.name.text.is_empty() {
        let stem = file.rsplit_once('.').map_or(&*file, |(stem, _)| stem);
        ui.name = TextEdit::new(fitting(stem));
    }
    ui.error = None;
    ui.picture = Some(Picture { id, file, source });
}

/// Slack's names have lowercase letters, numbers, `_`, `-` and letters of other scripts.
fn fitting(name: &str) -> String {
    let name = name.trim().trim_matches(':').to_lowercase();
    let fits = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '\'');
    name.chars()
        .map(|c| if fits(c) { c } else { '_' })
        .collect()
}

fn taken(s: &State) -> Option<String> {
    let name = fitting(&s.emoji_add.name.text);
    let known = s.store().custom_emoji(&name).is_some() || emoji::get(&name).is_some();
    known.then_some(name)
}

fn save(s: &mut State, _: &mut Tx) {
    let name = fitting(&s.emoji_add.name.text);
    if name.is_empty() || s.emoji_add.sends || taken(s).is_some() {
        return;
    }
    let ui = &mut s.emoji_add;
    let Some(picture) = &ui.picture else { return };
    ui.sends = true;
    let params = vec![("mode", "data".to_owned()), ("name", name.clone())];
    let file = ("image", picture.file.clone(), picture.source.clone());
    s.ask_with_file("emoji.add", params, file, move |s, result, tx| {
        s.emoji_add.sends = false;
        match result {
            Ok(_) => {
                if matches!(s.overlay, Some(Overlay::AddEmoji)) {
                    overlay::close(s, tx);
                }
                s.toast(format!("You added :{name}:"), tx);
            }
            Err(error) => s.emoji_add.error = Some(problem(&error.to_string())),
        }
    });
}

/// Slack's words for its answers.
fn problem(error: &str) -> String {
    let known = [
        (
            "error_name_taken",
            "An emoji with this name already exists. Try a different name.",
        ),
        (
            "error_bad_name",
            "A name can have only lowercase letters, numbers, dashes and underscores.",
        ),
        (
            "error_bad_format",
            "Use a picture in the format GIF, JPG or PNG.",
        ),
        (
            "error_bad_wide",
            "This picture is too wide. Use a square one under 128 KB.",
        ),
        (
            "resized_but_still_too_large",
            "This picture is too large. Use one under 128 KB.",
        ),
        (
            "too_large",
            "This picture is too large. Use one under 128 KB.",
        ),
        (
            "not_allowed",
            "Your workspace lets only some people add emoji.",
        ),
        (
            "restricted",
            "Your workspace lets only some people add emoji.",
        ),
        (
            "limit_reached",
            "This workspace has no room for more emoji.",
        ),
    ];
    let found = known.iter().find(|(code, _)| error.contains(code));
    found.map_or_else(
        || format!("Could not add the emoji: {error}"),
        |(_, words)| (*words).to_owned(),
    )
}

pub fn view(s: &State) -> El {
    let ui = &s.emoji_add;
    let words = |words: &str| text(words).font(theme::BODY).wrap();
    let part = |number: &str, title: &str, about: &str, content: El| {
        row()
            .w_full()
            .items_start()
            .child(text(number).font(theme::NAME).color(theme::body()).w(16.0))
            .child(
                col()
                    .w(0.0)
                    .grow(1.0)
                    .child(text(title).font(theme::NAME).color(theme::body()))
                    .child(words(about).color(theme::muted()))
                    .child(content.mt(16.0)),
            )
    };
    let picture = ui.picture.as_ref();
    let image = picture.and_then(|picture| s.pictures.local(picture.id, &picture.source));
    // The emoji must look right on both backgrounds.
    let sample = |ground, ink| {
        let square = el()
            .size(64.0, 64.0)
            .center()
            .border(1.0, theme::border())
            .fill(ground);
        square.child(match &image {
            Some(image) => el()
                .size(35.0, 35.0)
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
            None => Icon::Smile.el(32.0, ink),
        })
    };
    let upload = row()
        .w_full()
        .gap(8.0)
        .child(sample(theme::on_color(), theme::hex(0x61_60_61)))
        .child(sample(theme::hex(0x1a_1d_21), theme::hex(0xab_ab_ad)))
        .child(
            col()
                .ml(8.0)
                .shrink()
                .gap(4.0)
                .child(match picture {
                    Some(picture) => text(picture.file.clone())
                        .font(theme::BODY)
                        .color(theme::body())
                        .truncate(),
                    None => text("Select an image")
                        .font(theme::BODY)
                        .color(theme::muted()),
                })
                .child(
                    ui::button("emoji-upload", "Upload Image", ui::Look::Plain)
                        .on_press(|_: &mut State, tx: &mut Tx| choose(tx)),
                ),
        );
    let taken = taken(s);
    let error = ui.error.clone().or_else(|| {
        let words = "An emoji with this name already exists. Check if the existing emoji is a \
                     duplicate, or try a different name.";
        taken.is_some().then(|| words.to_owned())
    });
    let edge = if error.is_some() {
        theme::danger()
    } else {
        theme::input_edge()
    };
    let colon = || text(":").font(theme::BODY).color(theme::faint());
    let field = col()
        .w_full()
        .gap(4.0)
        .child(
            row()
                .w_full()
                .h(36.0)
                .px(12.0)
                .center_y()
                .radius(8.0)
                .border(1.0, edge)
                .focus_within_ring(1.0, -1.0, theme::link())
                .child(ui::glow("emoji-name"))
                .child(colon())
                .child(
                    text_input(&ui.name, theme::BODY)
                        .key("emoji-name")
                        .label("Emoji name")
                        .single_line()
                        .no_focus_ring()
                        .color(theme::text())
                        .placeholder("avocado", theme::faint())
                        .w(0.0)
                        .grow(1.0)
                        .on_edit(|s: &mut State| &mut s.emoji_add.name)
                        .on_input_change(|s: &mut State, _: &mut Tx| s.emoji_add.error = None),
                )
                .child(colon()),
        )
        .children(error.map(|error| {
            row()
                .w_full()
                .gap(4.0)
                .items_start()
                .child(Icon::Alert.el(16.0, theme::danger()).mt(1.0))
                .child(
                    text(error)
                        .font(theme::LABEL)
                        .color(theme::danger())
                        .w(0.0)
                        .grow(1.0)
                        .wrap(),
                )
        }));
    let existing = taken.map(|name| {
        row()
            .w_full()
            .gap(10.0)
            .center_y()
            .child(body::emoji(s, &name, 48.0))
            .child(
                col()
                    .child(
                        text("Existing emoji")
                            .font(theme::BODY_BOLD)
                            .color(theme::body()),
                    )
                    .child(
                        text(format!(":{name}:"))
                            .font(theme::BODY)
                            .color(theme::body()),
                    ),
            )
    });
    let ready = picture.is_some() && !ui.name.text.trim().is_empty() && error_free(ui, s);
    let label = if ui.sends { "Saving…" } else { "Save" };
    let button = ui::button("emoji-save", label, ui::Look::Primary).default_button();
    let button = if ready && !ui.sends {
        button.on_press(save)
    } else {
        button.opacity(0.5).disabled(true)
    };
    let content = [
        words(
            "Your custom emoji will be available to everyone in your workspace. You’ll find it in \
             the custom tab of the emoji picker.",
        )
        .color(theme::body()),
        part(
            "1.",
            "Upload an image",
            "Square images under 128KB and with transparent backgrounds work best.",
            upload,
        ),
        el().w_full().h(1.0).fill(theme::border()),
        part(
            "2.",
            "Give it a name",
            "This is also what you’ll type to add this emoji to your messages.",
            field,
        ),
    ];
    ui::modal(
        "emoji-add",
        "Add emoji",
        520.0,
        content.into_iter().chain(existing).collect(),
        vec![
            ui::button("emoji-cancel", "Cancel", ui::Look::Plain).on_press(overlay::close),
            button,
        ],
        overlay::close,
    )
}

fn error_free(ui: &Ui, s: &State) -> bool {
    ui.error.is_none() && taken(s).is_none()
}

#[cfg(test)]
mod tests {
    use taut_slack::engine::Source;

    use super::{fitting, open, take};
    use crate::testing::Window;

    #[test]
    fn an_added_emoji_can_be_used_at_once() {
        let mut window = Window::new();
        window.run(open);
        window.run(|s, _| {
            take(
                s,
                "Blob Yay.png".into(),
                Source::Bytes(vec![1, 2, 3].into()),
            );
        });
        window.click("emoji-save");
        window.until("everyone has the emoji", |s| {
            s.store().emoji.contains_key("blob_yay")
        });
        window.until("the window closes", |s| s.overlay.is_none());
    }

    #[test]
    fn a_file_name_becomes_an_emoji_name() {
        assert_eq!(fitting("Party Blob (1)"), "party_blob__1_");
        assert_eq!(fitting(":orpheus-Yay:"), "orpheus-yay");
        assert_eq!(fitting("ねこ"), "ねこ");
    }
}

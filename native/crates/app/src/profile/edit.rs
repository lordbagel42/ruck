//! The window that changes the user's own profile.

use rune::{Align, Cx, El, FileDialogOptions, Side, TextEdit, Tx, col, row, text, text_input};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};
use taut_slack::engine::Source;

use super::Field;
use crate::menus::{self, Item};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{settings, theme};

#[derive(Default)]
pub struct Ui {
    /// The parts of every profile, in the order of [`PARTS`].
    parts: [TextEdit; 5],
    /// The parts that the workspace added and the user changed here, by their place in [`fields`].
    fields: FxHashMap<usize, TextEdit>,
    /// The time zone that the user chose here.
    zone: Option<&'static str>,
    /// A photo is on its way.
    sends_photo: bool,
}

struct Part {
    name: &'static str,
    label: &'static str,
    hint: &'static str,
    note: &'static str,
}

const PARTS: [Part; 5] = [
    Part {
        name: "real_name",
        label: "Full name",
        hint: "Full name",
        note: "",
    },
    Part {
        name: "display_name",
        label: "Display name",
        hint: "Display name",
        note: "This could be your first name, or a nickname — however you’d like people to refer to you in Slack.",
    },
    Part {
        name: "title",
        label: "Title",
        hint: "Title",
        note: "Let people know what you do.",
    },
    Part {
        name: "pronouns",
        label: "Pronouns",
        hint: "Pronouns",
        note: "",
    },
    Part {
        name: "phone",
        label: "Phone",
        hint: "(123) 555-5555",
        note: "Enter a phone number.",
    },
];

pub fn open(s: &mut State, tx: &mut Tx) {
    let me = s.store().me.clone();
    super::load(s, &me);
    let parts = known(s).map(TextEdit::new);
    s.profile.edit = Ui {
        parts,
        ..Ui::default()
    };
    super::card::close(s);
    tx.instant();
    overlay::push(s, Overlay::Profile);
}

/// What Slack has for each of [`PARTS`].
fn known(s: &State) -> [String; 5] {
    let store = s.store();
    let me = store.user(&store.me).map(|me| (**me).clone());
    let me = me.unwrap_or_default();
    [
        me.real_name,
        me.display_name,
        me.title,
        me.pronouns,
        me.phone,
    ]
}

/// What the user wrote in a field that the workspace added.
fn value(s: &State, field: &Field) -> String {
    let store = s.store();
    let values = s.profile.values.get(&store.me);
    let value = values.and_then(|values| values[&field.id]["value"].as_str());
    value.unwrap_or_default().to_owned()
}

/// The fields that this window can change. A person's field needs a list of people.
fn fields(s: &State) -> impl Iterator<Item = &Field> {
    let fields = s.profile.fields.iter();
    fields.filter(|field| field.kind != "user")
}

/// The text of a field: what the user typed, or what Slack has.
fn typed(s: &State, at: usize, field: &Field) -> TextEdit {
    let typed = s.profile.edit.fields.get(&at).cloned();
    typed.unwrap_or_else(|| TextEdit::new(value(s, field)))
}

fn edit_field(s: &mut State, at: usize) -> Option<&mut TextEdit> {
    let field = fields(s).nth(at)?;
    let now = typed(s, at, field);
    Some(s.profile.edit.fields.entry(at).or_insert(now))
}

/// Sends what changed, because Slack refuses a change of a locked part.
fn save(s: &mut State, tx: &mut Tx) {
    let known = known(s);
    let mut profile = Map::new();
    let parts = PARTS.iter().zip(&s.profile.edit.parts).zip(known);
    for ((part, edit), known) in parts {
        let typed = edit.text.trim();
        if typed != known {
            profile.insert(part.name.to_owned(), typed.into());
        }
    }
    let mut own = Map::new();
    for (at, field) in fields(s).enumerate() {
        let typed = typed(s, at, field).text.trim().to_owned();
        if typed != value(s, field) {
            own.insert(field.id.clone(), json!({"value": typed, "alt": ""}));
        }
    }
    if !own.is_empty() {
        profile.insert("fields".into(), Value::Object(own));
    }
    if let Some(zone) = s.profile.edit.zone {
        settings::set_zone(s, zone);
    }
    overlay::close(s, tx);
    if profile.is_empty() {
        return;
    }
    let params = vec![("profile", Value::Object(profile).to_string())];
    s.ask("users.profile.set", params, |s, result, tx| match result {
        Ok(_) => {
            let me = s.store().me.clone();
            super::load(s, &me);
        }
        Err(error) => s.toast(format!("Could not save your profile: {error}"), tx),
    });
}

fn choose_photo(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a photo".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| {
        let path = match answer {
            Ok(Some(paths)) => paths.into_iter().next(),
            Ok(None) => None,
            Err(error) => {
                s.toast(format!("The file picker did not open: {error}"), tx);
                None
            }
        };
        let Some(path) = path else { return };
        let name = path.file_name().unwrap_or(path.as_os_str());
        let name = name.to_string_lossy().into_owned();
        s.profile.edit.sends_photo = true;
        let photo = ("image", name, Source::Path(path));
        s.ask_with_file("users.setPhoto", Vec::new(), photo, |s, result, tx| {
            s.profile.edit.sends_photo = false;
            if let Err(error) = result {
                s.toast(format!("Could not change your photo: {error}"), tx);
            }
        });
    });
}

fn big_field(key: String, label: &str, hint: &str, note: &str, edit: &TextEdit) -> (El, El) {
    let field = text_input(edit, theme::SUBTITLE)
        .key(key)
        .label(label)
        .single_line()
        .color(theme::text())
        .placeholder(hint, theme::faint())
        .w_full()
        .h(44.0)
        .px(12.0)
        .align_y(Align::Center)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::edge())
        .focus_ring(2.0, -1.0, theme::link())
        .focus_ring_always();
    let note = text(note)
        .font(theme::LABEL)
        .color(theme::muted())
        .w_full()
        .wrap();
    (field, note)
}

fn titled(label: &str, field: El, note: Option<El>) -> El {
    col()
        .w_full()
        .gap(8.0)
        .child(text(label).font(theme::BODY_BOLD).color(theme::body()))
        .child(field)
        .children(note)
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.profile.edit;
    let parts = PARTS.iter().zip(&ui.parts).enumerate();
    let mut left: Vec<El> = parts
        .map(|(at, (part, edit))| {
            let key = format!("profile-{}", part.name);
            let (field, note) = big_field(key, part.label, part.hint, part.note, edit);
            let field = field.on_edit(move |s: &mut State| &mut s.profile.edit.parts[at]);
            let field = if at == 0 { field.autofocus() } else { field };
            titled(part.label, field, (!part.note.is_empty()).then_some(note))
        })
        .collect();
    left.extend(fields(s).enumerate().map(|(at, field)| {
        let edit = typed(s, at, field);
        let key = format!("profile-{}", field.id);
        let note = |note| (!field.hint.is_empty()).then_some(note);
        if field.kind == "options_list" {
            let (_, hint) = big_field(String::new(), "", "", &field.hint, &edit);
            let shown = if edit.text.is_empty() {
                "Choose one"
            } else {
                &edit.text
            };
            let select = ui::select(&key, shown).h(44.0);
            return titled(
                &field.label,
                select.on_press(move |s: &mut State, tx: &mut Tx| choose(s, at, &key, tx)),
                note(hint),
            );
        }
        let (input, hint) = match field.kind.as_str() {
            "date" => big_field(key, &field.label, "YYYY-MM-DD", &field.hint, &edit),
            "link" => big_field(key, &field.label, "https://", &field.hint, &edit),
            _ => big_field(key, &field.label, "", &field.hint, &edit),
        };
        let input = input.on_edit_opt(move |s: &mut State| edit_field(s, at));
        titled(&field.label, input, note(hint))
    }));
    let me = {
        let store = s.store();
        store.user(&store.me).cloned()
    };
    let photo = col()
        .w(192.0)
        .gap(8.0)
        .child(
            text("Profile photo")
                .font(theme::BODY_BOLD)
                .color(theme::body()),
        )
        .child(ui::avatar(&s.pictures, me.as_deref(), 192.0).radius(4.0))
        .child(if ui.sends_photo {
            ui::button("profile-photo", "Uploading…", Look::Plain)
                .w_full()
                .disabled(true)
                .opacity(0.5)
        } else {
            ui::button("profile-photo", "Upload Photo", Look::Plain)
                .w_full()
                .on_press(|_: &mut State, tx: &mut Tx| choose_photo(tx))
        });
    let zone = titled(
        "Time zone",
        settings::zone_select(s, 645.0, ui.zone, |s, zone| s.profile.edit.zone = Some(zone)),
        Some(
            text("Your current time zone. Used to send summary and notification emails, for times in your activity feeds, and for reminders.")
                .font(theme::LABEL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        ),
    );
    let named = !ui.parts[0].text.trim().is_empty();
    let done = ui::button("profile-save", "Save Changes", Look::Primary).default_button();
    let done = if named {
        done.on_press(save)
    } else {
        done.disabled(true).opacity(0.4)
    };
    ui::modal(
        "profile-edit-window",
        "Edit your profile",
        701.0,
        vec![
            row()
                .w_full()
                .gap(32.0)
                .items_start()
                .child(col().grow(1.0).shrink().min_w(0.0).gap(24.0).children(left))
                .child(photo),
            zone.pt(10.0),
        ],
        vec![
            ui::button("profile-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            done,
        ],
        overlay::close,
    )
}

/// Opens the choices of a field.
fn choose(s: &mut State, at: usize, key: &str, tx: &mut Tx) {
    let Some(field) = fields(s).nth(at).cloned() else {
        return;
    };
    let now = typed(s, at, &field).text.clone();
    let rows = field.choices.into_iter().map(|choice| {
        let on = choice == now;
        Item::plain(choice.clone(), move |s: &mut State, _: &mut Tx| {
            if let Some(edit) = edit_field(s, at) {
                *edit = TextEdit::new(choice.clone());
            }
        })
        .checked(on)
        .into()
    });
    menus::show(s, rows.collect(), [0.0, 0.0], tx);
    menus::beside(s, key.to_owned(), Side::Bottom, Align::Start);
}

#[cfg(test)]
mod tests {
    use crate::testing::Window;

    #[test]
    fn changes_reach_slack() {
        let mut window = Window::new();
        window.run(super::open);
        window.until("the fields of the workspace come", |s| {
            super::fields(s).any(|field| field.kind == "text")
        });
        let field = |s: &crate::state::State| {
            let mut fields = super::fields(s);
            fields.find(|field| field.kind == "text").cloned()
        };
        let field = field(&window.rt.state).unwrap();
        window.click("profile-title");
        window.write("ing");
        window.rt.update(|s, _| {
            let at = super::fields(s).position(|known| known.id == field.id);
            if let Some(edit) = super::edit_field(s, at.unwrap()) {
                *edit = rune::TextEdit::new("a <b>");
            }
        });
        window
            .rt
            .update(|s, _| s.profile.edit.zone = Some("Asia/Tokyo"));
        let zone = |s: &crate::state::State| s.store().pref_text("tz") == "Asia/Tokyo";
        assert!(!zone(&window.rt.state), "a choice waits for the button");
        window.click("profile-save");
        window.until("Slack has the changes", |s| {
            let store = s.store();
            let me = store.user(&store.me).unwrap();
            zone(s) && me.title == "Testering" && super::value(s, &field) == "a <b>"
        });
    }
}

//! A person's profile in the side pane, the card that opens over a name, and VIPs.

mod app;
mod card;
mod edit;
pub mod group;
mod hide;
mod people;
pub mod said;
mod status;

use ruck_slack::Id;
use ruck_slack::body::calm;
use ruck_slack::engine::Cmd;
use ruck_slack::model::User;
use rune::{Align, Cx, El, LocalTime, ScrollSpec, Side, Tx, col, el, row, spacer, text};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

pub use card::{
    Card, close as close_card, hover_avatar, hover_link, is_over_card, person, tick,
    view as card_view,
};
pub use edit::{open as open_edit, view as edit_view};
pub use hide::{unhide, view as hide_view};
pub use status::{open_status, set_status_emoji, status_view};

use crate::icons::Icon;
use crate::menus;
use crate::messages::body;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{lang, search, theme};

#[derive(Default)]
pub struct Ui {
    pub card: Option<Card>,
    edit: edit::Ui,
    group: group::Ui,
    status: status::Ui,
    /// Whose eyes the user looks through at the own profile.
    pub seen_as: Option<Eyes>,
    /// The fields that the workspace added to profiles, in its order.
    fields: Vec<Field>,
    /// The section of the profile that "About me" shows.
    about_section: Option<String>,
    /// How each person says their name.
    said: FxHashMap<Id, said::Said>,
    /// The lead and the reports of each person.
    people: FxHashMap<Id, people::People>,
    /// What each person wrote in them.
    values: FxHashMap<Id, Value>,
    /// What Slack says about each app that has a profile open.
    pub apps: FxHashMap<String, app::Profile>,
    /// The apps that Slack already asked about, so that it asks once.
    pub asked_apps: FxHashSet<String>,
}

/// Who else can look at the profile of the user.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Eyes {
    Coworker,
    /// Somebody from another company, in a shared channel.
    Contact,
}

/// A field that a workspace adds to every profile.
#[derive(Clone, Debug)]
struct Field {
    id: String,
    /// The section of the profile that holds it.
    section: String,
    label: String,
    hint: String,
    /// `text`, `date`, `link`, `options_list` or `user`.
    kind: String,
    choices: Vec<String>,
}

impl Field {
    fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let choices = value["possible_values"].as_array();
        if value["is_hidden"] == true {
            return None;
        }
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            section: text("section_id"),
            label: calm(text("label")),
            hint: calm(text("hint")),
            kind: text("type"),
            choices: choices
                .into_iter()
                .flatten()
                .filter_map(|choice| choice.as_str().map(str::to_owned))
                .collect(),
        })
    }
}

/// Asks for what the list of people leaves out.
pub fn load(s: &mut State, id: &Id) {
    if s.profile.fields.is_empty() {
        s.ask("team.profile.get", Vec::new(), |s, result, _| {
            let Ok(answer) = result else { return };
            let mut fields = answer["profile"]["fields"].as_array().cloned();
            if let Some(fields) = &mut fields {
                fields.sort_by_key(|field| field["ordering"].as_i64());
            }
            let fields = fields.iter().flatten().filter_map(Field::from_json);
            s.profile.fields = fields.collect();
        });
    }
    said::load(s, id);
    let user = id.clone();
    let params = vec![("user", id.to_string())];
    s.ask("users.profile.get", params, move |s, result, _| {
        if let Ok(mut answer) = result {
            let values = answer["profile"]["fields"].take();
            s.profile.values.insert(user, values);
        }
    });
    let app = {
        let store = s.store();
        store
            .user(id)
            .filter(|user| user.is_bot)
            .map(|user| user.api_app_id.clone())
            .unwrap_or_default()
    };
    if !app.is_empty() {
        app::load(s, &app);
    }
}

// ---- VIPs ----

pub fn is_vip(s: &State, id: &Id) -> bool {
    let store = s.store();
    let mut people = store.pref_text("vip_users").split(',');
    people.any(|known| known == id.as_str())
}

/// The mark beside the name of a VIP, unless a plugin hides it.
pub fn vip_mark(s: &State, id: &Id, color: rune::Color, under: rune::Color) -> Option<El> {
    if !is_vip(s, id) || s.plugins.flag("vip.hidden") {
        return None;
    }
    Some(
        el().size(18.0, 18.0)
            .center()
            .role("img")
            .label("VIP")
            .help("VIP")
            .child(
                el().size(15.0, 15.0)
                    .radius(3.0)
                    .center()
                    .fill(color)
                    .child(Icon::VipLetters.el(19.0, under)),
            ),
    )
}

/// Shows the change at once. Slack keeps the list, and the mock and the real client send it back.
pub fn set_vip(s: &mut State, id: &Id, on: bool, tx: &mut Tx) {
    put_vip(s, id, on);
    let method = if on {
        "users.priority.add"
    } else {
        "users.priority.remove"
    };
    let (user, name) = (id.clone(), s.user_name(id));
    s.ask(
        method,
        vec![("user", id.to_string())],
        move |s, result, tx| {
            let Err(error) = result else { return };
            put_vip(s, &user, !on);
            let words = match error.as_str() {
                "too_many_vips" => format!("{name} could not be added. Your VIP list is full."),
                "user_not_found" => format!("{name} cannot be a VIP"),
                _ => format!("Could not change your VIPs: {error}"),
            };
            s.toast(words, tx);
        },
    );
    let name = s.user_name(id);
    s.toast(
        if on {
            format!("Added {name} to VIPs")
        } else {
            format!("Removed {name} from VIPs")
        },
        tx,
    );
}

fn put_vip(s: &mut State, id: &Id, on: bool) {
    let mut people: Vec<String> = {
        let store = s.store();
        let known = store.pref_text("vip_users").split(',');
        known
            .filter(|known| !known.is_empty() && *known != id.as_str())
            .map(str::to_owned)
            .collect()
    };
    if on {
        people.push(id.to_string());
    }
    // `users.priority` sends the change, so the command to save the setting is not needed.
    let _ = s.store_mut().set_pref("vip_users", people.join(","));
}

/// Whether a person or an app can be a VIP.
pub fn can_be_vip(s: &State, user: &User) -> bool {
    user.id != s.store().me && !user.deleted && *user.id != *"USLACKBOT"
}

/// Shows the files that a person shared.
pub fn open_files(s: &mut State, id: &Id, tx: &mut Tx) {
    let handle = s.store().user(id).map(|user| user.handle.clone());
    let query = format!("from:@{}", handle.unwrap_or_default());
    search::open_files(s, &query, tx);
}

// ---- pane ----

pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let is_app = {
        let store = s.store();
        store
            .user(id)
            .is_some_and(|user| user.is_bot && !user.api_app_id.is_empty())
    };
    let header = ui::pane_bar(s, if is_app { "App" } else { "Profile" })
        .child(spacer())
        .children(ui::pane_close(s, "profile-close"));
    let pane = col()
        .key("profile")
        .role("complementary")
        .label(if is_app { "App" } else { "Profile" })
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header);
    let Some(user) = s.store().user(id).cloned() else {
        return pane.child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .child(text("Loading…").font(theme::BODY).color(theme::muted())),
        );
    };
    let seen_as = s.profile.seen_as.filter(|_| user.id == s.store().me);
    let sections = if user.is_bot && !user.api_app_id.is_empty() {
        app::sections(s, &user)
    } else {
        let mut sections = col().w_full().pb(16.0).child(top(s, &user, cx));
        if seen_as == Some(Eyes::Contact) {
            sections = sections.child(shared_channels());
        } else {
            sections = sections
                .children(contact(&user))
                .children(people::view(s, &user.id))
                .children(about(s, &user))
                .children(plugins(s, &user));
        }
        sections
    };
    pane.children(seen_as.map(preview_strip)).child(
        col()
            .key("profile-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(sections),
    )
}

/// Asks for the profile of an app once its bot user is known.
pub fn app_tick(s: &mut State) -> bool {
    app::tick(s)
}

/// The local time of a person, such as `3:45 PM`.
pub fn local_time(user: &User, now: i64) -> String {
    clock(&LocalTime::at_offset(now, user.tz_offset))
}

fn clock(time: &LocalTime) -> String {
    let half = if time.hour < 12 { "AM" } else { "PM" };
    let hour = match time.hour % 12 {
        0 => 12,
        hour => hour,
    };
    format!("{hour}:{:02} {half}", time.minute)
}

/// What a person is, where it is not a full member.
fn kind(user: &User) -> Option<El> {
    let kind = if user.deleted {
        "Deactivated"
    } else if user.is_bot {
        "APP"
    } else if user.is_guest {
        "Guest"
    } else {
        return None;
    };
    Some(ui::label_tag(kind))
}

/// A line with an icon in front, in the pane and on the card.
fn line(mark: El, words: &str) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(el().size(20.0, 22.5).center().child(mark))
        .child(
            text(words)
                .font(theme::BODY)
                .color(theme::body())
                .shrink()
                .wrap(),
        )
}

fn status_line(s: &State, user: &User) -> Option<El> {
    if user.status_emoji.is_empty() && user.status_text.is_empty() {
        return None;
    }
    let emoji = match user.status_emoji.as_str() {
        "" => "speech_balloon",
        emoji => emoji,
    };
    Some(line(body::emoji(s, emoji, 20.0), &user.status_text))
}

/// Bots have no zone, and their local time says nothing.
fn time_line(user: &User, cx: &mut Cx<State>) -> Option<El> {
    if user.is_bot || user.tz_label.is_empty() {
        return None;
    }
    cx.wake_at_unix((cx.unix_ms() / 60_000 + 1) * 60_000);
    let time = local_time(user, cx.unix_ms());
    let mark = Icon::Clock.el(20.0, theme::body());
    Some(line(mark, &format!("{time} local time")).help(user.tz_label.clone()))
}

fn top(s: &State, user: &User, cx: &mut Cx<State>) -> El {
    let seen_as = s.profile.seen_as;
    let me = user.id == s.store().me && seen_as.is_none();
    let outside = user.id == s.store().me && seen_as == Some(Eyes::Contact);
    let hidden = s.store().is_hidden(&user.id);
    let active = s.store().is_active(&user.id);
    let said = s.profile.said.get(&user.id);
    let sound = said.and_then(|said| said.sound.as_ref());
    let words = said.map_or("", |said| &said.words);
    let below: Vec<&str> = [user.pronouns.as_str(), words]
        .into_iter()
        .filter(|words| !words.is_empty())
        .collect();
    let add = said.filter(|said| {
        me && sound.is_none() && words.is_empty() && (said.takes_words() || said.takes_sound())
    });
    let name = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(if hidden {
                "Name hidden"
            } else {
                user.full_name()
            })
            .role("heading")
            .font(theme::HEADING)
            .color(theme::body())
            .selectable(true)
            .shrink()
            .wrap(),
        )
        .children(sound.map(|file| said::button(s, file).ml(-4.0)))
        .children(kind(user))
        .children(
            s.plugins
                .member_tags(user)
                .into_iter()
                .map(|tag| ui::tag(&tag)),
        )
        .children(me.then(spacer))
        .children(me.then(|| {
            ui::link("profile-edit", "Edit").on_press(|s: &mut State, tx: &mut Tx| open_edit(s, tx))
        }));
    let quiet = |words: &str, font| {
        (!words.is_empty()).then(|| {
            text(words)
                .font(font)
                .color(theme::body())
                .selectable(true)
                .w_full()
                .wrap()
        })
    };
    let title = quiet(&user.title, theme::SUBTITLE);
    let dot = ui::presence_dot(active, 10.0);
    let presence = line(
        // Slack marks people of other companies with squares.
        if outside { dot.radius(1.0) } else { dot },
        if active { "Active" } else { "Away" },
    );
    let large = if hidden {
        el().size(256.0, 256.0)
            .radius(8.0)
            .center()
            .fill(theme::surface())
            .child(Icon::PersonOff.el(48.0, theme::muted()))
    } else {
        ui::avatar(&s.pictures, Some(user), 256.0).radius(8.0)
    };
    col()
        .w_full()
        .padding(16.0)
        .child(
            row().w_full().justify_center().child(
                el().child(large)
                    .children(outside.then(|| company(s)))
                    .children(me.then(|| {
                        ui::small_button("profile-photo-here", "Upload Photo", Look::Plain)
                            .fill(theme::bg())
                            .h(26.0)
                            .radius(4.0)
                            .pin(None, Some(8.0), Some(8.0), None)
                            .on_press(|_: &mut State, tx: &mut Tx| edit::choose_photo(tx))
                    })),
            ),
        )
        .child(
            col()
                .w_full()
                .pt(12.0)
                .child(name)
                .children(title)
                .children(quiet(&below.join(" · "), theme::BODY))
                .children(add.map(|_| said::add_link().mt(4.0).mb(4.0))),
        )
        .child(
            col()
                .w_full()
                .pt(12.0)
                .gap(17.0)
                .child(presence)
                .children(status_line(s, user))
                .children(time_line(user, cx)),
        )
        .child(buttons(s, user, active))
}

/// The name of the workspace over the lower edge of the photo, as people outside see it.
fn company(s: &State) -> El {
    let team = s.store().team.clone();
    row()
        .pin(Some(0.0), None, Some(0.0), Some(0.0))
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .corners([0.0, 0.0, 8.0, 8.0])
        .fill(theme::alpha(theme::BLACK, 0.85))
        .child(crate::chrome::workspace_icon(
            s,
            &team.name,
            team.icon.as_deref(),
            16.0,
        ))
        .child(
            text(team.name.clone())
                .font(theme::LABEL_BOLD)
                .color(theme::WHITE)
                .shrink()
                .truncate(),
        )
}

fn shared_channels() -> El {
    col()
        .w_full()
        .padding(16.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            text("Slack Connect Channels")
                .font(theme::LABEL_BOLD)
                .color(theme::muted()),
        )
        .child(text("None").font(theme::BODY).color(theme::body()))
}

/// Opens the choice of whose eyes to look through.
fn choose_eyes(s: &mut State, button: &'static str, align: Align, tx: &mut Tx) {
    let team = s.store().team.name.clone();
    let now = s.profile.seen_as;
    let rows = [
        (
            format!("A coworker at {team}"),
            Icon::People,
            Eyes::Coworker,
        ),
        (
            "A contact from other organizations".to_owned(),
            Icon::Connect,
            Eyes::Contact,
        ),
    ];
    let rows = rows.map(|(label, icon, eyes)| {
        menus::Item::new(label, icon, move |s, _| s.profile.seen_as = Some(eyes))
            .checked(now == Some(eyes))
            .into()
    });
    menus::show(s, rows.into(), [0.0; 2], tx);
    menus::width(s, 321.0);
    menus::beside(s, button, Side::Bottom, align);
}

/// The strip over the own profile while the user sees it as somebody else does.
fn preview_strip(eyes: Eyes) -> El {
    let label = match eyes {
        Eyes::Coworker => "Viewing as Coworker",
        Eyes::Contact => "Viewing as External",
    };
    row()
        .w_full()
        .h(51.0)
        .px(16.0)
        .center_y()
        .fill(theme::link_wash())
        .child(
            ui::small_button("profile-eyes", label, Look::Primary)
                .fill(theme::selected())
                .radius(4.0)
                .gap(8.0)
                .child(Icon::Down.el(14.0, theme::on_color()))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    choose_eyes(s, "profile-eyes", Align::Start, tx);
                }),
        )
        .child(spacer())
        .child(
            ui::small_button("profile-exit", "Exit Preview", Look::Primary)
                .radius(4.0)
                .on_press(|s: &mut State| s.profile.seen_as = None),
        )
}

fn buttons(s: &State, user: &User, active: bool) -> El {
    let own = user.id == s.store().me;
    let mut out = row().w_full().px(2.0).pt(20.0).gap(8.0);
    if own && s.profile.seen_as.is_none() {
        out = out
            .child(
                ui::button("profile-status", "Set a status", Look::Plain)
                    .grow(1.0)
                    .on_press(open_status),
            )
            .child(
                ui::button("profile-as", "View as", Look::Plain)
                    .grow(1.0)
                    .gap(8.0)
                    .child(Icon::Down.el(14.0, theme::text()))
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        choose_eyes(s, "profile-as", Align::End, tx);
                    }),
            );
    } else if !user.deleted {
        let (dm, id) = (user.id.clone(), user.id.clone());
        out = out.child(
            ui::icon_text_button("profile-message", Icon::Bubble, "Message")
                .grow(1.0)
                .on_press(move |s: &mut State, _: &mut Tx| s.send(Cmd::OpenDm(vec![dm.clone()]))),
        );
        if active && !user.is_bot && !own {
            out = out.child(
                ui::icon_text_button("profile-huddle", Icon::Headphones, "Huddle")
                    .grow(1.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        crate::huddle::enter_with(s, std::slice::from_ref(&id), tx);
                    }),
            );
        } else if !user.is_bot {
            out = out.child(
                ui::button("profile-files", "View Files", Look::Plain)
                    .grow(1.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| open_files(s, &id, tx)),
            );
        }
        if can_be_vip(s, user) && !s.store().is_hidden(&user.id) {
            out = out.child(vip_button(s, &user.id, "profile-vip"));
        }
    }
    let id = user.id.clone();
    out.child(
        ui::button("profile-more", "", Look::Plain)
            .label("More actions")
            .min_w(36.0)
            .w(36.0)
            .px(0.0)
            .child(Icon::More.el(18.0, theme::text()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                menus::profile(s, &id, "profile-more", tx);
            }),
    )
}

fn vip_button(s: &State, id: &Id, key: &'static str) -> El {
    let on = is_vip(s, id);
    let (icon, help) = if on {
        (Icon::Check, "Remove from VIP")
    } else {
        (Icon::AddPerson, "Add to VIP")
    };
    let id = id.clone();
    ui::icon_text_button(key, icon, "VIP")
        .help(help)
        .on_press(move |s: &mut State, tx: &mut Tx| set_vip(s, &id, !on, tx))
}

fn section(title: &str) -> El {
    col()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            text(title)
                .role("heading")
                .font(theme::NAME)
                .color(theme::body()),
        )
}

fn contact(user: &User) -> Option<El> {
    let line = |icon: Icon, label: &str, value: &str, link: String| {
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(
                el().size(36.0, 36.0)
                    .radius(4.0)
                    .center()
                    .fill(theme::surface())
                    .child(icon.el(18.0, theme::muted())),
            )
            .child(
                col()
                    .shrink()
                    .child(text(label).font(theme::LABEL_BOLD).color(theme::body()))
                    .child(
                        ui::link(format!("contact-{label}"), &calm(value.to_owned()))
                            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx)),
                    ),
            )
    };
    if user.email.is_empty() && user.phone.is_empty() {
        return None;
    }
    let mut out = section("Contact information");
    if !user.email.is_empty() {
        let link = format!("mailto:{}", user.email);
        out = out.child(line(Icon::Mail, "Email Address", &user.email, link));
    }
    if !user.phone.is_empty() {
        let link = format!("tel:{}", user.phone);
        out = out.child(line(Icon::Phone, "Phone", &user.phone, link));
    }
    Some(out)
}

/// The fields that the workspace added.
fn about(s: &State, user: &User) -> Option<El> {
    let values = s.profile.values.get(&user.id)?;
    let mut lines = Vec::new();
    for field in &s.profile.fields {
        if let Some(section) = &s.profile.about_section
            && field.section != *section
        {
            continue;
        }
        let value = values[&field.id]["value"].as_str().unwrap_or_default();
        if value.is_empty() {
            continue;
        }
        let key = format!("about-{}", field.id);
        let words = |words: String| {
            text(calm(words))
                .font(theme::BODY)
                .color(theme::body())
                .selectable(true)
                .w_full()
                .wrap()
        };
        let shown = match field.kind.as_str() {
            "link" => {
                let alt = values[&field.id]["alt"].as_str().unwrap_or_default();
                let link = value.to_owned();
                let label = if alt.is_empty() { value } else { alt };
                ui::link(key, &calm(label.to_owned()))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx))
            }
            "user" => col().children(value.split(',').map(|id| {
                let id = Id::new(id);
                ui::link(format!("{key}-{id}"), &s.user_name(&id))
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&id, tx))
            })),
            "date" => words(long_date(value).unwrap_or_else(|| value.to_owned())),
            _ => words(value.to_owned()),
        };
        lines.push(
            col()
                .w_full()
                .child(
                    text(field.label.clone())
                        .font(theme::LABEL_BOLD)
                        .color(theme::muted()),
                )
                .child(shown),
        );
    }
    (!lines.is_empty()).then(|| section("About me").children(lines))
}

/// `2024-03-18` as `March 18, 2024`.
fn long_date(date: &str) -> Option<String> {
    let mut parts = date.splitn(3, '-').map(str::parse::<u32>);
    let (year, month, day) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    let known = (1..=12).contains(&month);
    known.then(|| lang::open().date(month, day, i32::try_from(year).ok(), false, false))
}

fn plugins(s: &State, user: &User) -> Option<El> {
    let parts = s.plugins.member_profile::<State>(user);
    (!parts.is_empty()).then(|| {
        col()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .children(parts)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clocks_have_two_halves() {
        let at =
            |hour: i64, minute: i64| clock(&LocalTime::at_offset((hour * 60 + minute) * 60_000, 0));
        assert_eq!(
            [at(0, 5), at(12, 0), at(13, 9)],
            ["12:05 AM", "12:00 PM", "1:09 PM"]
        );
    }

    #[test]
    fn dates_of_fields() {
        assert_eq!(long_date("2024-03-18").as_deref(), Some("March 18, 2024"));
        for odd in ["2024-13-01", "2024-00-01", "soon", "2024-03"] {
            assert_eq!(long_date(odd), None, "{odd}");
        }
    }
}

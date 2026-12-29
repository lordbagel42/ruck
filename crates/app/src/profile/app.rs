//! The profile of an app: what it is, where it is, and what it may do.

use ruck_slack::Id;
use ruck_slack::engine::Cmd;
use ruck_slack::model::{ChannelKind, User};
use rune::{Align, El, Tx, col, row, text};
use serde_json::Value;

use crate::icons::Icon;
use crate::menus::{self, Row};
use crate::state::{Pane, State};
use crate::theme;
use crate::ui::{self, Look};

#[derive(Clone, Default)]
pub struct Profile {
    description: String,
    active: usize,
    actions: Vec<String>,
    information: Vec<String>,
    url: String,
}

impl Profile {
    fn read(value: &Value) -> Option<Self> {
        let profile = &value["profile"];
        let word = |key: &str| profile[key].as_str().unwrap_or_default().to_owned();
        let lines = |key: &str| {
            profile["permissions"][key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        Some(Self {
            description: word("description"),
            active: profile["active_channels"].as_u64().unwrap_or(0) as usize,
            actions: lines("actions"),
            information: lines("information"),
            url: word("permissions_url"),
        })
    }
}

pub fn load(s: &mut State, app: &str) {
    if s.profile.apps.contains_key(app) || s.profile.asked_apps.contains(app) {
        return;
    }
    let key = app.to_owned();
    s.profile.asked_apps.insert(key.clone());
    let params = vec![("app", key.clone())];
    s.ask("apps.profile.get", params, move |s, result, _| {
        let Ok(answer) = result else { return };
        if let Some(profile) = Profile::read(&answer) {
            s.profile.apps.insert(key, profile);
        }
    });
}

pub fn tick(s: &mut State) -> bool {
    let Some(Pane::Profile(id)) = s.side_pane().cloned() else {
        return false;
    };
    let app = {
        let store = s.store();
        store
            .user(&id)
            .filter(|user| user.is_bot)
            .map(|user| user.api_app_id.clone())
            .unwrap_or_default()
    };
    if app.is_empty() || s.profile.asked_apps.contains(&app) {
        return false;
    }
    load(s, &app);
    true
}

pub fn sections(s: &State, user: &User) -> El {
    let profile = s.profile.apps.get(&user.api_app_id);
    let id = user.id.clone();
    let more = user.id.clone();
    let description = profile
        .map(|one| one.description.clone())
        .unwrap_or_default();
    let active = profile.map(|one| one.active).unwrap_or_default();
    let fold = if !description.is_empty() {
        Some(
            text(description)
                .font(theme::BODY)
                .color(theme::body())
                .w_full()
                .wrap(),
        )
    } else {
        None
    };
    let mut out = col().w_full().pb(16.0).child(
        col()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .child(
                row()
                    .w_full()
                    .gap(12.0)
                    .center_y()
                    .child(ui::avatar(&s.pictures, Some(user), 72.0).radius(8.0))
                    .child(
                        col().shrink().child(
                            row()
                                .gap(8.0)
                                .center_y()
                                .child(
                                    text(user.full_name().to_owned())
                                        .role("heading")
                                        .font(theme::HEADING)
                                        .color(theme::body())
                                        .shrink()
                                        .wrap(),
                                )
                                .child(ui::label_tag("APP")),
                        ),
                    ),
            )
            .children(fold)
            .children((active > 0).then(|| active_line(active)))
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(
                        ui::icon_label_button("app-add", Icon::Plus, "Add to Channel", Look::Plain)
                            .grow(1.0)
                            .on_press(move |s: &mut State, tx: &mut Tx| add_channels(s, &id, tx)),
                    )
                    .child(
                        ui::button("profile-more", "", Look::Plain)
                            .label("More actions")
                            .min_w(36.0)
                            .w(36.0)
                            .px(0.0)
                            .child(Icon::More.el(18.0, theme::text()))
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                menus::profile(s, &more, "profile-more", tx);
                            }),
                    ),
            ),
    );
    if let Some(profile) = profile {
        let known = !profile.actions.is_empty()
            || !profile.information.is_empty()
            || !profile.url.is_empty();
        if known {
            out = out
                .child(
                    row()
                        .w_full()
                        .px(16.0)
                        .child(rune::el().w_full().h(1.0).fill(theme::border())),
                )
                .child(permissions(user, profile));
        }
    }
    out
}

fn active_line(count: usize) -> El {
    let words = if count == 1 {
        "Active in 1 channel and DM".to_owned()
    } else {
        format!("Active in {count} channels and DMs")
    };
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            rune::el()
                .size(20.0, 22.5)
                .center()
                .child(Icon::Hash.el(20.0, theme::body())),
        )
        .child(
            text(words)
                .font(theme::BODY)
                .color(theme::body())
                .shrink()
                .wrap(),
        )
}

fn permissions(user: &User, profile: &Profile) -> El {
    let name = user.full_name().to_owned();
    let mut rows = Vec::new();
    if !profile.actions.is_empty() {
        rows.push(
            text(format!("Actions {name} can take"))
                .font(theme::BODY_BOLD)
                .color(theme::body()),
        );
        rows.extend(profile.actions.iter().map(|one| permission(one)));
    }
    if !profile.information.is_empty() {
        rows.push(
            text(format!("Information {name} can view"))
                .font(theme::BODY_BOLD)
                .color(theme::body()),
        );
        rows.extend(profile.information.iter().map(|one| permission(one)));
    }
    let mut out = col().w_full().child(
        col()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .child(
                text("Permissions")
                    .role("heading")
                    .font(theme::HEADER)
                    .color(theme::body()),
            )
            .child(col().w_full().pl(8.0).gap(12.0).children(rows)),
    );
    if !profile.url.is_empty() {
        let url = profile.url.clone();
        out = out.child(
            col().w_full().px(16.0).pb(16.0).child(
                ui::link(
                    "app-permissions",
                    "Full permissions, security and compliance",
                )
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
            ),
        );
    }
    out
}

fn permission(words: &str) -> El {
    row()
        .w_full()
        .gap(12.0)
        .items_start()
        .child(
            rune::el()
                .size(20.0, 22.5)
                .center()
                .child(Icon::Hash.el(18.0, theme::muted())),
        )
        .child(
            text(words.to_owned())
                .font(theme::BODY)
                .color(theme::body())
                .grow(1.0)
                .wrap(),
        )
}

fn add_channels(s: &mut State, bot: &Id, tx: &mut Tx) {
    let bot = bot.clone();
    let rows = move |s: &State| -> Vec<Row> {
        let query = s.menus.find().to_lowercase();
        let bot = bot.clone();
        s.store()
            .channels()
            .filter(|channel| {
                matches!(channel.kind, ChannelKind::Public | ChannelKind::Private)
                    && !channel.is_archived
                    && channel.is_member
            })
            .filter(|channel| query.is_empty() || channel.name.to_lowercase().contains(&query))
            .map(|channel| {
                let id = channel.id.clone();
                let bot = bot.clone();
                menus::Item::new(format!("#{}", channel.name), Icon::Hash, move |s, _| {
                    invite(s, &id, &bot);
                })
                .into()
            })
            .collect()
    };
    menus::show_find(s, rows, "app-add", Align::Start, "Search channels", tx);
}

fn invite(s: &mut State, channel: &Id, bot: &Id) {
    let bot_id = bot.to_string();
    let name = s.user_name(bot);
    let place = ui::place_name(s, channel);
    let params = vec![("channel", channel.to_string()), ("users", bot_id)];
    let target = channel.clone();
    s.ask(
        "conversations.invite",
        params,
        move |s, result, tx| match result {
            Ok(_) => {
                s.toast(format!("Added {name} to {place}"), tx);
                s.send(Cmd::Members(target.clone()));
                s.send(Cmd::ChannelInfo(target));
            }
            Err(error) => s.toast(format!("Could not add {name}: {error}"), tx),
        },
    );
}

//! The user's accounts at other services, which workflows and apps use.

use rune::{Cx, El, Tx, col, el, row, text};
use serde_json::Value;

use super::words;
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// An app, and the user's accounts for it.
pub struct App {
    id: String,
    name: String,
    icon: String,
    accounts: Vec<Account>,
}

#[derive(Clone)]
pub struct Account {
    token: String,
    /// The name at the service.
    user: String,
    /// The name of the service.
    provider: String,
    /// An administrator added it, so only they can remove it.
    managed: bool,
}

/// What the open window is about: an app, or an account to disconnect.
#[derive(Clone)]
pub enum Window {
    App(String),
    Remove(String, Account),
}

fn read(answer: &Value) -> Vec<App> {
    let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
    let apps = answer["apps"].as_object().into_iter().flatten();
    let apps = apps.map(|(id, app)| {
        let providers = app["providers"].as_object().into_iter().flatten();
        let accounts = providers.flat_map(|(_, provider)| {
            let tokens = provider["valid_tokens"].as_array().into_iter().flatten();
            tokens.map(|token| Account {
                token: text(token, "external_token_id"),
                user: text(token, "external_user_id"),
                provider: text(provider, "provider_name"),
                managed: token["auth_model"]
                    .as_str()
                    .is_some_and(|model| model.starts_with("dwa")),
            })
        });
        App {
            id: id.clone(),
            name: text(app, "app_name"),
            icon: text(app, "app_icon_url"),
            accounts: accounts.collect(),
        }
    });
    apps.collect()
}

pub fn load(s: &mut State) {
    s.ask(
        "apps.auth.external.userAuths.get",
        Vec::new(),
        |s, answer, tx| {
            match answer {
                Ok(answer) => {
                    s.settings.accounts = Some(read(&answer));
                    // The last account of the open app can be gone.
                    close_empty(s, tx);
                }
                Err(_) => {
                    s.settings.accounts.get_or_insert_default();
                }
            }
        },
    );
}

fn close_empty(s: &mut State, tx: &mut Tx) {
    let Some(Overlay::Account(Window::App(id))) = &s.overlay else {
        return;
    };
    let apps = s.settings.accounts.iter().flatten();
    let gone = !apps
        .filter(|app| app.id == *id)
        .any(|app| !app.accounts.is_empty());
    if gone {
        overlay::close(s, tx);
    }
}

fn check() -> El {
    el().role("img")
        .label("Connected")
        .child(Icon::CheckCircle.el(16.0, theme::good()))
}

fn icon(s: &State, app: &App) -> El {
    if app.icon.is_empty() {
        row()
            .size(32.0, 32.0)
            .center()
            .radius(7.0)
            .fill(theme::raised())
            .child(Icon::Apps.el(20.0, theme::muted()))
    } else {
        ui::picture(&s.pictures, &app.icon, 32.0)
    }
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let Some(apps) = &s.settings.accounts else {
        return row()
            .w_full()
            .justify_center()
            .child(ui::spinner(32.0, theme::link()));
    };
    if apps.is_empty() {
        return words("No accounts found", theme::body(), false);
    }
    let rows = apps.iter().map(|app| {
        let count = app.accounts.len();
        let count = (count > 1).then(|| {
            text(format!("{count} connected accounts"))
                .font(theme::BODY)
                .color(theme::muted())
        });
        let id = app.id.clone();
        let manage = ui::button(format!("manage-{id}"), "Manage", Look::Plain)
            .label(format!("Manage {}", app.name))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                overlay::push(s, Overlay::Account(Window::App(id.clone())));
            });
        let name = text(app.name.clone())
            .role("heading")
            .font(theme::BODY_BOLD)
            .color(theme::body())
            .truncate();
        row()
            .w_full()
            .mb(8.0)
            .gap(12.0)
            .center_y()
            .child(icon(s, app))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(row().gap(8.0).center_y().child(name).child(check()))
                    .children(count),
            )
            .child(manage)
    });
    col().w_full().children(rows)
}

pub fn window(s: &State, window: &Window) -> El {
    match window {
        Window::App(id) => manage(s, id),
        Window::Remove(app, account) => remove_view(app, account),
    }
}

fn manage(s: &State, id: &str) -> El {
    let mut apps = s.settings.accounts.iter().flatten();
    let Some(app) = apps.find(|app| app.id == id) else {
        return rune::el();
    };
    let mut body = Vec::new();
    let mut last = None;
    for account in &app.accounts {
        if last.replace(&account.provider) != Some(&account.provider) {
            let title = format!("Connected {} Accounts", account.provider);
            body.push(words(&title, theme::body(), true).role("heading").mt(4.0));
        }
        let name = text(account.user.clone())
            .font(theme::BODY_BOLD)
            .color(theme::body())
            .truncate();
        let managed = account
            .managed
            .then(|| words("Added by your administrator", theme::muted(), false));
        let button = (!account.managed).then(|| {
            let (app, account) = (app.name.clone(), account.clone());
            ui::button(
                format!("disconnect-{}", account.token),
                "Disconnect",
                Look::Plain,
            )
            .label(format!("Manage {}", account.user))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                tx.instant();
                let window = Window::Remove(app.clone(), account.clone());
                overlay::push(s, Overlay::Account(window));
            })
        });
        body.push(
            row()
                .w_full()
                .gap(16.0)
                .center_y()
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(row().gap(8.0).center_y().child(name).child(check()))
                        .children(managed),
                )
                .children(button),
        );
    }
    ui::modal(
        "account-window",
        &app.name,
        520.0,
        body,
        vec![
            ui::button("account-done", "Done", Look::Primary)
                .default_button()
                .on_press(overlay::close),
        ],
        overlay::close,
    )
}

fn remove_view(app: &str, account: &Account) -> El {
    let line = |words: &str| {
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(Icon::Close.el(16.0, theme::muted()).mt(3.0))
            .child(super::words(words, theme::body(), false).grow(1.0).shrink())
    };
    let token = account.token.clone();
    let changes = col()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .radius(8.0)
        .border(1.0, theme::border())
        .child(words("What will change:", theme::body(), true))
        .child(line(
            "Workflows that use this account for a data source will stop running.",
        ))
        .child(line(
            "If you’ve built a workflow using this account, those workflows will stop running.",
        ))
        .child(line(
            "You will need to sign in again when you run a workflow that uses this account.",
        ));
    let note = "Note: This will not revoke existing tokens, only remove them from Slack systems. You might be able to revoke them from the provider’s site.";
    let title = format!(
        "Are you sure you want to disconnect this {} account?",
        account.provider
    );
    ui::modal(
        "disconnect-window",
        &title,
        520.0,
        vec![
            words(&format!("{} · {app}", account.user), theme::body(), true),
            changes,
            words(note, theme::muted(), false),
        ],
        vec![
            ui::button("disconnect-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("disconnect-ok", "Disconnect", Look::Danger)
                .default_button()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    overlay::close(s, tx);
                    remove(s, &token);
                }),
        ],
        overlay::close,
    )
}

fn remove(s: &mut State, token: &str) {
    let params = vec![("external_token_id", token.to_owned())];
    s.ask("apps.auth.external.delete", params, |s, answer, tx| {
        if answer.is_err() {
            s.toast("Something went wrong. Please try again.".into(), tx);
        }
        load(s);
    });
}

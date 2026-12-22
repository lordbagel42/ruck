//! The first screen, and the way to add another workspace.

use std::sync::mpsc::{self, TryRecvError};

use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, row, text};
use taut_slack::client::{Error, Session, sign_in, sign_in_with_token};
use taut_slack::report;

use crate::chrome::workspace_icon;
use crate::icons::Icon;
use crate::state::State;
use crate::ui::{Look, button};
use crate::{settings, theme, ui};

#[derive(Default)]
pub struct Ui {
    pub error: Option<String>,
    /// The user adds a workspace while another one is open.
    pub open: bool,
    with_token: bool,
    help: bool,
    address: TextEdit,
    token: TextEdit,
    cookie: TextEdit,
    answer: Option<mpsc::Receiver<Result<Session, Error>>>,
}

impl Ui {
    /// The form over an open workspace.
    pub fn more() -> Self {
        Self {
            open: true,
            ..Self::default()
        }
    }

    /// The form after Slack ended a session.
    pub fn again(address: Option<String>, reason: &str) -> Self {
        let mut ui = Self {
            error: Some(format!("{reason}. Sign in again to continue.")),
            ..Self::default()
        };
        if let Some(address) = address {
            ui.address.insert(&address);
        }
        ui
    }
}

/// Takes the answer of a sign-in that runs. Returns whether the window must redraw.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(answer) = &s.sign_in.answer else {
        return false;
    };
    match answer.try_recv() {
        Ok(Ok(session)) => {
            s.set_aside(tx);
            s.connect(session, true);
        }
        Ok(Err(error)) => {
            s.sign_in.answer = None;
            s.sign_in.error = Some(error.to_string());
        }
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => s.sign_in.answer = None,
    }
    true
}

fn submit(s: &mut State, _: &mut Tx) {
    if s.sign_in.answer.is_some() {
        return;
    }
    let ui = &s.sign_in;
    let (address, token, cookie) = (
        ui.address.text.trim().to_owned(),
        ui.token.text.trim().to_owned(),
        ui.cookie.text.trim().to_owned(),
    );
    let missing = if ui.with_token && token.is_empty() {
        Some("Enter the token.")
    } else if !ui.with_token && address.is_empty() {
        Some("Enter the address of the workspace.")
    } else if cookie.is_empty() {
        Some("Enter the value of the “d” cookie.")
    } else if ui.with_token && !token.starts_with("xox") {
        Some("A token starts with “xoxc-”.")
    } else {
        None
    };
    if let Some(missing) = missing {
        s.sign_in.error = Some(missing.to_owned());
        return;
    }
    let with_token = ui.with_token;
    let waker = s.waker.clone();
    let (send, receive) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("taut-sign-in".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| Error::Network(error.to_string()))
                .and_then(|runtime| {
                    runtime.block_on(async {
                        if with_token {
                            sign_in_with_token(&address, &token, &cookie).await
                        } else {
                            sign_in(&address, &cookie).await
                        }
                    })
                });
            if send.send(result).is_ok()
                && let Some(waker) = waker
            {
                waker();
            }
        });
    s.sign_in.error = None;
    if started.is_ok() {
        s.sign_in.answer = Some(receive);
    }
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let form = &s.sign_in;
    let busy = form.answer.is_some();
    let adding = s.engine.is_some();
    let known = (!adding && !s.workspaces.list.is_empty()).then(|| {
        col()
            .w_full()
            .radius(8.0)
            .border(1.0, theme::border())
            .mb(24.0)
            .children(s.workspaces.list.iter().map(|workspace| {
                let id = workspace.id.clone();
                let host = workspace.session.base_url.trim_start_matches("https://");
                row()
                    .key(format!("saved-{id}"))
                    .role("button")
                    .label(format!("Open {}", workspace.name))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .h(60.0)
                    .px(16.0)
                    .gap(12.0)
                    .center_y()
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_workspace(&id, tx))
                    .child(workspace_icon(
                        s,
                        &workspace.name,
                        workspace.icon.as_deref(),
                        36.0,
                    ))
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .child(
                                text(workspace.name.clone())
                                    .font(theme::BODY_BOLD)
                                    .color(theme::text())
                                    .truncate(),
                            )
                            .child(
                                text(host.to_owned())
                                    .font(theme::LABEL)
                                    .color(theme::muted())
                                    .truncate(),
                            ),
                    )
                    .child(Icon::Right.el(18.0, theme::muted()))
            }))
    });
    let label = |label: &str| {
        text(label)
            .font(theme::BODY_BOLD)
            .color(theme::text())
            .pb(6.0)
    };
    let address = col()
        .w_full()
        .child(label(if form.with_token {
            "Workspace address (optional)"
        } else {
            "Workspace address"
        }))
        .child(
            ui::field(
                &form.address,
                "address",
                "Workspace address",
                "your-workspace.slack.com",
            )
            .on_edit(|s: &mut State| &mut s.sign_in.address)
            .on_submit(submit),
        );
    let token = form.with_token.then(|| {
        col().w_full().child(label("Token")).child(
            ui::field(&form.token, "token", "Token", "xoxc-…")
                .secure()
                .on_edit(|s: &mut State| &mut s.sign_in.token)
                .on_submit(submit),
        )
    });
    let cookie = col()
        .w_full()
        .child(label("Value of the “d” cookie"))
        .child(
            ui::field(&form.cookie, "cookie", "Value of the d cookie", "xoxd-…")
                .secure()
                .on_edit(|s: &mut State| &mut s.sign_in.cookie)
                .on_submit(submit),
        );
    let link = |key: &'static str, label: &str| {
        text(label)
            .key(key)
            .role("button")
            .font(theme::LABEL)
            .color(theme::link())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
    };
    let steps = [
        "Open your workspace in a browser and sign in.",
        "Open the developer tools. Go to Application, then Cookies, then app.slack.com.",
        "Copy the value of the cookie with the name “d”.",
    ];
    let help = form.help.then(|| {
        col()
            .w_full()
            .gap(6.0)
            .px(14.0)
            .py(14.0)
            .radius(8.0)
            .fill(theme::raised())
            .children(steps.iter().enumerate().map(|(at, step)| {
                row()
                    .gap(8.0)
                    .items_start()
                    .child(
                        text(format!("{}.", at + 1))
                            .font(theme::LABEL)
                            .color(theme::muted()),
                    )
                    .child(
                        text(*step)
                            .font(theme::LABEL)
                            .color(theme::text())
                            .shrink()
                            .wrap(),
                    )
            }))
            .child(
                text("Taut keeps these on this computer and sends them only to Slack.")
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .wrap(),
            )
    });
    let error = form.error.as_ref().map(|error| {
        row()
            .key("sign-in-error")
            .role("alert")
            .w_full()
            .gap(8.0)
            .px(12.0)
            .py(12.0)
            .items_start()
            .radius(8.0)
            .border(1.0, theme::red())
            .child(Icon::Info.el(18.0, theme::red()))
            .child(
                text(error.clone())
                    .font(theme::LABEL)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
            )
    });
    let form_view = col()
        .w_full()
        .gap(16.0)
        .child(address)
        .children(token)
        .child(cookie)
        .children(error)
        .child(
            button(
                "sign-in-now",
                if busy { "Signing in…" } else { "Sign in" },
                Look::Primary,
            )
            .w_full()
            .h(44.0)
            .disabled(busy)
            .on_press(submit),
        )
        .child(
            row()
                .w_full()
                .justify_between()
                .child(
                    link(
                        "with-token",
                        if form.with_token {
                            "Sign in without a token"
                        } else {
                            "Sign in with a token"
                        },
                    )
                    .on_press(|s: &mut State| {
                        s.sign_in.with_token = !s.sign_in.with_token;
                        s.sign_in.error = None;
                    }),
                )
                .children(
                    // The preferences, which have it too, are behind the sign-in.
                    (form.error.is_some() && !report::problems().is_empty()).then(|| {
                        link("copy-report", "Copy a report").on_press(settings::report::copy)
                    }),
                )
                .child(
                    link("where", "Where do I find these?")
                        .on_press(|s: &mut State| s.sign_in.help = !s.sign_in.help),
                ),
        )
        .children(help);
    let or = row()
        .w_full()
        .my(20.0)
        .gap(12.0)
        .center_y()
        .child(el().grow(1.0).h(1.0).fill(theme::border()))
        .child(text("or").font(theme::LABEL).color(theme::muted()))
        .child(el().grow(1.0).h(1.0).fill(theme::border()));
    let content = col()
        .w(420.0)
        .max_w_frac(0.92)
        .py(40.0)
        .items_center()
        .child(
            text(if adding {
                "Add a workspace"
            } else {
                "Sign in to your workspace"
            })
            .role("heading")
            .font(theme::DISPLAY)
            .color(theme::text())
            .pb(8.0),
        )
        .child(
            text("Taut uses the session of a browser where you are signed in to Slack.")
                .font(theme::BODY)
                .color(theme::muted())
                .align(rune::Align::Center)
                .wrap()
                .pb(28.0),
        )
        .children(known)
        .child(form_view)
        .child(or)
        .child(
            button("test-workspace", "Open the test workspace", Look::Plain)
                .w_full()
                .h(44.0)
                .on_press(|s: &mut State| s.open_test_workspace(&taut_mock::Options::default())),
        )
        .child(
            text("It runs on this computer. You do not need an account.")
                .font(theme::LABEL)
                .color(theme::muted())
                .pt(8.0),
        );
    col()
        .key("sign-in")
        .role("main")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .child(
            row()
                .w_full()
                .h(44.0)
                .px(12.0)
                .center_y()
                .window_drag()
                .children(adding.then(|| {
                    ui::icon_button(
                        "back-to-workspace",
                        "Back to the workspace",
                        Icon::ArrowLeft,
                    )
                    .on_press(|s: &mut State| s.sign_in = Ui::default())
                })),
        )
        .child(
            ui::scroller("sign-in-form")
                .grow(1.0)
                .items_center()
                .child(content),
        )
}

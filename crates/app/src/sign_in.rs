//! The first screen, and the way to add another workspace.

use std::sync::mpsc::{self, TryRecvError};

use ruck_slack::Id;
use ruck_slack::client::{Error, sign_in, sign_in_with_token};
use ruck_slack::magic::{self, Link, SignedIn};
use ruck_slack::report;
use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, row, text};

use crate::chrome::workspace_icon;
use crate::icons::Icon;
use crate::persist::Workspace;
use crate::state::State;
use crate::ui::{Look, button};
use crate::{desktop, keys, settings, theme, ui};

#[derive(Default)]
pub struct Ui {
    pub error: Option<String>,
    /// The user adds a workspace while another one is open.
    pub open: bool,
    /// The user adds another account of the workspace that is open.
    account: bool,
    by_cookie: bool,
    with_token: bool,
    help: bool,
    address: TextEdit,
    token: TextEdit,
    cookie: TextEdit,
    /// The browser is open, and the user signs in there.
    waits: Option<Waits>,
    /// A link that came without that. Somebody else can send one to sign the user in to their own
    /// workspace, so the user must say that it is right.
    asks: Option<Link>,
    link: TextEdit,
    answer: Option<mpsc::Receiver<Result<SignedIn, Error>>>,
}

struct Waits {
    /// What the browser shows.
    url: String,
    /// The test workspace where the sign-in started.
    local: Option<String>,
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

    /// The form for another account of a workspace that is open.
    pub fn account(address: &str) -> Self {
        let mut ui = Self::more();
        ui.account = true;
        ui.address.insert(address);
        ui
    }
}

/// The steps of the form after the first one, for a snapshot.
pub fn scene(s: &mut State, step: u8) {
    s.sign_in = Ui::more();
    let ui = &mut s.sign_in;
    match step {
        0 => ui.by_cookie = true,
        1 | 2 => {
            ui.waits = Some(Waits {
                url: String::new(),
                local: None,
            });
            s.desktop.links_go_to = (step == 2).then(|| "Slack".to_owned());
        }
        _ => ui.asks = Link::find("slack://T0MOCK0001/magic-login/0-none"),
    }
}

impl Ui {
    /// Whether the browser will send a link.
    pub fn waits(&self) -> bool {
        self.waits.is_some()
    }
}

/// Takes the answer of a sign-in that runs. Returns whether the window must redraw.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let Some(answer) = &s.sign_in.answer else {
        return false;
    };
    let result = match answer.try_recv() {
        Err(TryRecvError::Empty) => return false,
        Err(TryRecvError::Disconnected) => None,
        Ok(result) => Some(result),
    };
    s.sign_in.answer = None;
    match result {
        Some(Ok(got)) => take(s, got, tx),
        Some(Err(error)) => s.sign_in.error = Some(error.to_string()),
        None => {}
    }
    true
}

/// Opens the first workspace of a sign-in. The others connect once it has loaded.
fn take(s: &mut State, got: SignedIn, tx: &mut Tx) {
    let waits = s.sign_in.waits.take();
    let mut sessions = got.sessions.into_iter();
    if let Some(first) = sessions.next() {
        s.set_aside(tx);
        s.connect(first, true);
    }
    for session in sessions {
        let Some(team) = session.team.as_deref().map(Id::new) else {
            continue;
        };
        let user = session.user.clone().map(Id::from);
        let id = s
            .workspaces
            .id_for(&team, user.as_deref().unwrap_or_default());
        if s.places().iter().any(|it| it.id == id && it.signed_out) {
            s.drop_side(&id);
        }
        let host = session.base_url.trim_start_matches("https://");
        s.workspaces.put(Workspace {
            // Its real name comes with its first connection.
            name: host.to_owned(),
            id,
            icon: None,
            session,
            user,
        });
        s.files.save_workspaces(s.workspaces.clone());
    }
    if let Some(url) = got.browser {
        s.browse(&url, tx);
        s.sign_in.open = true;
        s.sign_in.waits = Some(Waits {
            url,
            local: waits.and_then(|waits| waits.local),
        });
        s.sign_in.error =
            Some("Slack needs one more step. Go on in your browser, then come back.".into());
    }
}

/// Opens the browser, where the user signs in.
fn start(s: &mut State, tx: &mut Tx) {
    match magic::start(&s.sign_in.address.text) {
        Ok((url, local)) => {
            s.browse(&url, tx);
            s.sign_in.error = None;
            s.sign_in.waits = Some(Waits { url, local });
            desktop::expect_link(s);
        }
        Err(error) => s.sign_in.error = Some(error.to_string()),
    }
}

/// Goes back to the start of the form.
fn cancel(s: &mut State) {
    s.sign_in = Ui {
        open: s.sign_in.open,
        address: std::mem::take(&mut s.sign_in.address),
        ..Ui::default()
    };
}

/// Takes a link that another program opened, if it is one for signing in. It works like a
/// password, so nothing may show or save it.
pub fn take_link(s: &mut State, url: &str, _: &mut Tx) -> bool {
    let Some(link) = Link::find(url) else {
        return false;
    };
    // Browsers can open a link twice.
    if s.sign_in.answer.is_some() {
        return true;
    }
    if s.sign_in.waits.is_some() {
        exchange(s, link);
    } else {
        s.sign_in.open = s.engine.is_some();
        s.sign_in.asks = Some(link);
    }
    true
}

fn exchange(s: &mut State, link: Link) {
    let local = match &s.sign_in.waits {
        Some(waits) => waits.local.clone(),
        None => magic::start(&s.sign_in.address.text)
            .ok()
            .and_then(|(_, local)| local),
    };
    s.sign_in.link = TextEdit::default();
    run(
        s,
        async move { magic::exchange(&link, local.as_deref()).await },
    );
}

/// Takes the link that the user copied.
fn paste(s: &mut State, text: &str) {
    match Link::find(text) {
        Some(_) if s.sign_in.answer.is_some() => {}
        Some(link) => exchange(s, link),
        None => {
            s.sign_in.error =
                Some("This is not a link for signing in. It starts with “slack://”.".into());
        }
    }
}

fn submit_link(s: &mut State, tx: &mut Tx) {
    if s.sign_in.link.text.trim().is_empty() {
        tx.read_clipboard(|s: &mut State, content, _| paste(s, content.text()));
    } else {
        let text = s.sign_in.link.text.to_string();
        paste(s, &text);
    }
}

/// Signs in on another thread.
fn run(s: &mut State, work: impl Future<Output = Result<SignedIn, Error>> + Send + 'static) {
    let waker = s.waker.clone();
    let (send, receive) = mpsc::channel();
    let started = std::thread::Builder::new()
        .name("ruck-sign-in".into())
        .spawn(move || {
            let result = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|error| Error::Network(error.to_string()))
                .and_then(|runtime| runtime.block_on(work));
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
    run(s, async move {
        let session = if with_token {
            sign_in_with_token(&address, &token, &cookie).await?
        } else {
            sign_in(&address, &cookie).await?
        };
        Ok(SignedIn {
            sessions: vec![session],
            browser: None,
        })
    });
}

/// The workspaces that are saved, where none is open.
fn known(s: &State) -> El {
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
}

fn labelled(label: &str, field: El) -> El {
    let label = text(label).font(theme::BODY_BOLD).color(theme::text());
    col().w_full().child(label.pb(6.0)).child(field)
}

fn link(key: &'static str, label: &str) -> El {
    text(label)
        .key(key)
        .role("button")
        .font(theme::LABEL)
        .color(theme::link())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
}

fn main_button(s: &State, key: &'static str, label: &str) -> El {
    let busy = s.sign_in.answer.is_some();
    button(key, if busy { "Signing in…" } else { label }, Look::Primary)
        .w_full()
        .h(44.0)
        .disabled(busy)
}

/// The preferences, which have the report too, are behind the sign-in.
fn copy_report(s: &State) -> Option<El> {
    let wanted = s.sign_in.error.is_some() && !report::problems().is_empty();
    wanted.then(|| link("copy-report", "Copy a report").on_press(settings::report::copy))
}

fn error(s: &State) -> Option<El> {
    let error = s.sign_in.error.as_ref()?;
    let error = text(error.clone()).font(theme::LABEL).color(theme::text());
    Some(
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
            .child(error.shrink().wrap()),
    )
}

fn links(links: impl IntoIterator<Item = Option<El>>) -> El {
    row()
        .w_full()
        .justify_between()
        .children(links.into_iter().flatten())
}

fn address(s: &State, label: &str, submit: fn(&mut State, &mut Tx)) -> El {
    let placeholder = "your-workspace.slack.com";
    let edit = &s.sign_in.address;
    labelled(
        label,
        ui::field(edit, "address", "Workspace address", placeholder)
            .on_edit(|s: &mut State| &mut s.sign_in.address)
            .on_submit(submit),
    )
}

/// The first way: Slack's own page in the browser.
fn browser_form(s: &State) -> El {
    col()
        .w_full()
        .gap(16.0)
        .child(address(s, "Workspace address (optional)", start))
        .children(error(s))
        .child(main_button(s, "sign-in-browser", "Sign in with your browser").on_press(start))
        .child(links([
            Some(
                link("use-cookie", "Use a cookie instead").on_press(|s: &mut State| {
                    s.sign_in.by_cookie = true;
                    s.sign_in.error = None;
                }),
            ),
            copy_report(s),
        ]))
}

/// The browser is open.
fn waiting(s: &State) -> El {
    let form = &s.sign_in;
    let has_text = !form.link.text.trim().is_empty();
    let other = s.desktop.links_go_to.as_ref().map(|name| {
        let news = format!("Slack’s links open in {name} on this computer, and not in Ruck.");
        col()
            .key("links-elsewhere")
            .w_full()
            .gap(10.0)
            .px(14.0)
            .py(14.0)
            .radius(8.0)
            .fill(theme::raised())
            .child(text(news).font(theme::LABEL).color(theme::text()).wrap())
            .child(
                button(
                    "borrow-links",
                    "Open them in Ruck until I am signed in",
                    Look::Plain,
                )
                .w_full()
                .on_press(desktop::borrow_links),
            )
    });
    col()
        .w_full()
        .gap(16.0)
        .children(other)
        .child(labelled(
            if desktop::gets_links(s) {
                "Nothing happens here? Copy the link from the browser"
            } else {
                "Link from the browser"
            },
            ui::field(&form.link, "link", "Link from the browser", "slack://…")
                .secure()
                .on_edit(|s: &mut State| &mut s.sign_in.link)
                .on_submit(submit_link),
        ))
        .children(error(s))
        .child(
            main_button(
                s,
                "use-link",
                if has_text {
                    "Sign in"
                } else {
                    "Paste the link"
                },
            )
            .on_press(submit_link),
        )
        .child(links([
            Some(link("browser-again", "Open the browser again").on_press(
                |s: &mut State, tx: &mut Tx| {
                    let url = s.sign_in.waits.as_ref().map(|waits| waits.url.clone());
                    if let Some(url) = url {
                        s.browse(&url, tx);
                    }
                },
            )),
            copy_report(s),
            Some(link("cancel-sign-in", "Cancel").on_press(cancel)),
        ]))
}

/// A link came, but nobody here asked for one.
fn question(s: &State, link: &Link) -> El {
    let taken = link.clone();
    col()
        .w_full()
        .gap(16.0)
        .child(
            main_button(s, "trust-link", "Yes, sign in").on_press(move |s: &mut State| {
                if s.sign_in.answer.is_none() {
                    exchange(s, taken.clone());
                    s.sign_in.asks = None;
                }
            }),
        )
        .child(
            button("refuse-link", "Cancel", Look::Plain)
                .w_full()
                .h(44.0)
                .on_press(|s: &mut State| s.sign_in = Ui::default()),
        )
}

/// The second way: what the user copies out of a browser.
fn cookie_form(s: &State) -> El {
    let form = &s.sign_in;
    let token = form.with_token.then(|| {
        labelled(
            "Token",
            ui::field(&form.token, "token", "Token", "xoxc-…")
                .secure()
                .on_edit(|s: &mut State| &mut s.sign_in.token)
                .on_submit(submit),
        )
    });
    let cookie = labelled(
        "Value of the “d” cookie",
        ui::field(&form.cookie, "cookie", "Value of the d cookie", "xoxd-…")
            .secure()
            .on_edit(|s: &mut State| &mut s.sign_in.cookie)
            .on_submit(submit),
    );
    let steps = [
        "Open your workspace in Safari or Firefox and sign in.",
        "Open the web inspector. Go to Storage, then Cookies, then app.slack.com.",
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
                text("Ruck keeps these on this computer and sends them only to Slack.")
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .wrap(),
            )
    });
    let warning = row()
        .key("cookie-warning")
        .w_full()
        .gap(10.0)
        .px(14.0)
        .py(14.0)
        .items_start()
        .radius(8.0)
        .fill(theme::raised())
        .child(Icon::Warning.el(18.0, theme::red()))
        .child(
            text(
                "Use Safari or Firefox. A cookie from Chrome or Edge does not work, and Slack then \
                 ends the session of that browser.",
            )
            .font(theme::LABEL)
            .color(theme::text())
            .shrink()
            .wrap(),
        );
    let (place, other) = if form.with_token {
        ("Workspace address (optional)", "Sign in without a token")
    } else {
        ("Workspace address", "Sign in with a token")
    };
    col()
        .w_full()
        .gap(16.0)
        .child(warning)
        .child(address(s, place, submit))
        .children(token)
        .child(cookie)
        .children(error(s))
        .child(main_button(s, "sign-in-now", "Sign in").on_press(submit))
        .child(links([
            Some(link("with-token", other).on_press(|s: &mut State| {
                s.sign_in.with_token = !s.sign_in.with_token;
                s.sign_in.error = None;
            })),
            copy_report(s),
            Some(
                link("where", "Where do I find these?")
                    .on_press(|s: &mut State| s.sign_in.help = !s.sign_in.help),
            ),
        ]))
        .children(help)
        .child(
            link("use-browser", "Sign in with your browser instead").on_press(|s: &mut State| {
                s.sign_in.by_cookie = false;
                s.sign_in.error = None;
            }),
        )
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.sign_in;
    let adding = s.engine.is_some();
    let (title, detail, form) = if let Some(link) = &ui.asks {
        (
            "Sign in with this link?",
            "Another program opened a link that signs Ruck in to Slack. Continue only if you \
             signed in to Slack in your browser just now.",
            question(s, link),
        )
    } else if ui.waits.is_some() {
        (
            "Continue in your browser",
            if desktop::gets_links(s) {
                "Sign in to Slack there. Slack then sends you back to Ruck."
            } else {
                "Sign in to Slack there. Then copy the link that opens Slack’s app, and paste it here."
            },
            waiting(s),
        )
    } else {
        let title = if ui.account {
            "Add another account"
        } else if adding {
            "Add a workspace"
        } else {
            "Sign in to your workspace"
        };
        if ui.by_cookie {
            let detail =
                "Ruck uses the session of Safari or Firefox, where you are signed in to Slack.";
            (title, detail, cookie_form(s))
        } else {
            let detail = if ui.account {
                "Slack asks for your password in your browser. Sign in with the account that you \
                 want to add. Ruck never sees it."
            } else {
                "Slack asks for your password in your browser. Ruck never sees it."
            };
            (title, detail, browser_form(s))
        }
    };
    let first = ui.asks.is_none() && ui.waits.is_none();
    let known = (first && !adding && !s.workspaces.list.is_empty()).then(|| known(s));
    let line = || el().grow(1.0).h(1.0).fill(theme::border());
    let or = text("or").font(theme::LABEL).color(theme::muted());
    let test = first.then(|| {
        col()
            .w_full()
            .items_center()
            .child(
                row()
                    .w_full()
                    .my(20.0)
                    .gap(12.0)
                    .center_y()
                    .child(line())
                    .child(or)
                    .child(line()),
            )
            .child(
                button("test-workspace", "Open the test workspace", Look::Plain)
                    .w_full()
                    .h(44.0)
                    .on_press(|s: &mut State| {
                        s.open_test_workspace(&ruck_mock::Options::default());
                    }),
            )
            .child(
                text("It runs on this computer. You do not need an account.")
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .pt(8.0),
            )
    });
    let content = col()
        .w(420.0)
        .max_w_frac(0.92)
        .py(40.0)
        .items_center()
        .child(
            text(title)
                .role("heading")
                .font(theme::DISPLAY)
                .color(theme::text())
                .pb(8.0),
        )
        .child(
            text(detail)
                .font(theme::BODY)
                .color(theme::muted())
                .align(rune::Align::Center)
                .wrap()
                .pb(28.0),
        )
        .children(known)
        .child(form)
        .children(test);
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
                // The buttons of the window are here on a Mac.
                .pl(if keys::MAC { 86.0 } else { 12.0 })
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

#[cfg(test)]
mod tests {
    use ruck_mock::{ME, Mock, Options};

    use crate::testing::Window;

    fn mock(enterprise: bool) -> Mock {
        Mock::start(&Options {
            messages: 50,
            chatter: false,
            enterprise,
            ..Options::default()
        })
        .unwrap()
    }

    /// A window without a workspace, where the user typed the address of this one.
    fn window(mock: &Mock) -> Window {
        let mut window = Window::open((900.0, 800.0), None, None);
        window.frame();
        window.click("address");
        window.write(&mock.url());
        window
    }

    fn arrive(window: &mut Window, link: String) {
        window.run(move |s, tx| crate::desktop::on_link(s, &link, tx));
    }

    #[test]
    fn welcome_after_sign_in_can_be_replayed_from_preferences() {
        let mock = mock(false);
        let mut window = window(&mock);
        window.click("sign-in-browser");
        arrive(&mut window, mock.sign_in_link());
        window.loaded();
        assert!(window.rt.state.prefs.seen_welcome);
        window.click("welcome-next");
        window.click("welcome-back");
        for _ in 0..3 {
            window.click("welcome-next");
        }
        window.click("welcome-settings");
        window.click("welcome-replay");
        window.click("welcome-close");
        assert!(window.rt.state.overlay.is_none());
        window.run(|s, _| {
            let id = s.link.account.clone();
            s.open_saved(&id);
        });
        window.loaded();
        assert!(window.rt.state.overlay.is_none());
    }

    #[test]
    fn a_browser_signs_in_and_ruck_has_the_links_only_until_then() {
        for enterprise in [false, true] {
            let mock = mock(enterprise);
            let mut window = window(&mock);
            window.click("sign-in-browser");
            window.until("Ruck gets the links", |s| s.prefs.links_borrowed.is_some());
            arrive(&mut window, mock.sign_in_link());
            window.loaded();
            window.until("Ruck gives them back", |s| s.prefs.links_borrowed.is_none());
            let s = &window.rt.state;
            let team = if enterprise {
                "E0MOCK0001"
            } else {
                "T0MOCK0001"
            };
            assert_eq!(s.workspaces.list.len(), 1);
            assert_eq!(&*s.workspaces.list[0].id, team);
            assert!(!s.sign_in.open && s.prefs.links_before.is_none());
            // Only the link of the organization wants a session that is bound to this device.
            assert_eq!(s.workspaces.list[0].session.key.is_some(), enterprise);
            if enterprise {
                mock.unbind_sessions("/");
                window.until("Ruck keeps the session without its key", |s| {
                    s.send(ruck_slack::Cmd::SetAway(false));
                    s.workspaces.list[0].session.key.is_none()
                });
            }
            assert_eq!(mock.ended_sessions(), [""; 0]);
        }
    }

    #[test]
    fn a_link_that_nobody_asked_for_needs_a_yes() {
        let mock = mock(false);
        let mut window = window(&mock);
        arrive(&mut window, mock.sign_in_link());
        window.click("refuse-link");
        assert!(window.rt.state.sign_in.asks.is_none());
        assert!(window.rt.state.engine.is_none());

        window.click("address");
        window.write(&mock.url());
        arrive(&mut window, mock.sign_in_link());
        assert!(window.rt.state.sign_in.answer.is_none());
        window.click("trust-link");
        window.loaded();
    }

    #[test]
    fn a_copied_link_works_once() {
        let mock = mock(false);
        let link = mock.sign_in_link();
        for error in [None, Some("one time only")] {
            let mut window = window(&mock);
            window.click("sign-in-browser");
            let submit = |window: &mut Window, text: &str| {
                window.run(|s, _| {
                    s.sign_in.link = Default::default();
                    s.sign_in.link.insert(text);
                });
                window.click("use-link");
            };
            submit(&mut window, "hello");
            let news = window.rt.state.sign_in.error.clone().unwrap();
            assert!(news.contains("not a link"), "{news}");
            submit(&mut window, &link);
            let Some(error) = error else {
                window.loaded();
                continue;
            };
            window.until("the error", |s| s.sign_in.error.is_some());
            let s = &window.rt.state.sign_in;
            let news = s.error.clone().unwrap();
            assert!(news.contains(error), "{news}");
            assert!(!news.contains("mock"), "{news}");
            assert!(s.waits(), "the user can go on in the browser");
        }
    }

    #[test]
    fn a_second_workspace_leaves_the_first_one_open() {
        let mock = mock(true);
        let mut window = Window::with_messages(50);
        window.run(|s, _| s.sign_in = super::Ui::more());
        window.click("address");
        window.write(&mock.url());
        window.click("sign-in-browser");
        arrive(&mut window, mock.sign_in_link());
        window.until("the organization", |s| {
            s.store().booted && &*s.store().team.id == "E0MOCK0001"
        });
        assert_eq!(window.rt.state.places().len(), 2);
    }

    #[test]
    fn another_account_of_the_same_workspace_joins_from_the_account_menu() {
        let mock = mock(false);
        let mut window = window(&mock);
        window.rt.state.prefs.seen_welcome = true;
        window.click("sign-in-browser");
        arrive(&mut window, mock.sign_in_link());
        window.loaded();
        window.until("the first account is kept", |s| {
            s.workspaces.list.len() == 1
        });
        window.run(crate::chrome::open_account_menu);
        window.rt.click_by_role("menuitem", "Add another account");
        assert_eq!(window.rt.state.sign_in.address.text, mock.url());
        window.click("sign-in-browser");
        arrive(&mut window, mock.sign_in_link_for("UADA"));
        window.until("the second account", |s| {
            *s.store().me == *"UADA" && s.places().len() == 2
        });
        let list = &window.rt.state.workspaces.list;
        let ids: Vec<_> = list.iter().map(|one| one.id.to_string()).collect();
        assert_eq!(ids, ["T0MOCK0001", "T0MOCK0001-UADA"]);
        let users: Vec<_> = list
            .iter()
            .map(|one| one.user.clone().unwrap_or_default().to_string())
            .collect();
        assert_eq!(users, [ME, "UADA"]);
    }

    #[test]
    fn the_workspace_menu_adds_another_account() {
        let mock = mock(false);
        let mut window = window(&mock);
        window.click("sign-in-browser");
        arrive(&mut window, mock.sign_in_link());
        window.loaded();
        window.run(crate::chrome::open_workspace_menu);
        window.rt.click_by_role("menuitem", "Add another account");
        assert_eq!(window.rt.state.sign_in.address.text, mock.url());
        assert_eq!(window.rt.state.places().len(), 1);
    }
}

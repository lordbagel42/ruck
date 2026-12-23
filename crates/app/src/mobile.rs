//! Signs the user in to Slack on their phone with a code to scan.

use qrcodegen::{QrCode, QrCodeEcc};
use rune::{El, Pixels, SurfaceFit, Tx, col, el, row, text};
use taut_slack::body::{Inline, Style};

use crate::icons::Icon;
use crate::messages::body::{self, Paint};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{cards::Load, theme};

/// Each step, with the words between stars in bold.
const STEPS: [&str; 4] = [
    "Open Slack on your mobile device. From the home tab, swipe right.",
    "Tap *Add a workspace* at the bottom of the pane.",
    "Tap *Sign in to another workspace* at the bottom of the list.",
    "Tap *Scan QR Code.*",
];

#[derive(Default)]
pub struct Ui {
    load: Load,
    /// The picture of the link. Whoever has the link is signed in, so it goes nowhere else.
    code: Option<Pixels>,
    /// Which question the answer must belong to.
    asked: u32,
}

pub fn open(s: &mut State, _: &mut Tx) {
    load(s);
    overlay::push(s, Overlay::Mobile);
}

fn load(s: &mut State) {
    let ui = &mut s.mobile;
    ui.asked += 1;
    ui.code = None;
    ui.load = Load::Now;
    let asked = ui.asked;
    let params = vec![("reason", "qr-code-signin".into())];
    s.ask_account("auth.magicLogins.create", params, move |s, result, _| {
        if s.mobile.asked != asked {
            return;
        }
        let code = result.and_then(|answer| {
            let store = s.store();
            let link = answer["magic_login_url"]
                .as_str()
                .filter(|link| !link.is_empty())
                .ok_or("no link")?;
            let link = format!(
                "{link}?src=qr_code&user_id={}&team_id={}",
                store.me, store.team.id
            );
            QrCode::encode_text(&link, QrCodeEcc::Medium).map_err(|error| error.to_string())
        });
        s.mobile.load = match code {
            Ok(code) => {
                s.mobile.code = Some(picture(&code));
                Load::Done
            }
            Err(error) => Load::Failed(error),
        };
    });
}

/// Black squares on white, with the empty edge that a camera needs.
fn picture(code: &QrCode) -> Pixels {
    const DOT: i32 = 8;
    const EDGE: i32 = 3;
    let side = (code.size() + 2 * EDGE) * DOT;
    let rgba = (0..side * side).flat_map(|at| {
        let (x, y) = (at % side / DOT - EDGE, at / side / DOT - EDGE);
        let shade = if code.get_module(x, y) { 0 } else { 255 };
        [shade, shade, shade, 255]
    });
    Pixels::from_rgba(side as u32, side as u32, rgba.collect())
}

/// One line with the words between stars in bold.
fn line(s: &State, words: &str) -> El {
    let items: Vec<_> = words
        .split('*')
        .enumerate()
        .map(|(at, part)| {
            let style = if at % 2 == 1 {
                Style::BOLD
            } else {
                Style::default()
            };
            Inline::Text(part.to_owned(), style)
        })
        .collect();
    let paint = Paint {
        color: theme::text(),
        jumbo: false,
        ..Paint::default()
    };
    body::run(s, &items, paint)
}

fn code(s: &State, team: &str) -> El {
    let place = col().w_full().h_full().center().gap(4.0);
    match (&s.mobile.load, &s.mobile.code) {
        (Load::Failed(_), _) => place
            .gap(16.0)
            .child(
                text("Sorry, an error occurred while generating the QR code.")
                    .role("alert")
                    .font(theme::BODY)
                    .color(theme::text()),
            )
            .child(
                ui::button("mobile-again", "Refresh QR code", Look::Plain)
                    .on_press(|s: &mut State| load(s)),
            ),
        (_, Some(code)) => {
            let me = s.store().me.clone();
            let email = s.store().user(&me).map(|me| me.email.clone());
            place
                .child(
                    el().size(204.0, 204.0)
                        .role("img")
                        .label("QR code to sign in to the workspace on the Slack mobile app")
                        .radius(8.0)
                        .pixels_fit(code, SurfaceFit::Fill),
                )
                .child(
                    text(team.to_owned())
                        .font(theme::NAME)
                        .color(theme::text())
                        .mt(6.0),
                )
                .children(email.filter(|email| !email.is_empty()).map(|email| {
                    line(s, &format!("You’re signing in as *{email}*.")).align(rune::Align::Center)
                }))
        }
        _ => place.child(ui::spinner(48.0, theme::link()).label("Generating QR code")),
    }
}

pub fn view(s: &State) -> El {
    let team = s.store().team.name.clone();
    let steps = STEPS.iter().enumerate().map(|(at, step)| {
        row()
            .w_full()
            .gap(15.0)
            .items_start()
            .child(
                el().size(24.0, 24.0)
                    .radius(12.0)
                    .fill(theme::green())
                    .center()
                    .child(
                        text((at + 1).to_string())
                            .font(theme::BODY_BOLD)
                            .color(theme::on_color()),
                    ),
            )
            .child(line(s, step).grow(1.0).shrink().wrap())
    });
    let title = format!("Sign in to {team} on mobile");
    ui::dialog(
        "mobile-window",
        &title,
        520.0,
        [
            row()
                .w_full()
                .h(300.0)
                .fill(theme::yellow_wash())
                .child(code(s, &team))
                .child(
                    ui::icon_button("dialog-close", "Close", Icon::Close)
                        .pin(None, Some(24.0), Some(24.0), None)
                        .on_press(overlay::close),
                ),
            col()
                .key("mobile-steps")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .px(24.0)
                        .pt(20.0)
                        .pb(32.0)
                        .child(
                            text(title.clone())
                                .role("heading")
                                .font(theme::HEADING)
                                .color(theme::text())
                                .w_full()
                                .wrap(),
                        )
                        .child(
                            text("To access this workspace on your phone:")
                                .font(theme::BODY)
                                .color(theme::text())
                                .mt(17.0),
                        )
                        .child(col().w_full().pl(20.0).pt(15.0).gap(10.0).children(steps)),
                ),
        ],
    )
}

#[cfg(test)]
pub fn is_ready(s: &State) -> bool {
    s.mobile.code.is_some()
}

//! Signing in with the browser, as `crates/slack/src/magic.rs` describes it.
//!
//! The addresses, the two links and the exchange are Slack's. What the pages show is made up,
//! because nobody can see Slack's without an account.

use std::collections::HashMap;

use axum::extract::{Query, State as Shared};
use axum::http::{HeaderMap, Method, Uri, header};
use axum::response::{Html, IntoResponse, Json, Redirect, Response};
use serde_json::{Map, json};

use crate::server::State;
use crate::{bound, enterprise};

/// Secrets that nobody used yet, and whose they are.
#[derive(Default)]
pub struct Links {
    last: u32,
    open: HashMap<String, Secret>,
}

struct Secret {
    user: String,
    /// The link said that the session must be bound to a device.
    bound: bool,
}

impl State {
    /// The link that the browser opens after a user signed in. It works once.
    ///
    /// Slack has two kinds. An organization gives one secret for its workspace and one for all of
    /// it, so that a client must see that both are the same.
    pub fn sign_in_link(&self, user: &str) -> String {
        let team = self.lock().team["id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let mut links = self.links();
        let mut secret = |team: &str| {
            links.last += 1;
            let secret = format!("{}-mock{:08x}", links.last, crate::world::now() as u32);
            let whole = format!("z-app-{team}-{secret}");
            let user = user.to_owned();
            let bound = self.has_org();
            links.open.insert(whole.clone(), Secret { user, bound });
            (secret, whole)
        };
        if self.has_org() {
            let ((_, one), (_, all)) = (secret(&team), secret(enterprise::ORG));
            format!("slack://login-v2?0.host=slack.com&0.tokens={one}_{all}&0.dpop=1")
        } else {
            format!("slack://{team}/magic-login/{}", secret(&team).0)
        }
    }
}

fn page(title: &str, body: &str) -> Html<String> {
    Html(format!(
        "<!doctype html><meta charset=utf-8><title>{title}</title>\
         <style>body{{font:16px/1.5 sans-serif;max-width:32em;margin:15vh auto;padding:0 1em;\
         background:#1a1d21;color:#d1d2d3}}a{{color:#1d9bd1}}code{{word-break:break-all}}</style>\
         <h1>{title}</h1>{body}"
    ))
}

/// Where a client starts the browser.
pub async fn start(Shared(state): Shared<State>) -> Response {
    if state.has_org() {
        return Redirect::to("/company").into_response();
    }
    let body = "<p>This page stands in for Slack’s. <a href=\"/ssb/signed_in\">Sign in</a>";
    page("Sign in to Test Workspace", body).into_response()
}

/// The page of the company that says who its people are. A client that sends its cookie here has
/// a fault.
pub async fn company() -> Html<String> {
    page(
        "Test Organization",
        "<p>This page stands in for single sign-on. <a href=\"/ssb/signed_in\">Continue</a>",
    )
}

/// The page that hands the user over to the app. `user` names somebody else than the default.
pub async fn done(
    Shared(state): Shared<State>,
    Query(params): Query<HashMap<String, String>>,
) -> Html<String> {
    let me = state.lock().me.clone();
    let user = params
        .get("user")
        .filter(|id| state.lock().users.contains_key(*id));
    let link = state
        .sign_in_link(user.unwrap_or(&me))
        .replace('&', "&amp;");
    let body = format!(
        "<p>You are signed in. The app opens now. If it does not, \
         <a id=\"link\" href=\"{link}\">open it</a>, or copy this link into it:</p>\
         <p><code>{link}</code></p><script>location.href = link.href</script>"
    );
    page("Opening the app", &body)
}

/// `auth.loginMagicBulk`, which has no token.
pub async fn exchange(
    Shared(state): Shared<State>,
    Query(params): Query<HashMap<String, String>>,
    (method, uri, head): (Method, Uri, HeaderMap),
) -> Response {
    let secrets = params.get("magic_tokens").map_or("", String::as_str);
    if secrets.is_empty() || params.get("ssb").is_none_or(|ssb| ssb != "1") {
        return Json(json!({"ok": false, "error": "invalid_arguments"})).into_response();
    }
    let mut results = Map::new();
    let mut cookie = None;
    let mut key = None;
    for secret in secrets.split(',') {
        let known = state.links().open.remove(secret);
        let mut refused = None;
        if known.as_ref().is_some_and(|known| known.bound) && key.is_none() {
            match bound::key(&head, &method, &uri) {
                Ok(shown) => key = Some(shown),
                Err(problem) => refused = Some(problem),
            }
        }
        let user = known.map(|known| known.user);
        let result = match &user {
            // What Slack says then is not known.
            Some(_) if refused.is_some() => {
                state.bound().ended.extend(refused.map(str::to_owned));
                json!({"ok": false, "error": "invalid_dpop_proof"})
            }
            Some(user) => {
                let mut team = state.lock().team.clone();
                team["url"] = format!("{}/", state.base).into();
                if state.has_org() {
                    team["enterprise_id"] = enterprise::ORG.into();
                }
                json!({"ok": true, "team": team, "user": {"id": user}, "redir": "/ssb/client"})
            }
            None => json!({"ok": false, "error": "invalid_token"}),
        };
        cookie = cookie.or(user.filter(|_| refused.is_none()));
        results.insert(secret.to_owned(), result);
    }
    let answer = Json(json!({"ok": true, "token_results": results}));
    match cookie {
        Some(user) => {
            let cookie = match key {
                Some(key) => state.bound().start(&user, key),
                None => crate::Mock::cookie(&user),
            };
            let cookie = format!("d={cookie}; path=/; HttpOnly; SameSite=Lax");
            ([(header::SET_COOKIE, cookie)], answer).into_response()
        }
        None => answer.into_response(),
    }
}

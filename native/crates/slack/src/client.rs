//! Slack's web API over one pooled HTTP client.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use reqwest::header::{HeaderMap, HeaderValue};
use reqwest::multipart::{Form, Part};
use reqwest::{Method, StatusCode};
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::AVATARS;
use crate::otel::{self, Span};
use crate::proof::{self, Kept, Key};
use crate::{Id, guard, magic, report, trace};

/// Where to connect and how to prove who the user is. The mock server and real Slack only differ
/// in `base_url`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The workspace's origin, such as `https://example.slack.com`.
    pub base_url: String,
    pub token: String,
    /// The value of the `d` cookie.
    pub cookie: String,
    /// The organization that owns the workspace, on Enterprise Grid.
    #[serde(default)]
    pub enterprise: Option<String>,
    /// The ID of what the token is for: a workspace, or an organization.
    #[serde(default)]
    pub team: Option<String>,
    /// The ID of the user that it signs in.
    #[serde(default)]
    pub user: Option<String>,
    /// The token for one workspace of an organization, beside the token for all of it.
    #[serde(default)]
    pub workspace: Option<WorkspaceToken>,
    /// The other cookies of a session that a link started, which follow what Slack says. A cookie
    /// that the user copied has none, and stays as it is.
    #[serde(default)]
    pub cookies: Option<BTreeMap<String, String>>,
    /// The key of this device that the session is bound to. See [`proof`].
    #[serde(default)]
    pub key: Option<Kept>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceToken {
    /// The workspace's ID.
    pub id: String,
    pub token: String,
}

impl Session {
    /// The token and what it is for, in the way that Slack's client says it with each request:
    /// the organization and the owner of the token, or only the workspace.
    fn place(&self, workspace: bool) -> (&str, Option<String>) {
        let (token, owner) = match &self.workspace {
            Some(one) if workspace => (&one.token, Some(&one.id)),
            _ => (&self.token, self.team.as_ref()),
        };
        let route = owner.map(|owner| match &self.enterprise {
            Some(enterprise) => format!("{enterprise}:{owner}"),
            None => owner.clone(),
        });
        (token, route)
    }
}

// Keeps credentials out of logs and panic messages.
impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// Slack answered with this error code.
    Slack(String),
    Network(String),
    /// A file on this computer cannot be read or written.
    File(String),
}

impl Error {
    /// Whether the user has to sign in again.
    pub fn is_signed_out(&self) -> bool {
        matches!(self, Self::Slack(code) if matches!(
            code.as_str(),
            proof::NO_KEY | "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive"
                | "user_removed_from_team" | "user_in_no_workspaces" | "org_login_required"
                | "two_factor_setup_required" | "mobile_login_required"
        ))
    }
}

/// Slack's error codes, and Taut's own ones for a sign-in, that need more words than they have.
fn words(code: &str) -> Option<&'static str> {
    Some(match code {
        NOT_SLACK => "This is not the address of a Slack workspace",
        NO_WORKSPACE => "Slack has no workspace at this address",
        COOKIE_REFUSED => {
            "Slack did not accept the cookie. Open the workspace in Safari or Firefox, sign in, and \
             copy the value of the “d” cookie again"
        }
        NEEDS_SSO => {
            "This workspace uses single sign-on, and the cookie is not signed in there. Sign in to \
             the workspace in your browser first. Then copy the value of the “d” cookie again"
        }
        OTHER_WORKSPACE => {
            "The cookie works, but not for this workspace. Sign in to this workspace in the same \
             browser. Then try again"
        }
        NO_TOKEN => {
            "Slack accepted the cookie, but its page has no token. Use “Sign in with a token”"
        }
        magic::HALF => {
            "Slack took the link, but did not open the workspace. Open the browser again, or use a \
             cookie"
        }
        magic::OTHER_BINDING => {
            "Slack wants to bind this session to your device in a way that Taut Native does not know. Taut Native \
             did not use the session"
        }
        proof::NO_KEY => {
            "Taut Native cannot read the key of this session in the key store of your system, so it sent \
             nothing to Slack. Unlock the key store and open the workspace, or sign in again"
        }
        "invalid_token" => {
            "This link does not work any longer. A link works one time only. Open the browser again"
        }
        LIMITED => "Slack asks for a pause. Try again in a few minutes",
        "invalid_auth" | "not_authed" => "Slack did not accept the token with this cookie",
        "token_revoked" | "token_expired" => "Slack ended this session",
        "account_inactive" => "This account is not active",
        "user_removed_from_team" | "user_in_no_workspaces" => {
            "This account is not in the workspace any longer"
        }
        "org_login_required" => "Your organization wants you to sign in to it again",
        "two_factor_setup_required" => {
            "The workspace needs two-factor authentication. Set it up in your browser"
        }
        "mobile_login_required" => "The workspace allows this account only on a phone",
        _ => return None,
    })
}

const NOT_SLACK: &str = "not_a_slack_address";
const NO_WORKSPACE: &str = "no_such_workspace";
const COOKIE_REFUSED: &str = "cookie_not_accepted";
const NEEDS_SSO: &str = "sso_sign_in_needed";
const OTHER_WORKSPACE: &str = "not_in_this_workspace";
const NO_TOKEN: &str = "page_without_token";
pub(crate) const LIMITED: &str = "ratelimited";

/// Whether an error of [`sign_in`] says what is wrong with the cookie.
pub(crate) fn is_about_cookie(code: &str) -> bool {
    [COOKIE_REFUSED, NEEDS_SSO, OTHER_WORKSPACE, NO_TOKEN].contains(&code)
}

/// Slack says these where a method is not for the kind of token that asked: the one of an
/// organization, or the one of a workspace in it. Other clients report that `conversations.list`,
/// `conversations.members` and `users.getPresence` refuse the first kind, and `client.userBoot`
/// and `users.channelSections.list` the second one. For all other methods it is not known.
const WRONG_KIND: [&str; 3] = [
    "enterprise_is_restricted",
    "team_is_restricted",
    "not_an_enterprise",
];

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Slack(code) => match words(code) {
                Some(words) => f.write_str(words),
                None => write!(f, "Slack refused: {}", code.replace('_', " ")),
            },
            Self::Network(cause) => write!(f, "No connection to Slack: {cause}"),
            Self::File(cause) => f.write_str(cause),
        }
    }
}

impl std::error::Error for Error {}

impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        let cause = if error.is_timeout() {
            "the request timed out".to_owned()
        } else {
            // The URL can hold a private file link.
            error.without_url().to_string()
        };
        Self::Network(cause)
    }
}

/// Slack's pages refuse a client that does not look like a browser, which blocks sign-in.
pub const USER_AGENT: &str = concat!(
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/146.0.0.0 Safari/537.36 Taut/",
    env!("CARGO_PKG_VERSION")
);

/// How long one file may take to upload.
const UPLOAD_LIMIT: Duration = Duration::from_secs(60 * 60);
/// A large file over a slow line takes long.
const FILE_LIMIT: Duration = Duration::from_secs(24 * 60 * 60);
/// How many bytes an upload sends between two reports.
const PART: usize = 128 << 10;
/// How long a download may stand still.
const STALL: Duration = Duration::from_secs(30);

/// The waits before a request goes out again that got lost on its way.
const AGAIN: [Duration; 2] = [Duration::from_millis(500), Duration::from_secs(2)];
/// Slack says these where it failed on its own.
const BROKEN: [&str; 4] = [
    "internal_error",
    "fatal_error",
    "service_unavailable",
    "request_timeout",
];
/// How often one call is retried after Slack rate-limits it.
const MAX_RETRIES: u32 = 4;
/// A call fails at once where Slack wants a longer pause than this.
const LONGEST_PAUSE: Duration = Duration::from_secs(60);
const MAX_REDIRECTS: u32 = 5;
/// The most that a plugin may fetch at once.
const MAX_FETCH: usize = 32 << 20;

#[derive(Clone)]
pub struct Client {
    http: Arc<Mutex<reqwest::Client>>,
    /// Counts the times that every connection was given up.
    renewed: tokio::sync::watch::Sender<u32>,
    /// Slack said that the user is signed out. Some methods say it for other reasons, too.
    doubted: Arc<tokio::sync::Notify>,
    /// Follows no redirects. For plugins.
    plain: reqwest::Client,
    session: Arc<Session>,
    pass: Arc<Mutex<Pass>>,
    /// Or why it is not here. A user who refused it once must not hear the question again for each
    /// request.
    key: Arc<tokio::sync::OnceCell<Result<Key, Error>>>,
    /// Slack changed the cookies or the binding of the session.
    pub(crate) changed: Arc<tokio::sync::Notify>,
    /// Where Slack answers lookups of people and channels, and until when that holds.
    edge: Arc<tokio::sync::Mutex<Option<(String, Instant)>>>,
    /// The socket names each file here when Slack has made it.
    pub(crate) created: tokio::sync::broadcast::Sender<Id>,
    /// Methods that need the token of the workspace, not the one of the organization.
    for_workspace: Arc<Mutex<FxHashSet<String>>>,
    pauses: Arc<Mutex<FxHashMap<String, Pause>>>,
}

/// What a request shows to be a part of the session. Slack can change it with an answer.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Pass {
    /// The value of the `d` cookie.
    pub cookie: String,
    pub cookies: Option<BTreeMap<String, String>>,
    pub key: Option<Kept>,
}

impl Pass {
    /// An HTTP client for the session. With a proof, each redirect needs a new one.
    fn http(&self) -> Result<reqwest::Client, Error> {
        let follows = match self.key {
            Some(_) => reqwest::redirect::Policy::none(),
            None => reqwest::redirect::Policy::default(),
        };
        Ok(http().redirect(follows).build()?)
    }

    fn header(&self) -> String {
        let more = self.cookies.iter().flatten();
        let more = more.map(|(name, value)| format!("; {name}={value}"));
        format!("d={}{}", self.cookie, more.collect::<String>())
    }

    /// Keeps the cookies out of the traces.
    fn hide(&self) {
        otel::secret(&self.cookie);
        for (_, value) in self.cookies.iter().flatten() {
            otel::secret(value);
        }
    }

    /// Takes over the cookies of an answer. Only those that the scripts of a page cannot read are
    /// for the session. The others count visits.
    pub fn learn(&mut self, head: &HeaderMap) {
        let Some(cookies) = &mut self.cookies else {
            return;
        };
        for text in head.get_all("Set-Cookie") {
            let Some((cookie, about)) = text.to_str().ok().and_then(|text| text.split_once(';'))
            else {
                continue;
            };
            let about = about.to_ascii_lowercase();
            let is = |word: &str| about.split(';').any(|part| part.trim() == word);
            let Some((name, value)) = cookie.trim().split_once('=') else {
                continue;
            };
            let gone = value.is_empty() || is("max-age=0");
            match name {
                // Slack says in its next answer that the session ended.
                "d" if gone => {}
                "d" => value.clone_into(&mut self.cookie),
                _ if !is("httponly") => {}
                _ if gone => {
                    cookies.remove(name);
                }
                _ => {
                    cookies.insert(name.to_owned(), value.to_owned());
                }
            }
        }
    }
}

/// When Slack takes the next request for a method that it limited. The calls that wait for it hold
/// this one after the other, so they do not come back all at once.
type Pause = Arc<tokio::sync::Mutex<Instant>>;

/// A file to upload.
pub struct NewFile {
    pub name: String,
    /// What a picture shows, for people who cannot see it.
    pub description: String,
    pub bytes: Vec<u8>,
    pub kind: Option<FileKind>,
}

/// What Slack must know about a file to show it well.
pub enum FileKind {
    /// Text, with Slack's name for its language.
    Snippet(String),
    /// A voice message.
    Audio,
    /// How the user says their name.
    Name,
    /// A video clip.
    Video,
}

impl Client {
    pub fn new(session: Session) -> Result<Self, Error> {
        Self::with_key(session, None)
    }

    /// Without the key of a bound session, the client reads it before its first request.
    fn with_key(mut session: Session, key: Option<Key>) -> Result<Self, Error> {
        session.base_url = session.base_url.trim_end_matches('/').to_owned();
        let pass = Pass {
            cookie: session.cookie.clone(),
            cookies: session.cookies.clone(),
            key: session.key.clone(),
        };
        pass.hide();
        otel::secret(&session.token);
        if let Some(workspace) = &session.workspace {
            otel::secret(&workspace.token);
        }
        Ok(Self {
            http: Arc::new(Mutex::new(pass.http()?)),
            renewed: tokio::sync::watch::channel(0).0,
            doubted: Arc::default(),
            plain: http().redirect(reqwest::redirect::Policy::none()).build()?,
            session: Arc::new(session),
            pass: Arc::new(Mutex::new(pass)),
            key: Arc::new(tokio::sync::OnceCell::new_with(key.map(Ok))),
            changed: Arc::default(),
            edge: Arc::default(),
            created: tokio::sync::broadcast::channel(256).0,
            for_workspace: Arc::default(),
            pauses: Arc::default(),
        })
    }

    fn http(&self) -> reqwest::Client {
        let http = self.http.lock().unwrap_or_else(PoisonError::into_inner);
        http.clone()
    }

    /// Gives up every connection. After a sleep or in another network they are dead, and nothing
    /// says so: a request on one of them would wait for a minute. Questions that wait for an
    /// answer go out again.
    pub(crate) fn renew(&self) {
        if let Ok(new) = self.pass().http() {
            *self.http.lock().unwrap_or_else(PoisonError::into_inner) = new;
            self.renewed.send_modify(|times| *times += 1);
        }
    }

    /// Waits until Slack ends the session, and says why.
    pub(crate) async fn session_ended(&self) -> Error {
        loop {
            self.doubted.notified().await;
            match self.call("auth.test", &[]).await {
                Err(error) if error.is_signed_out() => return error,
                Err(Error::Network(_)) => self.doubted.notify_one(),
                _ => {}
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    fn pass(&self) -> Pass {
        let pass = self.pass.lock().unwrap_or_else(PoisonError::into_inner);
        pass.clone()
    }

    /// The session with what Slack changed since the start.
    pub(crate) fn current(&self) -> Session {
        let Pass {
            cookie,
            cookies,
            key,
        } = self.pass();
        Session {
            cookie,
            cookies,
            key,
            ..(*self.session).clone()
        }
    }

    /// Makes a request a part of the session, with the cookies and a proof where it needs one. A
    /// proof is for one request, so one that goes out again needs this again.
    pub(crate) async fn stamp(
        &self,
        method: &str,
        url: &reqwest::Url,
        cookies: bool,
        head: &mut HeaderMap,
    ) -> Result<(), Error> {
        let bad = |_| Error::Slack("cannot_be_sent".into());
        let pass = self.pass();
        if let Some(kept) = &pass.key {
            let load = async || {
                let (key, moved) = Key::load(kept.clone()).await?;
                if moved.is_some() {
                    let mut pass = self.pass.lock().unwrap_or_else(PoisonError::into_inner);
                    pass.key = moved;
                    self.changed.notify_one();
                }
                Ok(key)
            };
            let key = self.key.get_or_init(load).await;
            let proof = key
                .as_ref()
                .map_err(Clone::clone)?
                .prove(method, url, false)?;
            head.insert(proof::HEADER, HeaderValue::from_str(&proof).map_err(bad)?);
        }
        if cookies {
            let cookies = HeaderValue::from_str(&pass.header()).map_err(bad)?;
            head.insert("Cookie", cookies);
        }
        Ok(())
    }

    /// Follows what an answer says about the session.
    pub(crate) fn learn(&self, head: &HeaderMap) {
        let unbound = head
            .get(proof::UNBIND)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.trim().eq_ignore_ascii_case("true"));
        let mut pass = self.pass.lock().unwrap_or_else(PoisonError::into_inner);
        let before = pass.clone();
        pass.learn(head);
        if unbound {
            pass.key = None;
        }
        if *pass != before {
            pass.hide();
            self.changed.notify_one();
        }
    }

    /// Sends a request of the session. Every one must go through here, because Slack ends a bound
    /// session at the first request without a proof. On a failure it says whether Slack can have
    /// got the request.
    async fn send(
        &self,
        request: reqwest::RequestBuilder,
        cookies: bool,
    ) -> Result<reqwest::Response, (bool, Error)> {
        let (http, request) = request.build_split();
        let mut request = request.map_err(|error| (false, error.into()))?;
        let mut hops = 0;
        loop {
            let (url, method) = (request.url().clone(), request.method().clone());
            let own = self.owns(&url);
            if own {
                let head = request.headers_mut();
                let stamped = self.stamp(method.as_str(), &url, cookies, head).await;
                stamped.map_err(|error| (false, error))?;
            }
            let copy = request.try_clone();
            let response = http.execute(request).await;
            let response = response.map_err(|error| (!error.is_connect(), error.into()))?;
            if own {
                self.learn(response.headers());
            }
            // Only for a bound session. For others the HTTP client does it, but it would send the
            // same proof to the next address.
            let next = next_hop(&url, &response).filter(|_| hops < MAX_REDIRECTS);
            let (Some(next), Some(mut again)) = (next, copy) else {
                return Ok(response);
            };
            if response.status().as_u16() < 307 && method != Method::HEAD {
                *again.method_mut() = Method::GET;
                *again.body_mut() = None;
                again.headers_mut().remove("Content-Type");
                again.headers_mut().remove("Content-Length");
            }
            let head = again.headers_mut();
            head.remove("Cookie");
            head.remove(proof::HEADER);
            if next.origin() != url.origin() {
                head.remove("Authorization");
            }
            *again.url_mut() = next;
            request = again;
            hops += 1;
        }
    }

    /// Calls a method and returns its response once Slack says `ok`.
    pub async fn call(&self, method: &str, params: &[(&str, &str)]) -> Result<Value, Error> {
        self.call_as(method, params, false).await
    }

    async fn call_as(
        &self,
        method: &str,
        params: &[(&str, &str)],
        plugin: bool,
    ) -> Result<Value, Error> {
        let known = || {
            self.for_workspace
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        let workspace = known().contains(method);
        let first = self.post(method, params, workspace, plugin).await;
        let wrong_kind = |result: &Result<Value, Error>| matches!(result, Err(Error::Slack(code)) if WRONG_KIND.contains(&code.as_str()));
        if self.session.workspace.is_none() || !wrong_kind(&first) {
            return first;
        }
        let second = self.post(method, params, !workspace, plugin).await;
        if wrong_kind(&second) {
            return first;
        }
        if workspace {
            known().remove(method);
        } else {
            known().insert(method.to_owned());
        }
        second
    }

    async fn post(
        &self,
        method: &str,
        params: &[(&str, &str)],
        workspace: bool,
        plugin: bool,
    ) -> Result<Value, Error> {
        guard::check(method, params.iter().copied())?;
        let (token, route) = self.session.place(workspace);
        let mut url = parse_url(&format!("{}/api/{method}", self.session.base_url))?;
        if let Some(route) = route {
            url.query_pairs_mut().append_pair("slack_route", &route);
        }
        let mut form = Vec::with_capacity(params.len() + 1);
        form.push(("token", token));
        form.extend_from_slice(params);
        let request = || self.http().post(url.clone()).form(&form);
        let mut span = otel::span(method.to_owned());
        span.set("parameters", Pairs(params));
        self.ask(method, plugin, span, request).await
    }

    /// Sends a request and reads its answer. It waits where Slack asks for a pause.
    async fn ask(
        &self,
        method: &str,
        plugin: bool,
        mut span: Span,
        request: impl Fn() -> reqwest::RequestBuilder,
    ) -> Result<Value, Error> {
        let pauses = || self.pauses.lock().unwrap_or_else(PoisonError::into_inner);
        let mut turn = None;
        let mut again = AGAIN.into_iter();
        for attempt in 0..=MAX_RETRIES {
            if turn.is_none() {
                let pause = pauses().get(method).cloned();
                if let Some(pause) = pause {
                    turn = Some(pause.lock_owned().await);
                }
            }
            if let Some(until) = &turn {
                let left = until.saturating_duration_since(Instant::now());
                if left > LONGEST_PAUSE {
                    span.fail(LIMITED);
                    return Err(Error::Slack(LIMITED.into()));
                }
                if !left.is_zero() {
                    span.set("waited_ms", left.as_millis() as u64);
                }
                tokio::time::sleep(left).await;
            }
            let mut renewed = self.renewed.subscribe();
            let start = Instant::now();
            let fails = |code| trace::request(named(method, plugin), None, Some(code), start, 0);
            let sent = async {
                match self.send(request(), true).await {
                    Ok(response) => {
                        let wait = retry_after(&response);
                        let answer = answer(method, plugin, start, response, &mut span);
                        (true, wait, answer.await)
                    }
                    Err((reached, error)) => {
                        fails(if reached {
                            "no_answer"
                        } else {
                            "no_connection"
                        });
                        (reached, None, Err(error))
                    }
                }
            };
            let (reached, wait, result) = tokio::select! {
                end = sent => end,
                _ = renewed.changed() => {
                    fails("connection_lost");
                    (true, None, Err(Error::Network("the connection was lost".into())))
                }
            };
            span.set("attempt", attempt + 1);
            if let Err(error) = &result {
                span.fail(error);
            }
            let lost = match &result {
                Err(Error::Network(_)) => true,
                Err(Error::Slack(code)) => BROKEN.contains(&code.as_str()),
                _ => false,
            };
            // What Slack never got can go out again, and it is safe to ask the same twice.
            if lost
                && (!reached || only_asks(method))
                && let Some(wait) = again.next()
            {
                tokio::time::sleep(wait).await;
                continue;
            }
            if !matches!(&result, Err(Error::Slack(code)) if code == LIMITED) {
                pauses().remove(method);
                if !plugin && result.as_ref().is_err_and(Error::is_signed_out) {
                    self.doubted.notify_one();
                }
                return result;
            }
            let until = Instant::now() + wait.unwrap_or(Duration::from_secs(1 << attempt));
            match &mut turn {
                Some(turn) => **turn = until,
                None => {
                    // Another call may have found the same limit first.
                    let pause = pauses()
                        .entry(method.to_owned())
                        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(until)))
                        .clone();
                    let mut mine = pause.lock_owned().await;
                    *mine = until.max(*mine);
                    turn = Some(mine);
                }
            }
        }
        Err(Error::Slack(LIMITED.into()))
    }

    /// Calls a method that takes a file in its form, such as a profile photo.
    pub async fn call_with_file(
        &self,
        method: &str,
        params: &[(String, String)],
        field: String,
        name: String,
        bytes: Vec<u8>,
    ) -> Result<Value, Error> {
        let named = params.iter().map(|(name, value)| (&**name, &**value));
        guard::check(method, named)?;
        let request = || {
            let part = Part::bytes(bytes.clone()).file_name(name.clone());
            let mut form = Form::new()
                .text("token", self.session.token.clone())
                .part(field.clone(), part);
            for (key, value) in params {
                form = form.text(key.clone(), value.clone());
            }
            self.http()
                .post(format!("{}/api/{method}", self.session.base_url))
                .timeout(UPLOAD_LIMIT)
                .multipart(form)
        };
        let mut span = otel::span(method.to_owned());
        span.set("parameters", Pairs(params)).set("file", &name);
        self.ask(method, false, span, request).await
    }

    /// Searches the workspace's people or channels, as Slack's own client does. `what` is `users`
    /// or `channels`.
    pub async fn find(&self, what: &str, query: &str) -> Result<Value, Error> {
        let mut args = serde_json::json!({"query": query, "count": 30, "fuzz": 1});
        let more: &[&str] = match what {
            "users" => &[
                "include_profile_only_users",
                "enable_workspace_ranking",
                "search_email",
            ],
            _ => &["check_membership", "include_record_channels"],
        };
        for name in more {
            args[name] = true.into();
        }
        if what == "channels" && self.for_organization() {
            // Channels of its other workspaces, too.
            args["filter"] = "xws".into();
        }
        self.edge(&format!("{what}/search"), args).await
    }

    /// Looks people or channels up in the service that Slack's own client uses, such as
    /// `users/info`. It takes many IDs in one call, which the Web API does not.
    pub async fn edge(&self, what: &str, args: Value) -> Result<Value, Error> {
        self.edge_as(what, args, false).await
    }

    fn for_organization(&self) -> bool {
        self.session.enterprise.is_some() && self.session.enterprise == self.session.team
    }

    async fn edge_as(&self, what: &str, mut args: Value, plugin: bool) -> Result<Value, Error> {
        guard::check(what, std::iter::empty())?;
        let base = {
            // One caller asks for the address and the others wait for it.
            let mut edge = self.edge.lock().await;
            match &*edge {
                Some((base, until)) if Instant::now() < *until => base.clone(),
                _ => {
                    let answer = self.call("api.getFlannelHttpUrl", &[]).await?;
                    let base = answer["url"].as_str().unwrap_or_default().to_owned();
                    let life = Duration::from_secs(answer["ttl_seconds"].as_u64().unwrap_or(3600));
                    *edge = Some((base.clone(), Instant::now() + life));
                    base
                }
            }
        };
        let url = reqwest::Url::parse(&format!("{base}/{what}"))
            .map_err(|error| Error::Network(error.to_string()))?;
        if !self.owns(&url) {
            return Err(Error::Network("Slack gave an address outside Slack".into()));
        }
        let mut span = otel::span(what.to_owned());
        span.set("parameters", &args);
        args["token"] = self.session.token.as_str().into();
        if self.for_organization() {
            // Slack's client names the token of an organization in both places.
            args["enterprise_token"] = self.session.token.as_str().into();
        }
        let body = args.to_string();
        let request = || {
            self.http()
                .post(url.clone())
                .header("Content-Type", "text/plain;charset=UTF-8")
                .body(body.clone())
        };
        self.ask(what, plugin, span, request).await
    }

    /// Calls a method for a plugin or a view, or looks up what `edge` knows if the name has a slash.
    /// What comes back never holds a credential.
    pub async fn call_for_plugin(
        &self,
        method: &str,
        params: &[(&str, &str)],
        plugin: bool,
    ) -> Result<Value, Error> {
        // A lookup has no dots, which could leave its folder.
        let lookup = method.contains('/');
        let plain =
            |c: char| c.is_ascii_alphanumeric() || c == '_' || c == if lookup { '/' } else { '.' };
        // These open sessions or hand out tokens.
        let closed = [
            "auth.",
            "rtm.",
            "apps.connections.",
            "oauth.",
            "openid.",
            "signin.",
        ];
        if method.is_empty()
            || !method.chars().all(plain)
            || closed.iter().any(|prefix| method.starts_with(prefix))
            || params.iter().any(|(key, _)| *key == "token")
        {
            return Err(Error::Slack("not_allowed_for_plugins".into()));
        }
        let mut result = if lookup {
            let args = params.iter().map(|(key, value)| {
                let value = serde_json::from_str(value).unwrap_or_else(|_| (*value).into());
                ((*key).to_owned(), value)
            });
            self.edge_as(method, Value::Object(args.collect()), plugin)
                .await
        } else {
            self.call_as(method, params, plugin).await
        };
        match &mut result {
            Ok(value) => self.redact(value),
            Err(Error::Slack(text) | Error::Network(text) | Error::File(text)) => {
                self.redact_text(text)
            }
        }
        result
    }

    fn redact(&self, value: &mut Value) {
        match value {
            Value::String(text) => self.redact_text(text),
            Value::Array(items) => items.iter_mut().for_each(|item| self.redact(item)),
            Value::Object(fields) => fields.values_mut().for_each(|item| self.redact(item)),
            _ => {}
        }
    }

    fn redact_text(&self, text: &mut String) {
        let session = &self.session;
        let secret = |part: &str| !part.is_empty() && text.contains(part);
        // Slack's own kinds of token, wherever an answer got one from.
        let kinds = ["xoxc-", "xoxd-", "xoxe-", "xoxe.", "xoxs-"];
        let workspace = session.workspace.as_ref();
        if secret(&session.token)
            || workspace.is_some_and(|one| secret(&one.token))
            || secret(&self.pass().cookie)
            || self
                .pass()
                .cookies
                .iter()
                .flatten()
                .any(|(_, value)| secret(value))
            || kinds.into_iter().any(secret)
        {
            *text = "[hidden by Taut Native]".to_owned();
        }
    }

    /// Whether a URL belongs to Slack, so that credentials may go with the request.
    /// Whether this talks to a test server on this computer.
    pub(crate) fn is_local(&self) -> bool {
        self.session.base_url.starts_with("http://")
    }

    fn owns(&self, url: &reqwest::Url) -> bool {
        let base = reqwest::Url::parse(&self.session.base_url).ok();
        let same_origin = base.is_some_and(|base| base.origin() == url.origin());
        let slack = url.scheme() == "https" && url.host_str().is_some_and(is_slack);
        same_origin || slack
    }

    fn file_url(&self, url: &str) -> Result<reqwest::Url, Error> {
        if url.starts_with('/') {
            return parse_url(&format!("{}{url}", self.session.base_url));
        }
        if let Some(name) = url.strip_prefix(AVATARS).filter(|_| self.is_local()) {
            // A test server has the pictures itself. The name is `{team}-{person}-{hash}-{size}`.
            let person = name.split('-').nth(1).unwrap_or_default();
            let base = &self.session.base_url;
            return parse_url(&format!("{base}/public/avatar/{person}.png"));
        }
        parse_url(url)
    }

    /// Starts a download from a byte on, with credentials only where the address is Slack's.
    async fn get(&self, url: &reqwest::Url, from: u64) -> Result<reqwest::Response, Error> {
        let mut request = self.http().get(url.clone()).timeout(FILE_LIMIT);
        if from > 0 {
            request = request.header("Range", format!("bytes={from}-"));
        }
        if self.owns(url) {
            request = request.bearer_auth(&self.session.token);
        }
        let start = Instant::now();
        let mut span = otel::span("file");
        span.set("url", url.as_str()).set("from", from);
        let sent = async { self.send(request, true).await.map_err(|(_, error)| error) };
        let response = still(sent).await.inspect_err(|error| {
            span.fail(error);
            trace::request("file", None, Some("no_answer"), start, 0);
        })?;
        let status = response.status();
        span.set("status", status.as_u16());
        span.set("bytes", response.content_length());
        let kind = response.headers().get("Content-Type");
        span.set("type", kind.and_then(|kind| kind.to_str().ok()));
        if !status.is_success() {
            span.fail(format!("HTTP {status}"));
        }
        // The time until the first bytes, with the size that the server tells.
        let size = response.content_length().unwrap_or(0);
        trace::request("file", Some(status.as_u16()), None, start, size);
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let wait = retry_after(&response).unwrap_or_default();
            tokio::time::sleep(wait.min(LONGEST_PAUSE)).await;
            return Err(Error::Network("Slack asks for a pause".into()));
        }
        if status.is_client_error() {
            return Err(Error::Slack(format!("http_{}", status.as_u16())));
        }
        Ok(response.error_for_status()?)
    }

    /// Starts the download of a file of any size at one of its bytes. A server that only knows
    /// whole files answers with another status than 206, and starts at the first byte.
    pub async fn open_file(&self, url: &str, from: u64) -> Result<reqwest::Response, Error> {
        self.get(&self.file_url(url)?, from).await
    }

    /// Downloads a picture, up to `limit` bytes. It goes on where the connection broke.
    pub async fn download(&self, url: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let url = self.file_url(url)?;
        let mut out = Vec::new();
        let mut again = AGAIN.into_iter();
        loop {
            let before = out.len();
            let end = self.read_on(&url, &mut out, limit).await;
            if out.len() > before {
                again = AGAIN.into_iter();
            }
            match (end, again.next()) {
                (Err(Error::Network(_)), Some(wait)) => tokio::time::sleep(wait).await,
                (end, _) => return end.map(|()| out),
            }
        }
    }

    async fn read_on(
        &self,
        url: &reqwest::Url,
        out: &mut Vec<u8>,
        limit: usize,
    ) -> Result<(), Error> {
        let mut response = self.get(url, out.len() as u64).await?;
        if response.status() != reqwest::StatusCode::PARTIAL_CONTENT {
            out.clear();
        }
        while let Some(chunk) = still(response.chunk()).await? {
            if out.len() + chunk.len() > limit {
                return Err(Error::File("The file is too large".into()));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(())
    }

    /// Uploads files, which only the user sees until something shares them. `report` hears the part
    /// that is sent, from 0 to 1, on a network thread.
    pub async fn upload(
        &self,
        files: Vec<NewFile>,
        report: impl Fn(f32) + Send + Sync + 'static,
    ) -> Result<Vec<Id>, Error> {
        let total = files.iter().map(|file| file.bytes.len()).sum::<usize>();
        let report = Arc::new(report);
        let mut before = 0;
        let mut done = Vec::with_capacity(files.len());
        for NewFile {
            name,
            description,
            bytes,
            kind,
        } in files
        {
            let length = bytes.len().to_string();
            let mut params = vec![("filename", name.as_str()), ("length", &length)];
            let mut file = serde_json::json!({"title": name});
            let kind = kind.as_ref().map(|kind| match kind {
                FileKind::Snippet(language) => ("snippet_type", language.as_str()),
                FileKind::Audio => ("subtype", "slack_audio"),
                FileKind::Name => ("subtype", "slack_name_pronunciation"),
                FileKind::Video => ("subtype", "slack_video"),
            });
            if let Some(("subtype", subtype)) = kind {
                file["subtype"] = subtype.into();
            }
            params.extend(kind);
            if !description.is_empty() {
                params.push(("alt_txt", &description));
            }
            let slot = self.call("files.getUploadURL", &params).await?;
            let url = slot["upload_url"].as_str().unwrap_or_default();
            let size = bytes.len();
            let bytes = Arc::new(bytes);
            let mut again = AGAIN.into_iter();
            let mut span = otel::span("upload");
            span.set("name", &name).set("bytes", size);
            // Nobody sees the file before the last step, so all of it can go out again.
            loop {
                let (report, bytes) = (report.clone(), bytes.clone());
                // The connection takes a part when it has sent the one before.
                let parts = (0..size).step_by(PART).map(move |at| {
                    report((before + at) as f32 / total.max(1) as f32);
                    Ok::<_, std::io::Error>(bytes[at..size.min(at + PART)].to_vec())
                });
                let body = reqwest::Body::wrap_stream(futures_util::stream::iter(parts));
                let part = Part::stream_with_length(body, size as u64).file_name(name.clone());
                let sent = self
                    .http()
                    .post(url)
                    .timeout(UPLOAD_LIMIT)
                    .multipart(Form::new().part("file", part));
                let end = self.send(sent, false).await.map_err(|(_, error)| error);
                let status = end.as_ref().map_or(StatusCode::OK, |got| got.status());
                match &end {
                    Ok(_) => span.set("status", status.as_u16()),
                    Err(error) => span.fail(error),
                };
                match (end, again.next()) {
                    (Ok(_), _) if status.is_success() => break,
                    (_, Some(wait)) if !status.is_client_error() => tokio::time::sleep(wait).await,
                    (Ok(got), _) => got.error_for_status().map(|_| ())?,
                    (Err(error), _) => return Err(error),
                }
            }
            before += size;
            file["id"] = slot["file"].clone();
            done.push(file);
        }
        let files = Value::Array(done).to_string();
        let params = [("files", files.as_str())];
        let answer = self.call("files.completeUpload", &params).await?;
        let files = answer["files"].as_array().into_iter().flatten();
        let ids = files.filter_map(|file| file["id"].as_str());
        Ok(ids.map(Id::new).collect())
    }

    /// A request a plugin makes to a host other than Slack. Never carries Slack credentials.
    pub async fn fetch(&self, request: Fetch) -> Result<Fetched, Error> {
        let mut span = otel::span("fetch");
        span.set("method", &request.method).set("url", &request.url);
        span.set("body", &request.body);
        let end = otel::within(span.context(), self.fetch_plain(request)).await;
        match &end {
            Ok(got) => span.set("status", got.status).debug("answer", &got.body),
            Err(error) => span.fail(error),
        };
        end
    }

    async fn fetch_plain(&self, request: Fetch) -> Result<Fetched, Error> {
        let method = request
            .method
            .parse::<reqwest::Method>()
            .map_err(|_| Error::Network("unknown HTTP method".into()))?;
        let mut url = parse_url(&request.url)?;
        for hop in 0..=MAX_REDIRECTS {
            // A declared host must not pass the request on to one that is not.
            let known = url
                .host_str()
                .is_some_and(|host| request.hosts.iter().any(|ok| ok.eq_ignore_ascii_case(host)));
            if !known {
                return Err(Error::Network(format!("{url} is not a declared host")));
            }
            let mut builder = self.plain.request(method.clone(), url.clone());
            for (name, value) in &request.headers {
                builder = builder.header(name, value);
            }
            if let Some(body) = &request.body {
                builder = builder.body(body.clone());
            }
            let mut response = builder.send().await?;
            let status = response.status().as_u16();
            let next = response
                .headers()
                .get("Location")
                .filter(|_| response.status().is_redirection())
                .and_then(|next| next.to_str().ok());
            if let Some(next) = next
                && matches!(method.as_str(), "GET" | "HEAD")
                && hop < MAX_REDIRECTS
            {
                url = url
                    .join(next)
                    .map_err(|error| Error::Network(error.to_string()))?;
                continue;
            }
            let mut body = Vec::new();
            while let Some(chunk) = response.chunk().await? {
                if body.len() + chunk.len() > MAX_FETCH {
                    return Err(Error::Network("the answer is too large".into()));
                }
                body.extend_from_slice(&chunk);
            }
            let body = String::from_utf8_lossy(&body).into_owned();
            return Ok(Fetched { status, body });
        }
        Err(Error::Network("too many redirects".into()))
    }
}

/// Ends a download that stands still.
async fn still<T, E: Into<Error>>(work: impl Future<Output = Result<T, E>>) -> Result<T, Error> {
    match tokio::time::timeout(STALL, work).await {
        Ok(end) => end.map_err(Into::into),
        Err(_) => Err(Error::Network("the download stands still".into())),
    }
}

/// Whether a method only reads, by the words that Slack uses in its names.
pub(crate) fn only_asks(method: &str) -> bool {
    let last = method.rsplit(['.', '/']).next().unwrap_or_default();
    let words = [
        "get",
        "list",
        "info",
        "history",
        "replies",
        "search",
        "counts",
        "init",
        "channels",
        "dms",
        "members",
        "test",
        "genericInfo",
        "feed",
        "featured",
        "appCommands",
        "membership",
    ];
    let is_word = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_lowercase());
    method.starts_with("search.")
        || words
            .iter()
            .any(|word| last.strip_prefix(word).is_some_and(is_word))
}

/// Where a redirect leads.
fn next_hop(from: &reqwest::Url, response: &reqwest::Response) -> Option<reqwest::Url> {
    let followed = matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308);
    let to = response.headers().get("Location").filter(|_| followed)?;
    let to = from.join(to.to_str().ok()?).ok()?;
    matches!(to.scheme(), "http" | "https").then_some(to)
}

fn parse_url(url: &str) -> Result<reqwest::Url, Error> {
    reqwest::Url::parse(url).map_err(|error| Error::Network(error.to_string()))
}

#[derive(Clone, Debug)]
pub struct Fetch {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// The only hosts it may reach, also after a redirect.
    pub hosts: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Fetched {
    pub status: u16,
    pub body: String,
}

pub(crate) fn http() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .pool_idle_timeout(Duration::from_secs(90))
}

/// The origin of a workspace that the user named: `example`, `example.slack.com` or a whole
/// address. Only Slack and this computer may get the user's credentials.
pub(crate) fn origin(workspace: &str) -> Result<String, Error> {
    let workspace = workspace.trim().trim_end_matches('/');
    let address = if workspace.contains("://") {
        workspace.to_owned()
    } else if workspace.contains('.') {
        format!("https://{workspace}")
    } else {
        format!("https://{workspace}.slack.com")
    };
    let url = reqwest::Url::parse(&address).ok();
    let allowed = url.filter(|url| {
        let host = url.host_str().unwrap_or_default();
        let local = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
        local || (url.scheme() == "https" && is_slack(host))
    });
    allowed
        .map(|url| url.origin().ascii_serialization())
        .ok_or_else(|| Error::Slack(NOT_SLACK.into()))
}

pub(crate) fn is_slack(host: &str) -> bool {
    let name = host.strip_suffix(".slack.com");
    host == "slack.com" || name.is_some_and(|name| !name.is_empty())
}

/// The `d` cookie as Slack expects it. People copy it with its name, and browsers show it decoded.
fn encode_cookie(cookie: &str) -> String {
    let cookie = cookie.trim().trim_start_matches("d=").trim_end_matches(';');
    if cookie.contains('%') {
        return cookie.to_owned();
    }
    cookie
        .replace('+', "%2B")
        .replace('/', "%2F")
        .replace('=', "%3D")
}

/// Checks a token and its cookie, and finds the workspace they belong to. Without a workspace,
/// Slack says which one it is.
pub async fn sign_in_with_token(
    workspace: &str,
    token: &str,
    cookie: &str,
) -> Result<Session, Error> {
    let known = !workspace.trim().is_empty();
    let base_url = origin(if known { workspace } else { "slack.com" })?;
    let mut session = Session {
        base_url,
        token: token.trim().to_owned(),
        cookie: encode_cookie(cookie),
        ..Session::default()
    };
    let found = Client::new(session.clone())?.call("auth.test", &[]).await?;
    if !known {
        session.base_url = origin(found["url"].as_str().unwrap_or_default())?;
    }
    let id = |key: &str| found[key].as_str().map(str::to_owned);
    session.enterprise = id("enterprise_id");
    session.team = id("team_id");
    session.user = id("user_id");
    Ok(session)
}

/// Gets a session token from a workspace's address and the `d` cookie, the way Slack's own page
/// receives it.
///
/// Seen on Slack without a cookie: a name that no workspace has gives HTTP 404, both paths send
/// the visitor on to the page for signing in, and a workspace of an organization sends them to the
/// address of the organization first. What the pages hold for a user who is signed in is from
/// other clients and from the code of Slack's client.
pub async fn sign_in(workspace: &str, cookie: &str) -> Result<Session, Error> {
    let pass = Pass {
        cookie: encode_cookie(cookie),
        ..Pass::default()
    };
    open(workspace, pass, None).await
}

pub(crate) async fn open(workspace: &str, pass: Pass, key: Option<Key>) -> Result<Session, Error> {
    let base_url = origin(workspace)?;
    let session = Session {
        base_url: base_url.clone(),
        cookie: pass.cookie,
        cookies: pass.cookies,
        key: pass.key,
        ..Session::default()
    };
    let client = Client::with_key(session, key)?;
    let mut result = Err(Error::Slack(NO_TOKEN.into()));
    // The first page is the one that hands the session on to a desktop client.
    for path in ["/ssb/redirect", "/"] {
        result = read_page(&client, path).await;
        if !matches!(&result, Err(Error::Slack(code)) if code == NO_TOKEN) {
            break;
        }
    }
    if let Err(Error::Slack(code)) = &result {
        report::note("sign_in", code);
    }
    result
}

async fn read_page(client: &Client, path: &str) -> Result<Session, Error> {
    let base_url = &client.session.base_url;
    // Slack sends the members of an organization on to its own address. The HTTP client drops the
    // cookie when the host changes, so this follows the redirects itself.
    let http = http().redirect(reqwest::redirect::Policy::none()).build()?;
    let mut url = parse_url(&format!("{base_url}{path}"))?;
    let first = url.origin();
    let mut home = first.clone();
    let mut hops = 0;
    let (status, page) = loop {
        let slack = url.scheme() == "https" && url.host_str().is_some_and(is_slack);
        if !slack && url.origin() != first {
            // The page of the company that says who its people are. It must not get the cookie.
            return Err(Error::Slack(NEEDS_SSO.into()));
        }
        // This host has Slack's web client for all workspaces, but it is none.
        if url.host_str() != Some("app.slack.com") {
            home = url.origin();
        }
        let mut request = http.get(url.clone()).build()?;
        client
            .stamp("GET", &url, true, request.headers_mut())
            .await?;
        let response = http.execute(request).await?;
        client.learn(response.headers());
        if client.session.cookies.is_some() && magic::binds_elsewhere(response.headers()) {
            return Err(Error::Slack(magic::OTHER_BINDING.into()));
        }
        let next = response
            .headers()
            .get("Location")
            .and_then(|to| to.to_str().ok());
        match next.filter(|_| response.status().is_redirection() && hops < 8) {
            Some(next) => {
                url = url
                    .join(next)
                    .map_err(|error| Error::Network(error.to_string()))?;
            }
            None => break (response.status(), response.text().await?),
        }
        hops += 1;
    };
    let value = |key: &str| {
        let (_, rest) = page.split_once(&format!("\"{key}\":\""))?;
        let value = rest.split_once('"')?.0;
        (!value.is_empty()).then(|| value.to_owned())
    };
    let enterprise = value("enterprise_id").filter(|id| id.starts_with('E'));
    let (own, whole) = (value("api_token"), value("enterprise_api_token"));
    let team = value("team_id");
    let (token, team, workspace) = match (own, whole) {
        // Slack's client works with the token of the organization where there is one.
        (own, Some(whole)) => {
            let workspace = own
                .zip(team)
                .map(|(token, id)| WorkspaceToken { id, token });
            (whole, enterprise.clone(), workspace)
        }
        (Some(own), None) => (own, team, None),
        (None, None) => return Err(refused(status, &page)),
    };
    Ok(Session {
        base_url: home.ascii_serialization(),
        token,
        user: value("user_id"),
        enterprise,
        team,
        workspace,
        ..client.current()
    })
}

/// Why a page of a workspace holds no token.
fn refused(status: reqwest::StatusCode, page: &str) -> Error {
    // The page for signing in has its data as JSON in an attribute.
    let page = page.replace("&quot;", "\"");
    let has = |text: &str| page.contains(text);
    let code = if status == reqwest::StatusCode::NOT_FOUND {
        NO_WORKSPACE
    } else if status == reqwest::StatusCode::TOO_MANY_REQUESTS
        || has("\"isSigninRateLimited\":true")
    {
        LIMITED
    } else if !status.is_success() {
        return Error::Network(format!("the workspace answered with HTTP {status}"));
    } else if has("\"loggedInTeams\":[{") {
        // A guess from the name of the field: no page of a user who is signed in was seen.
        OTHER_WORKSPACE
    } else if has("\"isSSORequired\":true") {
        NEEDS_SSO
    } else if has("\"isSigninRateLimited\":") {
        COOKIE_REFUSED
    } else {
        NO_TOKEN
    };
    Error::Slack(code.into())
}

/// How long Slack asks to wait.
fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let value = response.headers().get("Retry-After")?;
    let seconds: u64 = value.to_str().ok()?.parse().ok()?;
    Some(Duration::from_secs(seconds.max(1)))
}

/// Parameters as the fields of one object.
struct Pairs<'a, K, V>(&'a [(K, V)]);

impl<K: serde::Serialize, V: serde::Serialize> serde::Serialize for Pairs<'_, K, V> {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.collect_map(self.0.iter().map(|(key, value)| (key, value)))
    }
}

/// The name of a method for a report. A plugin can ask for one with any name, such as a word of a
/// message.
fn named(method: &str, plugin: bool) -> &str {
    if plugin { "plugin" } else { method }
}

/// Reads what a method answered.
async fn answer(
    method: &str,
    plugin: bool,
    start: Instant,
    response: reqwest::Response,
    span: &mut Span,
) -> Result<Value, Error> {
    let status = response.status();
    span.set("status", status.as_u16());
    span.set("answered_ms", start.elapsed().as_millis() as u64);
    let body = response.bytes().await?;
    let value: Value = serde_json::from_slice(&body).unwrap_or_default();
    span.set("bytes", body.len());
    span.json("answer", &body, !value.is_null());
    let what = named(method, plugin);
    let (code, size) = (value["error"].as_str(), body.len() as u64);
    trace::request(what, Some(status.as_u16()), code, start, size);
    // An app says which fields of its window are wrong, and a workflow what it needs first. The
    // caller needs all of that, not only the code.
    let explained = value["errors"].is_object() || value["pre_trip_info"].is_object();
    if value["ok"] == true || explained {
        return Ok(value);
    }
    let code = match value["error"].as_str() {
        _ if status == reqwest::StatusCode::TOO_MANY_REQUESTS => LIMITED,
        Some("rate_limited") => LIMITED,
        Some(code) => code,
        None => "",
    };
    if code.is_empty() {
        report::note(what, &format!("http_{}", status.as_u16()));
        return Err(Error::Network(format!(
            "{method} answered with HTTP {status}"
        )));
    }
    report::note(what, code);
    Err(Error::Slack(code.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_only_go_to_slack() {
        let client = Client::new(Session {
            base_url: "http://127.0.0.1:4000/".into(),
            ..Session::default()
        })
        .unwrap();
        let owns = |url: &str| client.owns(&reqwest::Url::parse(url).unwrap());
        assert!(owns("http://127.0.0.1:4000/files/a.png"));
        assert!(owns("https://files.slack.com/files-pri/T1-F1/a.png"));
        assert!(!owns("http://files.slack.com/files-pri/T1-F1/a.png"));
        assert!(!owns("https://slack.com.evil.example/a.png"));
        assert!(!owns("https://evilslack.com/a.png"));
        assert!(!owns("http://127.0.0.1:4001/a.png"));
    }

    #[test]
    fn people_can_name_a_workspace_in_several_ways() {
        for name in [
            "acme",
            " acme.slack.com/ ",
            "https://acme.slack.com/messages/C1",
        ] {
            assert_eq!(origin(name).unwrap(), "https://acme.slack.com");
        }
        assert_eq!(
            origin("http://127.0.0.1:4040").unwrap(),
            "http://127.0.0.1:4040"
        );
        for bad in [
            "",
            "acme.example",
            "http://acme.slack.com",
            "https://acme.slack.com.evil.example",
        ] {
            assert!(origin(bad).is_err(), "{bad} must not get the cookie");
        }
        assert_eq!(encode_cookie("d=xoxd-a/b+c=="), "xoxd-a%2Fb%2Bc%3D%3D");
        assert_eq!(encode_cookie("xoxd-a%2Fb"), "xoxd-a%2Fb");
    }

    #[test]
    fn a_session_follows_the_cookies_of_slack() {
        let mut head = HeaderMap::new();
        for cookie in [
            "d=xoxd-2; path=/; HttpOnly",
            "d-s=17; path=/; secure; HttpOnly",
            "old=deleted; Max-Age=0; path=/; HttpOnly",
            "b=9; path=/; secure",
        ] {
            head.append("Set-Cookie", HeaderValue::from_static(cookie));
        }
        let mut pass = Pass {
            cookie: "xoxd-1".into(),
            cookies: Some(BTreeMap::from([("old".into(), "1".into())])),
            key: None,
        };
        pass.learn(&head);
        assert_eq!(pass.header(), "d=xoxd-2; d-s=17");
        let end = HeaderValue::from_static("d=; Max-Age=0; path=/; HttpOnly");
        pass.learn(&HeaderMap::from_iter([(reqwest::header::SET_COOKIE, end)]));
        assert_eq!(pass.header(), "d=xoxd-2; d-s=17");
    }

    #[test]
    fn debug_output_hides_credentials() {
        let session = Session {
            base_url: "https://a.slack.com".into(),
            token: "xoxc-secret".into(),
            cookie: "xoxd-secret".into(),
            ..Session::default()
        };
        assert!(!format!("{session:?}").contains("secret"));
    }
}

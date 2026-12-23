//! Sessions that are bound to a key of one device, as `crates/slack/src/proof.rs` describes it.
//!
//! What a client must send is Slack's. That one request without a correct proof ends the session
//! is what a person saw with the session of a browser, which Slack binds in another way.

use std::collections::{HashMap, HashSet};

use axum::extract::{Request, State as Shared};
use axum::http::{HeaderMap, HeaderValue, Method, Uri, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use serde_json::Value;

use crate::server::State;

/// How far the clock of a client can be off, in seconds.
const CLOCK: i64 = 60;

#[derive(Default)]
pub struct Bound {
    last: u32,
    /// By the value of the `d` cookie.
    open: HashMap<String, Session>,
    /// Why sessions ended.
    pub ended: Vec<String>,
}

struct Session {
    user: String,
    /// The public key, or none once Slack took the binding away.
    key: Option<Vec<u8>>,
    used: HashSet<String>,
    /// The next answer to a path with this start takes the binding away.
    unbind: Option<&'static str>,
}

impl Bound {
    /// Starts a session and gives its cookie.
    pub fn start(&mut self, user: &str, key: Vec<u8>) -> String {
        self.last += 1;
        let cookie = format!("xoxd-bound-{}", self.last);
        let session = Session {
            user: user.to_owned(),
            key: Some(key),
            used: HashSet::new(),
            unbind: None,
        };
        self.open.insert(cookie.clone(), session);
        cookie
    }

    pub fn unbind(&mut self, at: &'static str) {
        for session in self.open.values_mut() {
            session.unbind = Some(at);
        }
    }
}

/// Reads a proof for this request. Gives its random ID and the key that it shows.
fn read(
    head: &HeaderMap,
    method: &Method,
    uri: &Uri,
    key: Option<&[u8]>,
) -> Result<(String, Vec<u8>), &'static str> {
    let mut proofs = head.get_all("Dpop").iter();
    let proof = proofs.next().ok_or("no proof")?;
    if proofs.next().is_some() {
        return Err("two proofs");
    }
    let proof = proof.to_str().map_err(|_| "a proof that is no text")?;
    let (text, signed) = proof.rsplit_once('.').ok_or("a proof without parts")?;
    let (first, second) = text.split_once('.').ok_or("a proof without parts")?;
    let part =
        |text: &str| -> Option<Value> { serde_json::from_slice(&BASE64.decode(text).ok()?).ok() };
    let first = part(first).ok_or("a head that cannot be read")?;
    let second = part(second).ok_or("a body that cannot be read")?;
    if first["typ"] != "dpop+jwt" || first["alg"] != "ES256" {
        return Err("another kind of proof");
    }
    let shown = || {
        let half = |name: &str| BASE64.decode(first["jwk"][name].as_str()?).ok();
        let whole = first["jwk"]["kty"] == "EC" && first["jwk"]["crv"] == "P-256";
        let point = [vec![4], half("x")?, half("y")?].concat();
        (whole && point.len() == 65 && first["jwk"]["d"].is_null()).then_some(point)
    };
    let key = match key {
        Some(key) => key.to_vec(),
        None => shown().ok_or("no public key")?,
    };
    let host = head.get(header::HOST).and_then(|host| host.to_str().ok());
    let place = format!("http://{}{}", host.unwrap_or_default(), uri.path());
    if second["htm"] != method.as_str() || second["htu"] != place.as_str() {
        return Err("a proof for another request");
    }
    let now = crate::world::now() / 1_000_000;
    let age = second["iat"].as_i64().map(|at| (now as i64 - at).abs());
    if age.is_none_or(|age| age > CLOCK) {
        return Err("an old proof");
    }
    let signed = BASE64
        .decode(signed)
        .map_err(|_| "a signature that cannot be read")?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key)
        .verify(text.as_bytes(), &signed)
        .map_err(|_| "a wrong signature")?;
    let id = second["jti"].as_str().filter(|id| !id.is_empty());
    Ok((id.ok_or("a proof without an ID")?.to_owned(), key))
}

/// The public key of a client that wants a bound session.
pub fn key(head: &HeaderMap, method: &Method, uri: &Uri) -> Result<Vec<u8>, &'static str> {
    read(head, method, uri, None).map(|(_, key)| key)
}

/// Checks each request of a bound session, before anything reads it. What is behind this sees the
/// cookie of the user, or none where the session ended.
pub async fn check(Shared(state): Shared<State>, mut request: Request, next: Next) -> Response {
    let cookies = request.headers().get(header::COOKIE);
    let cookies = cookies
        .and_then(|all| all.to_str().ok())
        .unwrap_or_default();
    let mine = |cookie: &&str| cookie.starts_with("d=xoxd-bound-");
    let Some(cookie) = cookies.split("; ").find(mine).map(|d| d[2..].to_owned()) else {
        return next.run(request).await;
    };
    let mut unbind = false;
    let user = {
        let mut bound = state.bound();
        let mut problem = None;
        let user = bound.open.get_mut(&cookie).map(|session| {
            if let Some(key) = &session.key {
                let (head, method) = (request.headers(), request.method());
                match read(head, method, request.uri(), Some(key)) {
                    Ok((id, _)) => {
                        problem = (!session.used.insert(id)).then_some("a used proof");
                    }
                    Err(error) => problem = Some(error),
                }
            }
            let path = request.uri().path();
            unbind = session.unbind.take_if(|at| path.starts_with(*at)).is_some();
            if unbind {
                session.key = None;
            }
            session.user.clone()
        });
        if let Some(problem) = problem {
            let what = format!("{problem} at {} {}", request.method(), request.uri().path());
            eprintln!("taut-mock: a bound session ended: {what}");
            bound.ended.push(what);
            bound.open.remove(&cookie);
        }
        user.filter(|_| problem.is_none())
    };
    let head = request.headers_mut();
    head.remove(header::COOKIE);
    if let Some(user) = user
        && let Ok(cookie) = HeaderValue::from_str(&format!("d={}", crate::Mock::cookie(&user)))
    {
        head.insert(header::COOKIE, cookie);
    }
    let mut answer = next.run(request).await;
    if unbind {
        let value = HeaderValue::from_static("true");
        answer.headers_mut().insert("Dpop-Unbind", value);
    }
    answer
}

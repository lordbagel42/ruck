//! Signing in with the browser, as Slack's own desktop app does.
//!
//! Read in Slack's desktop app 4.53 and on its public pages, without a sign-in:
//!
//! 1. The app opens `/ssb/signin` in the browser. `/ssb/signin_redirect` of a workspace does the
//!    same for one workspace, and leads to single sign-on where the workspace needs it.
//! 2. After the sign-in, the browser opens a link to the app: `slack://T…/magic-login/SECRET`, or
//!    `slack://login-v2?0.host=slack.com&0.tokens=z-app-T…-SECRET_z-app-…`. Both can hold several
//!    workspaces.
//! 3. The app asks `auth.loginMagicBulk` with `magic_tokens` and `ssb=1`, and without a token of
//!    its own. The answer sets the `d` cookie. For each secret it has `team.url`, an `error` such
//!    as `invalid_token`, or `auth_redir`, an address of Slack that the browser must open next.
//!
//! Not known: what the page of step 2 shows, and which of the two links it uses. The app adds a
//! proof with a key of the device where a link says `dpop=1`. See [`proof`].

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use reqwest::Url;
use reqwest::header::{HeaderMap, HeaderValue};
use serde_json::Value;

use crate::client::{self, Error, Pass, Session};
use crate::proof::{self, Key};
use crate::{otel, report};

const METHOD: &str = "auth.loginMagicBulk";
/// Slack took the link, but its page does not know the user.
pub(crate) const HALF: &str = "browser_sign_in_not_finished";
/// Slack wants to bind the session as it does in a browser, and not as in its app.
pub(crate) const OTHER_BINDING: &str = "other_binding_to_device";
/// How long the app waits for the answer.
const LIMIT: Duration = Duration::from_secs(30);

/// Where the browser starts, and the test workspace that this is for. Without a name, Slack asks for
/// the workspace.
pub fn start(workspace: &str) -> Result<(String, Option<String>), Error> {
    if workspace.trim().is_empty() {
        return Ok(("https://slack.com/ssb/signin".to_owned(), None));
    }
    let origin = client::origin(workspace)?;
    let url = format!("{origin}/ssb/signin_redirect");
    Ok((url, Some(origin).filter(|it| it.starts_with("http://"))))
}

/// What the browser hands over. Each secret works once.
#[derive(Clone, PartialEq, Eq)]
pub struct Link(Vec<Set>);

/// Secrets that one of Slack's domains takes.
#[derive(Clone, PartialEq, Eq)]
struct Set {
    host: String,
    secrets: Vec<String>,
    /// Slack binds the session to a key of this device, and every request must prove it.
    bound: bool,
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Link(…)")
    }
}

/// What a link gave.
#[derive(Debug, Default)]
pub struct SignedIn {
    /// One for each workspace, or one for all workspaces of an organization.
    pub sessions: Vec<Session>,
    /// A workspace wants more from the user, at this address in the browser.
    pub browser: Option<String>,
}

impl Link {
    /// Finds the link in what another program opened or the user pasted.
    pub fn find(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        let from = &text[lower.find("slack://")?..];
        let ends = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>');
        let url = Url::parse(from.split(ends).next()?).ok()?;
        let sets = if url
            .host_str()
            .is_some_and(|host| host.eq_ignore_ascii_case("login-v2"))
        {
            by_query(&url)?
        } else {
            vec![by_path(&url)?]
        };
        (!sets.is_empty()).then_some(Self(sets))
    }
}

fn host(host: Option<String>) -> Option<String> {
    let host = host.unwrap_or_else(|| "slack.com".to_owned());
    client::is_slack(&host).then_some(host)
}

fn query(url: &Url, name: &str) -> Option<String> {
    let mut pairs = url.query_pairs();
    let found = pairs.find(|(key, value)| key == name && !value.is_empty());
    found.map(|(_, value)| value.into_owned())
}

fn is_secret(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `slack://T1/magic-login/SECRET/T2/magic-login/SECRET`
fn by_path(url: &Url) -> Option<Set> {
    let first = url.host_str().unwrap_or_default();
    let parts: Vec<&str> = std::iter::once(first)
        .chain(url.path().split('/'))
        .filter(|part| !part.is_empty())
        .collect();
    let secrets = parts.windows(3).filter_map(|parts| {
        let &[team, "magic-login", secret] = parts else {
            return None;
        };
        let team = team.to_ascii_uppercase();
        let id = team.starts_with(['E', 'T'])
            && (9..=51).contains(&team.len())
            && team.bytes().all(|b| b.is_ascii_alphanumeric());
        (id && is_secret(secret)).then(|| format!("z-app-{team}-{secret}"))
    });
    let secrets: Vec<_> = secrets.collect();
    (!secrets.is_empty()).then_some(Set {
        host: host(query(url, "host"))?,
        secrets,
        bound: query(url, "dpop").is_some_and(|dpop| dpop == "1"),
    })
}

/// `slack://login-v2?0.host=slack.com&0.tokens=ONE_TWO&1.host=…`
fn by_query(url: &Url) -> Option<Vec<Set>> {
    let set = |at: usize| {
        let secrets = query(url, &format!("{at}.tokens"))?;
        let secrets: Vec<_> = secrets.split('_').map(str::to_owned).collect();
        let fits = secrets.iter().all(|secret| is_secret(secret));
        fits.then_some(Set {
            host: host(Some(query(url, &format!("{at}.host"))?))?,
            secrets,
            bound: query(url, &format!("{at}.dpop")).is_some_and(|dpop| dpop == "1"),
        })
    };
    // Slack has one domain for its usual customers. A link has no reason to name many.
    Some((0..4).map_while(set).collect())
}

/// Exchanges a link for sessions. `local` is the test workspace where the sign-in started, because
/// a link can only name Slack.
pub async fn exchange(link: &Link, local: Option<&str>) -> Result<SignedIn, Error> {
    // The link and what it brings are credentials, so only the end is here.
    let mut span = otel::root("sign in");
    let result = otel::within(span.context(), take(link, local)).await;
    if let Err(error) = &result {
        span.fail(error);
    }
    if let Err(Error::Slack(code)) = &result {
        report::note(METHOD, code);
    }
    result
}

async fn take(link: &Link, local: Option<&str>) -> Result<SignedIn, Error> {
    let mut out = SignedIn::default();
    let mut failed = None;
    for set in &link.0 {
        let base = match local {
            Some(local) => client::origin(local)?,
            None => format!("https://app.{}", set.host),
        };
        // Without a key, a link that wants one stays unused.
        let (key, kept) = if set.bound {
            let (key, kept) = Key::make(local.is_none()).await?;
            (Some(key), Some(kept))
        } else {
            (None, None)
        };
        let before = out.sessions.len();
        let (answer, pass) = match ask(&base, &set.secrets, key.as_ref()).await {
            Ok(got) => got,
            Err(error) => {
                kept.map(proof::forget);
                return Err(error);
            }
        };
        let pass = pass.map(|pass| Pass {
            key: kept.clone(),
            ..pass
        });
        for secret in &set.secrets {
            let one = &answer["token_results"][secret];
            if let Some(next) = one["auth_redir"].as_str() {
                out.browser = out.browser.or(browser(next, local));
                continue;
            }
            let Some(url) = one["team"]["url"].as_str() else {
                let code = one["error"].as_str().unwrap_or("no_workspace_in_answer");
                failed = failed.or(Some(Error::Slack(code.to_owned())));
                continue;
            };
            // One session is for all workspaces of an organization.
            let org = one["team"]["enterprise_id"].as_str();
            let known = |session: &Session| org.is_some() && session.enterprise.as_deref() == org;
            if out.sessions.iter().any(known) {
                continue;
            }
            let Some(pass) = &pass else {
                failed = failed.or(Some(Error::Slack(HALF.into())));
                continue;
            };
            match client::open(url, pass.clone(), key.clone()).await {
                Ok(session) if out.sessions.iter().any(|known| known.team == session.team) => {}
                Ok(session) => out.sessions.push(session),
                // These speak about a cookie that the user copied.
                Err(Error::Slack(code)) if client::is_about_cookie(&code) => {
                    failed = failed.or(Some(Error::Slack(HALF.into())));
                }
                Err(error) => failed = failed.or(Some(error)),
            }
        }
        if out.sessions.len() == before {
            kept.map(proof::forget);
        }
    }
    match failed {
        Some(error) if out.sessions.is_empty() && out.browser.is_none() => Err(error),
        _ => Ok(out),
    }
}

/// An address that the browser may open next.
fn browser(url: &str, local: Option<&str>) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    let slack = parsed.scheme() == "https" && parsed.host_str().is_some_and(client::is_slack);
    let test = local.is_some_and(|local| parsed.origin().ascii_serialization() == local);
    (slack || test).then(|| url.to_owned())
}

/// Whether an answer wants the session bound in the way of browsers (DBSC), which Ruck cannot do.
/// The desktop app has nothing for it.
pub(crate) fn binds_elsewhere(head: &HeaderMap) -> bool {
    let names = ["Secure-Session-Registration", "Sec-Session-Registration"];
    names.iter().any(|name| head.contains_key(*name))
}

/// Returns the answer and the cookies that came with it.
async fn ask(
    base: &str,
    secrets: &[String],
    key: Option<&Key>,
) -> Result<(Value, Option<Pass>), Error> {
    let http = client::http()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LIMIT)
        .build()?;
    let mut request = http
        .get(format!("{base}/api/{METHOD}"))
        .query(&[("magic_tokens", &*secrets.join(",")), ("ssb", "1")])
        .build()
        .map_err(reqwest::Error::without_url)?;
    if let Some(key) = key {
        let proof = key.prove("GET", request.url(), true)?;
        let proof = HeaderValue::from_str(&proof);
        let proof = proof.map_err(|_| Error::Slack(proof::NO_KEY.into()))?;
        request.headers_mut().insert(proof::HEADER, proof);
    }
    let response = http
        .execute(request)
        .await
        // The address has the secrets, and errors are shown.
        .map_err(reqwest::Error::without_url)?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::Slack(client::LIMITED.into()));
    }
    if binds_elsewhere(response.headers()) {
        return Err(Error::Slack(OTHER_BINDING.into()));
    }
    let mut pass = Pass {
        cookies: Some(BTreeMap::new()),
        ..Pass::default()
    };
    pass.learn(response.headers());
    let pass = Some(pass).filter(|pass| !pass.cookie.is_empty());
    let answer = response.text().await.map_err(reqwest::Error::without_url)?;
    let answer: Value =
        serde_json::from_str(&answer).map_err(|_| Error::Slack("cannot_be_read".into()))?;
    if answer["ok"] != true {
        let code = answer["error"].as_str().unwrap_or("unknown_error");
        return Err(Error::Slack(code.to_owned()));
    }
    Ok((answer, pass))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets(text: &str) -> Vec<(String, Vec<String>)> {
        let link = Link::find(text).map(|link| link.0).unwrap_or_default();
        let sets = link.into_iter().map(|set| (set.host, set.secrets));
        sets.collect()
    }

    #[test]
    fn both_links_of_slack_are_read() {
        let one = |host: &str, all: &[&str]| {
            let all = all.iter().map(ToString::to_string).collect();
            (host.to_owned(), all)
        };
        assert_eq!(
            secrets("slack://t0266frgm/magic-login/12-34-abC/"),
            [one("slack.com", &["z-app-T0266FRGM-12-34-abC"])]
        );
        assert_eq!(
            secrets("slack://T0266FRGM/magic-login/1-a/E09V59WQY1E/magic-login/2-b?host=slack.com"),
            [one(
                "slack.com",
                &["z-app-T0266FRGM-1-a", "z-app-E09V59WQY1E-2-b"]
            )]
        );
        assert_eq!(
            secrets(
                "slack://login-v2?0.host=slack.com&0.tokens=z-app-T1-1-a_z-app-T2-2-b&0.dpop=1"
            ),
            [one("slack.com", &["z-app-T1-1-a", "z-app-T2-2-b"])]
        );
        // As a person copies it, with more around it.
        assert_eq!(
            secrets("\n<a href=\"slack://T0266FRGM/magic-login/1-a\">Open Slack</a>"),
            [one("slack.com", &["z-app-T0266FRGM-1-a"])]
        );
    }

    #[test]
    fn other_links_are_none() {
        for text in [
            "slack://open?team=T0266FRGM",
            "slack://T0266FRGM/magic-login/",
            "slack://T1/magic-login/1-a",
            "slack://T0266FRGM/magic-login/1%2Ca",
            "slack://T0266FRGM/magic-login/1-a?host=slack.com.evil.example",
            "slack://login-v2?0.host=evil.example&0.tokens=z-app-T1-1-a",
            "slack://login-v2?0.tokens=z-app-T1-1-a",
            "https://slack.com/magic-login/T0266FRGM",
        ] {
            assert_eq!(Link::find(text), None, "{text}");
        }
    }
}

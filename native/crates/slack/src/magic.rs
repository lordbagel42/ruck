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
//! proof with a key of the device where a link says `dpop=1`. Taut cannot do that yet, so it does
//! not use such a link.

use std::fmt;
use std::time::Duration;

use reqwest::Url;
use serde_json::Value;

use crate::client::{self, Error, Session};
use crate::report;

const METHOD: &str = "auth.loginMagicBulk";
/// Slack took the link, but its page does not know the user.
pub(crate) const HALF: &str = "browser_sign_in_not_finished";
/// Slack wants a proof that the session stays on this device.
pub(crate) const NEEDS_PROOF: &str = "proof_of_device_needed";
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
    let result = take(link, local).await;
    if let Err(Error::Slack(code)) = &result {
        report::note(METHOD, code);
    }
    result
}

async fn take(link: &Link, local: Option<&str>) -> Result<SignedIn, Error> {
    let mut out = SignedIn::default();
    let mut failed = None;
    // Slack ends a session that is used without the proof that it asked for.
    if local.is_none() && link.0.iter().any(|set| set.bound) {
        return Err(Error::Slack(NEEDS_PROOF.into()));
    }
    for set in &link.0 {
        let base = match local {
            Some(local) => client::origin(local)?,
            None => format!("https://app.{}", set.host),
        };
        let (answer, cookie) = ask(&base, &set.secrets).await?;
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
            let Some(cookie) = &cookie else {
                failed = failed.or(Some(Error::Slack(HALF.into())));
                continue;
            };
            match client::sign_in(url, cookie).await {
                Ok(session) if out.sessions.iter().any(|known| known.team == session.team) => {}
                Ok(session) => out.sessions.push(session),
                // These speak about a cookie that the user copied.
                Err(Error::Slack(code)) if client::is_about_cookie(&code) => {
                    failed = failed.or(Some(Error::Slack(HALF.into())));
                }
                Err(error) => failed = failed.or(Some(error)),
            }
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

/// Returns the answer and the `d` cookie that came with it.
async fn ask(base: &str, secrets: &[String]) -> Result<(Value, Option<String>), Error> {
    let http = client::http()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(LIMIT)
        .build()?;
    let response = http
        .get(format!("{base}/api/{METHOD}"))
        .query(&[("magic_tokens", &*secrets.join(",")), ("ssb", "1")])
        .send()
        .await
        // The address has the secrets, and errors are shown.
        .map_err(reqwest::Error::without_url)?;
    if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::Slack(client::LIMITED.into()));
    }
    let cookies = response.headers().get_all("Set-Cookie").iter();
    let mut cookie = cookies.filter_map(|cookie| {
        let value = cookie.to_str().ok()?.split(';').next()?.trim();
        value.strip_prefix("d=").filter(|value| !value.is_empty())
    });
    let cookie = cookie.next_back().map(str::to_owned);
    let answer = response.text().await.map_err(reqwest::Error::without_url)?;
    let answer: Value =
        serde_json::from_str(&answer).map_err(|_| Error::Slack("cannot_be_read".into()))?;
    if answer["ok"] != true {
        let code = answer["error"].as_str().unwrap_or("unknown_error");
        return Err(Error::Slack(code.to_owned()));
    }
    Ok((answer, cookie))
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

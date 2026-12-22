//! Slack's web API over one pooled HTTP client.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where to connect and how to prove who the user is. The mock server and real Slack only differ
/// in `base_url`.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    /// The workspace's origin, such as `https://example.slack.com`.
    pub base_url: String,
    pub token: String,
    /// The value of the `d` cookie.
    pub cookie: String,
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
}

impl Error {
    /// Whether the user has to sign in again.
    pub fn is_signed_out(&self) -> bool {
        matches!(self, Self::Slack(code) if matches!(
            code.as_str(),
            "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive" | "user_removed_from_team"
        ))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Slack(code) => write!(f, "Slack refused: {}", code.replace('_', " ")),
            Self::Network(cause) => write!(f, "No connection to Slack: {cause}"),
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

pub const USER_AGENT: &str = concat!("Taut/", env!("CARGO_PKG_VERSION"));

/// How often one call is retried after Slack rate-limits it.
const MAX_RETRIES: u32 = 4;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    session: Arc<Session>,
}

impl Client {
    pub fn new(mut session: Session) -> Result<Self, Error> {
        session.base_url = session.base_url.trim_end_matches('/').to_owned();
        Ok(Self {
            http: http()?,
            session: Arc::new(session),
        })
    }

    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Calls a method and returns its response once Slack says `ok`.
    pub async fn call(&self, method: &str, params: &[(&str, &str)]) -> Result<Value, Error> {
        let url = format!("{}/api/{method}", self.session.base_url);
        let mut form = Vec::with_capacity(params.len() + 1);
        form.push(("token", self.session.token.as_str()));
        form.extend_from_slice(params);
        let mut attempt = 0;
        loop {
            let response = self
                .http
                .post(&url)
                .header("Cookie", format!("d={}", self.session.cookie))
                .form(&form)
                .send()
                .await?;
            if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS && attempt < MAX_RETRIES
            {
                attempt += 1;
                let wait = response
                    .headers()
                    .get("Retry-After")
                    .and_then(|value| value.to_str().ok()?.parse().ok())
                    .unwrap_or(1u64);
                tokio::time::sleep(Duration::from_secs(wait.clamp(1, 60))).await;
                continue;
            }
            let status = response.status();
            let body = response.bytes().await?;
            let value: Value = serde_json::from_slice(&body)
                .map_err(|_| Error::Network(format!("{method} answered with HTTP {status}")))?;
            if value["ok"] == true {
                return Ok(value);
            }
            let code = value["error"].as_str().unwrap_or("unknown_error");
            return Err(Error::Slack(code.to_owned()));
        }
    }

    /// Searches the workspace's people or channels, as Slack's own client does. `what` is `users`
    /// or `channels`.
    pub async fn find(&self, team: &str, what: &str, query: &str) -> Result<Value, Error> {
        let base = reqwest::Url::parse(&self.session.base_url).ok();
        let slack = base.is_some_and(|base| base.host_str().is_some_and(is_slack));
        let host = if slack {
            "https://edgeapi.slack.com"
        } else {
            &self.session.base_url
        };
        let body = serde_json::json!({
            "token": self.session.token, "query": query, "count": 30, "fuzz": 1,
            "include_profile_only_users": true, "check_membership": true,
        });
        let response = self
            .http
            .post(format!("{host}/cache/{team}/{what}/search"))
            .header("Cookie", format!("d={}", self.session.cookie))
            .header("Content-Type", "text/plain;charset=UTF-8")
            .body(body.to_string())
            .send()
            .await?
            .error_for_status()?;
        let mut value: Value = serde_json::from_slice(&response.bytes().await?)
            .map_err(|error| Error::Network(error.to_string()))?;
        if value["ok"] == true {
            return Ok(value["results"].take());
        }
        let code = value["error"].as_str().unwrap_or("unknown_error");
        Err(Error::Slack(code.to_owned()))
    }

    /// Whether a URL belongs to Slack, so that credentials may go with the request.
    fn owns(&self, url: &reqwest::Url) -> bool {
        let base = reqwest::Url::parse(&self.session.base_url).ok();
        let same_origin = base.is_some_and(|base| base.origin() == url.origin());
        let slack = url.scheme() == "https" && url.host_str().is_some_and(is_slack);
        same_origin || slack
    }

    /// Downloads a picture or file, up to `limit` bytes.
    pub async fn download(&self, url: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let url = if url.starts_with('/') {
            format!("{}{url}", self.session.base_url)
        } else {
            url.to_owned()
        };
        let url = reqwest::Url::parse(&url).map_err(|error| Error::Network(error.to_string()))?;
        let mut request = self.http.get(url.clone());
        if self.owns(&url) {
            request = request
                .bearer_auth(&self.session.token)
                .header("Cookie", format!("d={}", self.session.cookie));
        }
        let mut response = request.send().await?.error_for_status()?;
        let mut out = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if out.len() + chunk.len() > limit {
                return Err(Error::Network("the file is too large".into()));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Uploads files and shares them as one message.
    pub async fn upload(
        &self,
        channel: &str,
        thread_ts: Option<&str>,
        comment: &str,
        files: Vec<(String, Vec<u8>)>,
    ) -> Result<(), Error> {
        let mut done = Vec::with_capacity(files.len());
        for (name, bytes) in files {
            let length = bytes.len().to_string();
            let slot = self
                .call(
                    "files.getUploadURLExternal",
                    &[("filename", &name), ("length", &length)],
                )
                .await?;
            let url = slot["upload_url"].as_str().unwrap_or_default();
            self.http
                .post(url)
                .body(bytes)
                .send()
                .await?
                .error_for_status()?;
            done.push(serde_json::json!({"id": slot["file_id"], "title": name}));
        }
        let files = Value::Array(done).to_string();
        let mut params = vec![("files", files.as_str()), ("channel_id", channel)];
        if !comment.is_empty() {
            params.push(("initial_comment", comment));
        }
        if let Some(thread_ts) = thread_ts {
            params.push(("thread_ts", thread_ts));
        }
        self.call("files.completeUploadExternal", &params).await?;
        Ok(())
    }

    /// A request a plugin makes to a host other than Slack. Never carries Slack credentials.
    pub async fn fetch(&self, request: Fetch) -> Result<Fetched, Error> {
        let method = request
            .method
            .parse::<reqwest::Method>()
            .map_err(|_| Error::Network("unknown HTTP method".into()))?;
        let mut builder = self.http.request(method, &request.url);
        for (name, value) in &request.headers {
            builder = builder.header(name, value);
        }
        if let Some(body) = request.body {
            builder = builder.body(body);
        }
        let response = builder.send().await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        Ok(Fetched { status, body })
    }
}

#[derive(Clone, Debug)]
pub struct Fetch {
    pub url: String,
    pub method: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Fetched {
    pub status: u16,
    pub body: String,
}

fn http() -> Result<reqwest::Client, Error> {
    Ok(reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()?)
}

/// The origin of a workspace that the user named: `example`, `example.slack.com` or a whole
/// address. Only Slack and this computer may get the user's credentials.
fn origin(workspace: &str) -> Result<String, Error> {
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
        .ok_or_else(|| Error::Slack("not_a_slack_address".into()))
}

fn is_slack(host: &str) -> bool {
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
    };
    let found = Client::new(session.clone())?.call("auth.test", &[]).await?;
    if !known {
        session.base_url = origin(found["url"].as_str().unwrap_or_default())?;
    }
    Ok(session)
}

/// Gets a session token from a workspace's address and the `d` cookie, the way Slack's own page
/// receives it.
pub async fn sign_in(workspace: &str, cookie: &str) -> Result<Session, Error> {
    let base_url = origin(workspace)?;
    let cookie = encode_cookie(cookie);
    let page = http()?
        .get(&base_url)
        .header("Cookie", format!("d={cookie}"))
        .send()
        .await?
        .text()
        .await?;
    let token = page
        .split_once("\"api_token\":\"")
        .and_then(|(_, rest)| rest.split_once('"'))
        .map(|(token, _)| token.to_owned())
        .ok_or_else(|| Error::Slack("invalid_auth".into()))?;
    Ok(Session {
        base_url,
        token,
        cookie,
    })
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
    fn debug_output_hides_credentials() {
        let session = Session {
            base_url: "https://a.slack.com".into(),
            token: "xoxc-secret".into(),
            cookie: "xoxd-secret".into(),
        };
        assert!(!format!("{session:?}").contains("secret"));
    }
}

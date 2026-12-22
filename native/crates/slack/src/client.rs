//! Slack's web API over one pooled HTTP client.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncWriteExt;

use crate::Id;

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
            "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive" | "user_removed_from_team"
        ))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Slack(code) => write!(f, "Slack refused: {}", code.replace('_', " ")),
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
/// How many bytes an upload sends between two reports.
const PART: usize = 128 << 10;

/// How often one call is retried after Slack rate-limits it.
const MAX_RETRIES: u32 = 4;
const MAX_REDIRECTS: u32 = 5;
/// The most that a plugin may fetch at once.
const MAX_FETCH: usize = 32 << 20;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    /// Follows no redirects. For plugins.
    plain: reqwest::Client,
    session: Arc<Session>,
    /// Where Slack answers lookups of people and channels, and until when that holds.
    edge: Arc<tokio::sync::Mutex<Option<(String, Instant)>>>,
    /// The socket names each file here when Slack has made it.
    pub(crate) created: tokio::sync::broadcast::Sender<Id>,
}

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
    pub fn new(mut session: Session) -> Result<Self, Error> {
        session.base_url = session.base_url.trim_end_matches('/').to_owned();
        Ok(Self {
            http: http().build()?,
            plain: http().redirect(reqwest::redirect::Policy::none()).build()?,
            session: Arc::new(session),
            edge: Arc::default(),
            created: tokio::sync::broadcast::channel(256).0,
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
            return answer(method, response).await;
        }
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
        let mut form = Form::new()
            .text("token", self.session.token.clone())
            .part(field, Part::bytes(bytes).file_name(name));
        for (key, value) in params {
            form = form.text(key.clone(), value.clone());
        }
        let response = self
            .http
            .post(format!("{}/api/{method}", self.session.base_url))
            .timeout(UPLOAD_LIMIT)
            .header("Cookie", format!("d={}", self.session.cookie))
            .multipart(form)
            .send()
            .await?;
        answer(method, response).await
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
        let mut value = self.edge(&format!("{what}/search"), args).await?;
        Ok(value["results"].take())
    }

    /// Looks people or channels up in the service that Slack's own client uses, such as
    /// `users/info`. It takes many IDs in one call, which the Web API does not.
    pub async fn edge(&self, what: &str, mut args: Value) -> Result<Value, Error> {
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
        args["token"] = self.session.token.as_str().into();
        let response = self
            .http
            .post(url)
            .header("Cookie", format!("d={}", self.session.cookie))
            .header("Content-Type", "text/plain;charset=UTF-8")
            .body(args.to_string())
            .send()
            .await?;
        let status = response.status();
        let value: Value = serde_json::from_slice(&response.bytes().await?)
            .map_err(|_| Error::Network(format!("{what} answered with HTTP {status}")))?;
        if value["ok"] == true {
            return Ok(value);
        }
        let code = value["error"].as_str().unwrap_or("unknown_error");
        Err(Error::Slack(code.to_owned()))
    }

    /// Calls a method for a plugin, or looks up what `edge` knows if the name has a slash.
    /// What comes back never holds a credential.
    pub async fn call_for_plugin(
        &self,
        method: &str,
        params: &[(&str, &str)],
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
            self.edge(method, Value::Object(args.collect())).await
        } else {
            self.call(method, params).await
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
        if secret(&session.token) || secret(&session.cookie) || kinds.into_iter().any(secret) {
            *text = "[hidden by Taut]".to_owned();
        }
    }

    /// Whether a URL belongs to Slack, so that credentials may go with the request.
    fn owns(&self, url: &reqwest::Url) -> bool {
        let base = reqwest::Url::parse(&self.session.base_url).ok();
        let same_origin = base.is_some_and(|base| base.origin() == url.origin());
        let slack = url.scheme() == "https" && url.host_str().is_some_and(is_slack);
        same_origin || slack
    }

    /// Starts a download, with credentials only where the address is Slack's.
    async fn get(&self, url: &str) -> Result<reqwest::Response, Error> {
        let url = if url.starts_with('/') {
            format!("{}{url}", self.session.base_url)
        } else {
            url.to_owned()
        };
        let url = parse_url(&url)?;
        let mut request = self.http.get(url.clone());
        if self.owns(&url) {
            request = request
                .bearer_auth(&self.session.token)
                .header("Cookie", format!("d={}", self.session.cookie));
        }
        Ok(request.send().await?.error_for_status()?)
    }

    /// Downloads a picture, up to `limit` bytes.
    pub async fn download(&self, url: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let mut response = self.get(url).await?;
        let mut out = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if out.len() + chunk.len() > limit {
                return Err(Error::Network("the file is too large".into()));
            }
            out.extend_from_slice(&chunk);
        }
        Ok(out)
    }

    /// Downloads a file of any size to the disk.
    pub async fn download_into(&self, url: &str, file: &mut tokio::fs::File) -> Result<(), Error> {
        let disk = |error: std::io::Error| Error::File(format!("Cannot write the file: {error}"));
        let mut response = self.get(url).await?;
        while let Some(chunk) = response.chunk().await? {
            file.write_all(&chunk).await.map_err(disk)?;
        }
        file.flush().await.map_err(disk)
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
            let report = report.clone();
            // The connection takes a part when it has sent the one before.
            let parts = (0..size).step_by(PART).map(move |at| {
                report((before + at) as f32 / total.max(1) as f32);
                Ok::<_, std::io::Error>(bytes[at..size.min(at + PART)].to_vec())
            });
            let body = reqwest::Body::wrap_stream(futures_util::stream::iter(parts));
            let part = Part::stream_with_length(body, size as u64).file_name(name.clone());
            self.http
                .post(url)
                .timeout(UPLOAD_LIMIT)
                .multipart(Form::new().part("file", part))
                .send()
                .await?
                .error_for_status()?;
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

fn http() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .pool_idle_timeout(Duration::from_secs(90))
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
        enterprise: None,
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
    // Slack sends the members of an organization on to its own address. The HTTP client drops the
    // cookie when the host changes, so this follows the redirects itself.
    let http = http().redirect(reqwest::redirect::Policy::none()).build()?;
    let bad = |error: <reqwest::Url as std::str::FromStr>::Err| Error::Network(error.to_string());
    let mut url = reqwest::Url::parse(&base_url).map_err(bad)?;
    let home = url.origin();
    let mut hops = 0;
    let page = loop {
        let slack = url.scheme() == "https" && url.host_str().is_some_and(is_slack);
        if !slack && url.origin() != home {
            return Err(Error::Network(
                "the workspace sent us to another site".into(),
            ));
        }
        let response = http
            .get(url.clone())
            .header("Cookie", format!("d={cookie}"))
            .send()
            .await?;
        let next = response
            .headers()
            .get("Location")
            .and_then(|to| to.to_str().ok());
        match next.filter(|_| response.status().is_redirection() && hops < 8) {
            Some(next) => url = url.join(next).map_err(bad)?,
            None => break response.text().await?,
        }
        hops += 1;
    };
    let base_url = url.origin().ascii_serialization();
    let value = |key: &str| {
        let (_, rest) = page.split_once(&format!("\"{key}\":\""))?;
        Some(rest.split_once('"')?.0.to_owned())
    };
    let token = value("api_token").ok_or_else(|| Error::Slack("invalid_auth".into()))?;
    let enterprise = value("enterprise_id").filter(|id| id.starts_with('E'));
    Ok(Session {
        base_url,
        token,
        cookie,
        enterprise,
    })
}

/// Reads what a Web API method answered.
async fn answer(method: &str, response: reqwest::Response) -> Result<Value, Error> {
    let status = response.status();
    let body = response.bytes().await?;
    let value: Value = serde_json::from_slice(&body)
        .map_err(|_| Error::Network(format!("{method} answered with HTTP {status}")))?;
    // An app says which fields of its window are wrong, and a workflow what it needs first. The
    // caller needs all of that, not only the code.
    let explained = value["errors"].is_object() || value["pre_trip_info"].is_object();
    if value["ok"] == true || explained {
        return Ok(value);
    }
    let code = value["error"].as_str().unwrap_or("unknown_error");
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
    fn debug_output_hides_credentials() {
        let session = Session {
            base_url: "https://a.slack.com".into(),
            token: "xoxc-secret".into(),
            cookie: "xoxd-secret".into(),
            enterprise: None,
        };
        assert!(!format!("{session:?}").contains("secret"));
    }
}

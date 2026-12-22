//! What a person reads when a sign-in does not work, and how much Taut asks for until then. The
//! pages are cut down from what Slack answers a visitor without a cookie.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use taut_slack::client::{Client, Error, Session, sign_in, sign_in_with_token};
use taut_slack::magic::{self, Link};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// An HTTP server that answers each path with the head and the body that a test gives. `HERE` in
/// them is its own address.
struct Server {
    url: String,
    asked: Arc<Mutex<Vec<String>>>,
}

type Reply = (&'static str, String);

impl Server {
    async fn start(reply: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::<Mutex<Vec<String>>>::default();
        let (reply, seen, here) = (Arc::new(reply), asked.clone(), url.clone());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let (reply, seen, here) = (reply.clone(), seen.clone(), here.clone());
                tokio::spawn(async move {
                    let mut text = vec![0; 16 << 10];
                    let size = stream.read(&mut text).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&text[..size]).into_owned();
                    let path = text.split(' ').nth(1).unwrap_or_default().to_owned();
                    seen.lock().unwrap().push(path.clone());
                    let (head, body) = reply(&path);
                    let body = body.replace("HERE", &here);
                    let answer = format!(
                        "HTTP/1.1 {head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(answer.as_bytes()).await.ok();
                });
            }
        });
        Self { url, asked }
    }

    fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// Slack's page for signing in, with its data in an attribute.
fn form(data: &str) -> String {
    let data = data.replace('"', "&quot;");
    format!("<!doctype html><title>Slack</title><div data-props=\"{{{data}}}\"></div>")
}

#[tokio::test]
async fn each_failure_says_what_to_do_and_asks_little() {
    let other = Server::start(|_| ("200 OK", "who are you?".into())).await;
    let away: &'static str = format!("302 Found\r\nLocation: {}/saml", other.url).leak();
    let refused = r#""loggedInTeams":[],"isSigninRateLimited":false"#;
    let cases: Vec<(&str, Reply, &str, usize)> = vec![
        (
            "a name that no workspace has",
            ("404 Not Found", r#"{"api_token":null}"#.into()),
            "no workspace at this address",
            1,
        ),
        (
            "a wrong or old cookie",
            ("200 OK", form(refused)),
            "did not accept the cookie",
            1,
        ),
        (
            "single sign-on",
            (
                "200 OK",
                form(&format!(r#"{refused},"isSSORequired":true"#)),
            ),
            "single sign-on",
            1,
        ),
        (
            "single sign-on at another company",
            (away, String::new()),
            "single sign-on",
            1,
        ),
        (
            "a cookie of another workspace",
            (
                "200 OK",
                form(r#""loggedInTeams":[{"id":"T1"}],"isSigninRateLimited":false"#),
            ),
            "not for this workspace",
            1,
        ),
        (
            "too many sign-ins",
            (
                "200 OK",
                form(r#""loggedInTeams":[],"isSigninRateLimited":true"#),
            ),
            "asks for a pause",
            1,
        ),
        (
            "too many requests",
            ("429 Too Many Requests\r\nRetry-After: 1", String::new()),
            "asks for a pause",
            1,
        ),
        (
            "a page without a token",
            ("200 OK", "<!doctype html>Hello".into()),
            "with a token",
            2,
        ),
        (
            "a trouble of Slack",
            ("503 Service Unavailable", String::new()),
            "HTTP 503",
            1,
        ),
        (
            "a circle of redirects",
            ("302 Found\r\nLocation: /again", String::new()),
            "HTTP 302",
            9,
        ),
    ];
    for (what, reply, text, most) in cases {
        let server = Server::start(move |_| reply.clone()).await;
        let error = sign_in(&server.url, "xoxd-secret").await.unwrap_err();
        let shown = error.to_string();
        assert!(shown.contains(text), "{what}: {shown}");
        assert!(!shown.contains("secret"), "{what}: {shown}");
        assert_eq!(server.asked(), most, "{what}: requests");
    }
    assert_eq!(other.asked(), 0, "another company must not get the cookie");
}

#[tokio::test]
async fn a_page_of_an_organization_gives_both_tokens() {
    let server = Server::start(|path| match path {
        "/ssb/redirect" => (
            "302 Found\r\nLocation: /r-t1?redir=%2Fssb%2Fredirect",
            String::new(),
        ),
        _ => (
            "200 OK",
            r#"{"api_token":"xoxc-one","team_id":"T1","enterprise_id":"E1","enterprise_api_token":"xoxc-all"}"#
                .into(),
        ),
    })
    .await;
    let session = sign_in(&server.url, "xoxd-a/b").await.unwrap();
    assert_eq!(session.token, "xoxc-all");
    assert_eq!(session.cookie, "xoxd-a%2Fb");
    assert_eq!(session.enterprise.as_deref(), Some("E1"));
    let workspace = session.workspace.unwrap();
    assert_eq!((&*workspace.id, &*workspace.token), ("T1", "xoxc-one"));
}

#[tokio::test]
async fn a_token_is_checked_with_one_request() {
    let refuse = r#"{"ok":false,"error":"invalid_auth"}"#;
    let server = Server::start(move |_| ("200 OK", refuse.into())).await;
    let error = sign_in_with_token(&server.url, "xoxc-1", "xoxd-1").await;
    let shown = error.unwrap_err().to_string();
    assert!(shown.contains("did not accept the token"), "{shown}");
    assert_eq!(server.asked(), 1);
}

fn client(server: &Server) -> Client {
    Client::new(Session {
        base_url: server.url.clone(),
        token: "xoxc-1".into(),
        ..Session::default()
    })
    .unwrap()
}

#[tokio::test]
async fn calls_wait_together_where_slack_asks_for_a_pause() {
    // Slack takes the next request after 2 seconds, and says so in both ways that it has.
    let start = Instant::now();
    let early = Arc::new(AtomicUsize::new(0));
    let count = early.clone();
    let server = Server::start(move |_| {
        if start.elapsed() > Duration::from_secs(2) {
            return ("200 OK", r#"{"ok":true}"#.into());
        }
        if count.fetch_add(1, Ordering::Relaxed).is_multiple_of(2) {
            return ("429 Too Many Requests\r\nRetry-After: 1", String::new());
        }
        let limited = r#"{"ok":false,"error":"ratelimited"}"#;
        ("200 OK\r\nRetry-After: 1", limited.into())
    })
    .await;
    let client = client(&server);
    let calls = (0..20).map(|_| client.call("a.b", &[]));
    let results = futures_util::future::join_all(calls).await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    // The first 20 do not know of the limit. Then one asks in each second, for all of them.
    let early = early.load(Ordering::Relaxed);
    assert!(early <= 22, "{early} requests while Slack wanted none");
}

#[tokio::test]
async fn a_long_pause_ends_at_once_and_nobody_asks_before_it_is_over() {
    let long = "429 Too Many Requests\r\nRetry-After: 600";
    let server = Server::start(move |_| (long, String::new())).await;
    let client = client(&server);
    for _ in 0..5 {
        let error = client.call("a.b", &[]).await.unwrap_err();
        assert_eq!(error, Error::Slack("ratelimited".into()));
    }
    assert_eq!(server.asked(), 1);
}

const COOKIE: &str =
    "200 OK\r\nSet-Cookie: x=1; path=/\r\nSet-Cookie: d=xoxd-a%2Fb; path=/; HttpOnly";

fn page(team: &str) -> String {
    format!(r#"{{"api_token":"xoxc-{team}","team_id":"{team}"}}"#)
}

/// Exchanges a link with one secret, `z-app-T0000ONE1-1-secret`.
async fn exchange(server: &Server) -> Result<magic::SignedIn, Error> {
    let link = Link::find("slack://T0000ONE1/magic-login/1-secret").unwrap();
    magic::exchange(&link, Some(&server.url)).await
}

#[tokio::test]
async fn a_link_signs_in_to_each_of_its_workspaces() {
    let second = Server::start(|_| ("200 OK", page("T0000TWO2"))).await;
    let url = second.url.clone();
    let server = Server::start(move |path| {
        if !path.starts_with("/api/auth.loginMagicBulk") {
            return ("200 OK", page("T0000ONE1"));
        }
        assert!(path.contains("ssb=1"), "{path}");
        let both = "magic_tokens=z-app-T0000ONE1-1-secret%2Cz-app-T0000TWO2-2-secret";
        assert!(path.contains(both), "{path}");
        let results = format!(
            r#"{{"ok":true,"token_results":{{
                "z-app-T0000ONE1-1-secret":{{"ok":true,"team":{{"url":"HERE/"}}}},
                "z-app-T0000TWO2-2-secret":{{"ok":true,"team":{{"url":"{url}/"}}}}}}}}"#
        );
        (COOKIE, results)
    })
    .await;
    let link = "slack://T0000ONE1/magic-login/1-secret/T0000TWO2/magic-login/2-secret";
    let link = Link::find(link).unwrap();
    let got = magic::exchange(&link, Some(&server.url)).await.unwrap();
    let got: Vec<_> = got
        .sessions
        .iter()
        .map(|s| (&*s.base_url, &*s.token, &*s.cookie))
        .collect();
    let cookie = "xoxd-a%2Fb";
    let expected = [
        (&*server.url, "xoxc-T0000ONE1", cookie),
        (&*second.url, "xoxc-T0000TWO2", cookie),
    ];
    assert_eq!(got, expected);
}

#[tokio::test]
async fn an_organization_gives_one_session_for_all_its_workspaces() {
    let server = Server::start(|path| {
        if !path.starts_with("/api/") {
            let page = r#"{"api_token":"xoxc-one","team_id":"T1","enterprise_id":"E1","enterprise_api_token":"xoxc-all"}"#;
            return ("200 OK", page.into());
        }
        let one = r#"{"ok":true,"team":{"url":"HERE/"}}"#;
        let results = format!(r#"{{"z-app-T1-1-a":{one},"z-app-T2-2-b":{one}}}"#);
        (COOKIE, format!(r#"{{"ok":true,"token_results":{results}}}"#))
    })
    .await;
    let link = "slack://login-v2?0.host=slack.com&0.tokens=z-app-T1-1-a_z-app-T2-2-b";
    let link = Link::find(link).unwrap();
    let got = magic::exchange(&link, Some(&server.url)).await.unwrap();
    assert_eq!(got.sessions.len(), 1);
    assert_eq!(got.sessions[0].token, "xoxc-all");
}

#[tokio::test]
async fn a_workspace_can_send_the_user_back_to_the_browser() {
    let cases = [
        ("HERE/sso", true),
        ("https://acme.slack.com/sso/saml/start", true),
        ("https://slack.com.evil.example/", false),
        ("file:///etc/passwd", false),
    ];
    for (next, opens) in cases {
        let answer = format!(
            r#"{{"ok":true,"token_results":{{"z-app-T0000ONE1-1-secret":{{"ok":true,"auth_redir":"{next}"}}}}}}"#
        );
        let server = Server::start(move |_| (COOKIE, answer.clone())).await;
        let got = exchange(&server).await;
        let next = next.replace("HERE", &server.url);
        let expected = opens.then_some(next);
        assert_eq!(got.ok().and_then(|got| got.browser), expected);
    }
}

#[tokio::test]
async fn a_link_that_fails_says_why_and_keeps_its_secret() {
    let results = |one: &str| {
        format!(r#"{{"ok":true,"token_results":{{"z-app-T0000ONE1-1-secret":{one}}}}}"#)
    };
    let team = r#"{"ok":true,"team":{"url":"HERE/"}}"#;
    let cases: [(&str, Reply, &str); 6] = [
        (
            "a link that was used",
            ("200 OK", results(r#"{"ok":false,"error":"invalid_token"}"#)),
            "one time only",
        ),
        (
            "no cookie",
            ("200 OK", results(team)),
            "Open the browser again",
        ),
        // The page for the workspace is the same text here, so it has no token.
        (
            "no token",
            (COOKIE, results(team)),
            "Open the browser again",
        ),
        (
            "too many sign-ins",
            ("429 Too Many Requests\r\nRetry-After: 9", String::new()),
            "asks for a pause",
        ),
        ("no answer", ("200 OK", "<html>".into()), "cannot"),
        (
            "a refusal",
            ("200 OK", r#"{"ok":false,"error":"ratelimited"}"#.into()),
            "asks for a pause",
        ),
    ];
    for (what, reply, text) in cases {
        let server = Server::start(move |_| reply.clone()).await;
        let shown = exchange(&server).await.unwrap_err().to_string();
        assert!(shown.contains(text), "{what}: {shown}");
        assert!(!shown.contains("1-secret"), "{what}: {shown}");
    }
    // Nobody listens there.
    let link = Link::find("slack://T0000ONE1/magic-login/1-secret").unwrap();
    let nobody = magic::exchange(&link, Some("http://127.0.0.1:9")).await;
    let shown = nobody.unwrap_err().to_string();
    assert!(!shown.contains("secret"), "{shown}");
    assert!(!format!("{link:?}").contains("secret"));
}

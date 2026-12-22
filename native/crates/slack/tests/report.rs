//! The report of problems must be safe to send to anybody, whatever a server answers.

use std::sync::{Arc, Mutex};

use taut_slack::client::{Client, Session, sign_in};
use taut_slack::model::Message;
use taut_slack::report;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: &str = "xoxc-11-22-abcdef";
const COOKIE: &str = "xoxd-abc%2Fdef";
const TEXT: &str = "meet Orpheus at the dino park";

#[tokio::test]
async fn no_secret_and_no_text_gets_into_the_report() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let answers = [
        format!(r#"{{"ok":false,"error":"{TOKEN}"}}"#),
        format!(r#"{{"ok":false,"error":"{COOKIE}"}}"#),
        format!(r#"{{"ok":false,"error":"{TEXT}"}}"#),
        r#"{"ok":false,"error":"U0ORPHEUS"}"#.to_owned(),
        format!("{TEXT} {TOKEN}"),
        r#"{"ok":false,"error":"channel_not_found"}"#.to_owned(),
        r#"{"ok":false,"error":"unknown_method"}"#.to_owned(),
        format!("<title>{TEXT}</title>{TOKEN}"),
    ];
    let answer = Arc::new(Mutex::new(String::new()));
    let shown = answer.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let _ = stream.read(&mut [0; 16 << 10]).await;
            let body = shown.lock().unwrap().clone();
            let size = body.len();
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\nConnection: close");
            let _ = stream
                .write_all(format!("{head}\r\n\r\n{body}").as_bytes())
                .await;
        }
    });
    let client = Client::new(Session {
        base_url: url.clone(),
        token: TOKEN.into(),
        cookie: COOKIE.into(),
        ..Session::default()
    })
    .unwrap();
    for body in answers {
        *answer.lock().unwrap() = body;
        let params = [("text", TEXT), ("channel", "C0ORPHEUS")];
        assert!(client.call("chat.postMessage", &params).await.is_err());
        // A plugin can ask for any name.
        for method in ["Orpheus", "meet.Orpheus", TEXT, "chat.postMessage"] {
            let asked = client.call_for_plugin(method, &params, true).await;
            assert!(asked.is_err());
        }
        assert!(sign_in(&url, COOKIE).await.is_err());
    }
    // A message without a time, and a file that is only a text.
    let odd = serde_json::json!([
        {"text": TEXT},
        {"ts": "1700000000.000100", "text": TEXT, "files": [TEXT]},
    ]);
    assert_eq!(Message::list_from_json(&odd).len(), 1);

    let problems = report::problems();
    let has = |what: &str, code: &str| problems.iter().any(|p| p.what == what && p.code == code);
    assert!(has("chat.postMessage", "channel_not_found"));
    assert!(has("chat.postMessage", "http_200"), "{problems:?}");
    assert!(has("sign_in", "page_without_token"));
    assert!(has("Message", "cannot_be_read") && has("File", "cannot_be_read"));
    let all = format!("{problems:?}").to_lowercase();
    for secret in ["xox", "abc", "orpheus", "dino", "meet"] {
        assert!(!all.contains(secret), "{secret} is in {all}");
    }
}

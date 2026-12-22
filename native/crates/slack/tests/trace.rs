//! A bug report on its way to Taut's server.

use std::sync::mpsc;
use std::time::Duration;

use taut_mock::{ME, Mock, Options};
use taut_slack::trace::{self, Element, Page, Report};
use taut_slack::{Client, Session};

const TEXT: &str = "meet Orpheus at the dino park";

fn send(report: &Report, server: &str, picture: Option<&[u8]>) -> Result<String, String> {
    let (tx, rx) = mpsc::channel();
    let picture = picture.map(<[u8]>::to_vec);
    let report = report.clone();
    report.send(server.to_owned(), trace::key(), picture, move |end| {
        tx.send(end).unwrap()
    });
    rx.recv_timeout(Duration::from_secs(20)).unwrap()
}

#[test]
fn a_report_brings_what_just_happened_and_no_message() {
    let mock = Mock::start(&Options {
        messages: 50,
        chatter: false,
        ..Options::default()
    })
    .unwrap();
    let session = Session {
        base_url: mock.url(),
        token: Mock::token(ME),
        cookie: Mock::cookie(ME),
        ..Session::default()
    };
    let client = Client::new(session).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let params = [("channel", "C0001GENERAL"), ("text", TEXT)];
        client.call("chat.postMessage", &params).await.unwrap();
        let params = [("channel", "C0ORPHEUS")];
        client
            .call("conversations.info", &params)
            .await
            .unwrap_err();
    });
    trace::page(Page {
        view: "channel",
        conversation: Some("public"),
        pane: None,
    });
    let mut report = Report::new();
    report.describe("  The list jumps.\n");
    report.element = Some(Element {
        role: "button".into(),
        name: "Send".into(),
        bounds: [1.0, 2.0, 3.0, 4.0],
        window: [800.0, 600.0],
        more: Vec::new(),
    });
    let server = trace::server(Some(&client));
    assert_eq!(
        server,
        mock.url(),
        "a test workspace never reports to the real server"
    );
    // It goes again after a failure, and the server has it once.
    let id = send(&report, &server, Some(b"\x89PNG")).unwrap();
    assert_eq!(send(&report, &server, Some(b"\x89PNG")).unwrap(), id);
    let came = mock.reports();
    let [(report_json, picture)] = came.as_slice() else {
        panic!("{} reports", came.len());
    };
    assert_eq!(picture, b"\x89PNG");
    assert_eq!(report_json["description"], "The list jumps.");
    assert_eq!(report_json["page"]["view"], "channel");
    assert_eq!(report_json["element"]["bounds"][3], 4.0);
    assert_eq!(report_json["screenshot"], true);

    let entries = report_json["context"]["entries"].as_array().unwrap();
    let request = |method: &str| {
        let mut all = entries.iter();
        all.find(|e| e["kind"] == "request" && e["method"] == method)
            .unwrap()
    };
    assert_eq!(request("chat.postMessage")["status"], 200);
    assert_eq!(request("conversations.info")["code"], "channel_not_found");
    let written = report_json.to_string();
    let (token, cookie) = (Mock::token(ME), Mock::cookie(ME));
    for secret in [TEXT, "C0001GENERAL", "C0ORPHEUS", &token, &cookie] {
        assert!(!written.contains(secret), "{secret} is in {written}");
    }

    let refused = send(&report, "http://127.0.0.1:1", None);
    assert_eq!(
        refused.unwrap_err(),
        "No connection to Taut Native's server"
    );
}

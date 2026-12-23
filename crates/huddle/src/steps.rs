//! What a call does, step by step, for the log of the app.
//!
//! Every frame of the signaling socket is a step, in both directions, and so is each thing that a
//! call decides or learns. A password never gets into one. The app can have one observer, which
//! hears about all calls.

use std::{
    fmt::{Display, Write as _},
    sync::OnceLock,
};

use prost::Message as _;

use crate::signal::{Frame, Kind};

static OBSERVER: OnceLock<fn(&Step)> = OnceLock::new();
const HIDDEN: &str = "[hidden]";

/// Where a step comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    /// We sent this frame.
    Sent,
    /// The server sent this frame.
    Received,
    /// Anything else.
    Inside,
}

pub struct Step {
    pub way: Way,
    /// The kind of the frame, or what happened.
    pub what: String,
    /// Our own ID in the call. A shared screen has another one.
    pub attendee: String,
    /// Which connection of the call it is, from 1.
    pub connection: u32,
    pub details: Vec<(&'static str, String)>,
}

/// Names who hears about each step from now on. It runs on the thread of the call, so it must
/// return quickly. Only the first one counts.
pub fn observe(observer: fn(&Step)) {
    // A second one would hear the same.
    let _ = OBSERVER.set(observer);
}

/// Tells the steps of one connection.
#[derive(Clone)]
pub(crate) struct Steps {
    pub attendee: String,
    pub connection: u32,
}

impl Steps {
    fn tell(&self, way: Way, what: String, details: Vec<(&'static str, String)>) {
        if let Some(observer) = OBSERVER.get() {
            observer(&Step {
                way,
                what,
                attendee: self.attendee.clone(),
                connection: self.connection,
                details,
            });
        }
    }

    pub fn step(&self, what: &str, details: &[(&'static str, &dyn Display)]) {
        if OBSERVER.get().is_some() {
            let details = details.iter().map(|(key, value)| (*key, value.to_string()));
            self.tell(Way::Inside, what.to_owned(), details.collect());
        }
    }

    /// Tells about a frame. `bytes` is the message that it came from or went into.
    pub fn frame(&self, way: Way, frame: &Frame, bytes: &[u8]) {
        if OBSERVER.get().is_none() {
            return;
        }
        let kind = Kind::try_from(frame.kind);
        let what = kind.map_or_else(|_| frame.kind.to_string(), |kind| format!("{kind:?}"));
        self.tell(way, what, details(frame, bytes));
    }

    /// Tells about a message that is no frame.
    pub fn unreadable(&self, bytes: &[u8]) {
        let start = hex(&bytes[..bytes.len().min(8)]);
        self.step(
            "unreadable message",
            &[("bytes", &bytes.len()), ("start", &start)],
        );
    }
}

fn details(frame: &Frame, bytes: &[u8]) -> Vec<(&'static str, String)> {
    let mut frame = frame.clone();
    let mut details = vec![("bytes", bytes.len().to_string())];
    // Newer servers can say more than this client understands.
    let unknown = bytes.len().saturating_sub(1 + frame.encoded_len());
    if unknown > 0 {
        details.push(("unknown_bytes", unknown.to_string()));
    }
    let secret = matches!(
        Kind::try_from(frame.kind),
        Ok(Kind::JoinAck | Kind::Subscribe | Kind::SubscribeAck)
    );
    if unknown > 0 && !secret {
        details.push(("raw", hex(bytes)));
    }
    if let Some(turn) = frame.join_ack.as_mut().and_then(|ack| ack.turn.as_mut()) {
        turn.username = turn.username.take().map(|_| HIDDEN.to_owned());
        turn.password = turn.password.take().map(|_| HIDDEN.to_owned());
    }
    let offer = frame.subscribe.as_mut().and_then(|it| it.offer.take());
    let answer = frame.subscribe_ack.as_mut().and_then(|it| it.answer.take());
    if let Some(sdp) = offer.or(answer) {
        details.push(("sdp", without_password(&sdp)));
    }
    details.push(("frame", present(&format!("{frame:?}"))));
    details
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        // Writing to a string cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn without_password(sdp: &str) -> String {
    let mut out = String::with_capacity(sdp.len());
    for line in sdp.lines() {
        let password = "a=ice-pwd:";
        if line.starts_with(password) {
            out.push_str(password);
            out.push_str(HIDDEN);
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    out
}

/// Leaves out the fields that are not there, which are most of them.
fn present(debug: &str) -> String {
    const NONE: &str = ": None";
    let mut out = String::with_capacity(debug.len());
    let mut rest = debug;
    while let Some(at) = rest.find(NONE) {
        let name = rest[..at].rfind(' ').map_or(0, |space| space + 1);
        out.push_str(&rest[..name]);
        rest = &rest[at + NONE.len()..];
        rest = rest.strip_prefix(", ").unwrap_or(rest);
    }
    out.push_str(rest);
    out.replace(",  }", " }")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal;

    fn told(frame: &Frame) -> String {
        format!("{:?}", details(frame, &frame.encode_frame()))
    }

    #[test]
    fn a_step_holds_the_whole_frame_but_no_password() {
        let ack = Frame {
            join_ack: Some(signal::JoinAck {
                turn: Some(signal::Turn {
                    username: Some("relay-user".into()),
                    password: Some("relay-pass".into()),
                    ttl: Some(300),
                    uris: vec!["turn:example.org:3478".into()],
                }),
                video_subscription_limit: Some(25),
            }),
            ..Frame::new(Kind::JoinAck)
        };
        let text = told(&ack);
        assert!(text.contains("turn:example.org:3478") && text.contains("Some(25)"));
        assert!(!text.contains("relay-"), "{text}");
        assert!(!text.contains("None"), "{text}");

        let subscribe = Frame {
            subscribe: Some(signal::Subscribe {
                receive: vec![0, 211],
                offer: Some("v=0\r\na=ice-pwd:confidential\r\na=mid:0\r\n".into()),
                ..Default::default()
            }),
            ..Frame::new(Kind::Subscribe)
        };
        let text = told(&subscribe);
        assert!(text.contains("[0, 211]") && text.contains("a=mid:0"));
        assert!(!text.contains("confidential"), "{text}");
    }

    #[test]
    fn a_step_counts_what_this_client_does_not_understand() {
        let frame = Frame::new(Kind::Notification);
        let mut bytes = frame.encode_frame();
        // Field 100 with the number 7.
        bytes.extend([0xa0, 0x06, 0x07]);
        let read = Frame::decode_frame(&bytes).unwrap();
        let details = details(&read, &bytes);
        assert!(details.contains(&("unknown_bytes", "3".into())));
        assert!(
            details
                .iter()
                .any(|(key, value)| *key == "raw" && value.ends_with("a00607"))
        );
    }
}

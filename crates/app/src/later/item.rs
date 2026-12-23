//! One thing that the user keeps: a message, a file, an item of a list, or a note of their own.

use std::sync::Arc;

use serde_json::Value;
use taut_slack::body::{self, Body, Inline, Style};
use taut_slack::model::{File, Message};
use taut_slack::{Id, Ts};

use crate::state::State;
use crate::{cards, lists, times};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    Todo,
    Done,
    /// Kept without anything to do.
    Saved,
}

#[derive(Clone)]
pub enum What {
    Message(Option<Arc<Message>>),
    File(Option<Arc<File>>),
    /// An item of a list.
    Record,
    Note(Body),
}

#[derive(Clone)]
pub struct Item {
    /// Slack's name for what it is.
    pub kind: String,
    /// The conversation, the file, the list or the note.
    pub id: Id,
    /// The time of the message or the ID of the item in its list.
    pub ts: String,
    /// The part of a canvas, or the column of a list.
    pub detail: String,
    pub what: What,
    pub kept: Kept,
    /// Unix seconds, as all the times here.
    pub due: i64,
    pub created: i64,
    pub completed: i64,
    /// Slack deleted what it was about.
    pub gone: bool,
}

impl Item {
    pub fn from_json(value: &Value) -> Option<Self> {
        let words = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let number = |key: &str| value[key].as_i64().unwrap_or(0);
        let kind = words("item_type");
        let what = match kind.as_str() {
            "message" => What::Message(None),
            "file" | "canvas_section" => What::File(None),
            "list_record" | "list_record_field" => What::Record,
            "reminder" => What::Note(note(&value["description"])),
            _ => return None,
        };
        let completed = number("date_completed");
        let kept = match value["todo_state"].as_str() {
            Some("to_do") => Kept::Todo,
            Some("completed") => Kept::Done,
            _ if completed > 0 => Kept::Done,
            _ => Kept::Saved,
        };
        Some(Self {
            id: Id::new(value["item_id"].as_str()?),
            ts: words("ts"),
            detail: words("item_detail"),
            kind,
            what,
            kept,
            due: number("date_due"),
            created: number("date_created"),
            completed,
            gone: value["is_tombstoned"] == true,
        })
    }

    pub fn key(&self) -> String {
        let parts = [&*self.id, &self.ts, &self.detail];
        let parts: Vec<&str> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join("-")
    }

    /// What tells Slack which one it is.
    pub fn names(&self) -> Vec<(&'static str, String)> {
        let mut out = vec![
            ("item_type", self.kind.clone()),
            ("item_id", self.id.to_string()),
        ];
        if !self.ts.is_empty() {
            out.push(("ts", self.ts.clone()));
        }
        if !self.detail.is_empty() {
            out.push(("item_detail", self.detail.clone()));
        }
        out
    }

    /// When it reminds the user. A to-do without a reminder is due when the user made it.
    pub fn reminds(&self) -> Option<i64> {
        (self.due > 1 && self.due != self.created).then_some(self.due)
    }

    pub fn is_late(&self) -> bool {
        self.kept == Kept::Todo && self.reminds().is_some_and(|due| due <= times::now())
    }

    /// The conversation and the time of a message.
    pub fn place(&self) -> Option<(Id, Ts)> {
        matches!(self.what, What::Message(_))
            .then(|| Some((self.id.clone(), Ts::parse(&self.ts)?)))?
    }

    /// What a row says, in parts that `body::run` draws.
    pub fn words(&self, s: &State, lines: usize) -> Vec<Inline> {
        let plain = |words: String| vec![Inline::Text(words, Style::default())];
        match &self.what {
            What::Message(Some(message)) => {
                let mut out = cards::first_lines(s, &message.body, lines);
                // As in Slack, the list shows what others wrote without its formats.
                for item in &mut out {
                    match item {
                        Inline::Text(_, style)
                        | Inline::Link { style, .. }
                        | Inline::User(_, style)
                        | Inline::Channel { style, .. }
                        | Inline::Message { style, .. } => *style = Style::default(),
                        _ => {}
                    }
                }
                if out.is_empty() {
                    out = plain(cards::words(s, message));
                }
                out
            }
            What::Message(None) => plain(String::new()),
            What::File(file) => plain(
                file.as_ref()
                    .map_or_else(String::new, |file| file.label().to_owned()),
            ),
            What::Record => {
                let (name, _) = lists::peek(s, &self.id, &self.ts, &self.detail);
                plain(if name.is_empty() && lists::is_here(s, &self.id) {
                    "Untitled item".to_owned()
                } else {
                    name
                })
            }
            What::Note(content) => {
                let out = cards::first_lines(s, content, lines);
                if out.is_empty() {
                    return plain("Untitled to-do".to_owned());
                }
                out
            }
        }
    }

    /// What a row says when Slack deleted what it was about.
    pub fn gone_words(&self) -> Option<&'static str> {
        if !self.gone {
            return None;
        }
        Some(match self.kind.as_str() {
            "message" => "This message was deleted",
            "file" => "This file was deleted",
            "canvas_section" => "This canvas was deleted",
            _ => "This list item was deleted",
        })
    }
}

/// Slack sends what the user wrote as blocks, or as text from old clients.
fn note(description: &Value) -> Body {
    match description {
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(blocks) if blocks.is_array() => body::parse(&blocks, ""),
            _ => body::mrkdwn(text),
        },
        blocks => body::parse(blocks, ""),
    }
}

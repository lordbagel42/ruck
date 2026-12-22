//! Messages in a list that is not their conversation: pins, search results and the like.

use std::sync::Arc;

use rune::{El, col};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::model::Message;

use crate::icons::Icon;
use crate::state::State;
use crate::{search, ui};

/// What a list waits for.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Load {
    #[default]
    Never,
    Now,
    Failed(String),
    Done,
}

impl Load {
    /// What to show in place of an empty list. `None` where the list is loaded and has something.
    pub fn view(&self, empty: bool, icon: Icon, title: &str, detail: &str) -> Option<El> {
        match self {
            Self::Failed(error) => Some(ui::notice(Icon::Offline, "This did not load", error)),
            _ if !empty => None,
            Self::Never | Self::Now => Some(ui::loading("Loading")),
            Self::Done => Some(ui::notice(icon, title, detail)),
        }
    }
}

pub struct Card {
    pub channel: Id,
    pub message: Arc<Message>,
}

#[derive(Default)]
pub struct List {
    pub load: Load,
    pub cards: Vec<Card>,
}

impl List {
    pub fn loading() -> Self {
        Self {
            load: Load::Now,
            cards: Vec::new(),
        }
    }

    pub fn land(&mut self, result: Result<Vec<Card>, String>) {
        match result {
            Ok(cards) => {
                self.cards = cards;
                self.load = Load::Done;
            }
            Err(error) => self.load = Load::Failed(error),
        }
    }
}

/// The messages in an answer of `pins.list`.
pub fn pinned(channel: &Id, found: &Value) -> Vec<Card> {
    let items = found["items"].as_array().into_iter().flatten();
    items
        .filter_map(|item| Message::from_json(&item["message"]))
        .map(|message| Card {
            channel: channel.clone(),
            message: Arc::new(message),
        })
        .collect()
}

pub fn view(s: &State, list: &List, icon: Icon, title: &str, detail: &str) -> El {
    if let Some(notice) = list.load.view(list.cards.is_empty(), icon, title, detail) {
        return notice;
    }
    col().w_full().px(20.0).gap(12.0).children(
        list.cards
            .iter()
            .map(|card| search::card(s, &card.channel, "", &card.message)),
    )
}

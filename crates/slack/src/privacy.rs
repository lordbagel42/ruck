//! What the user lets Ruck note about itself, and where that may go.
//!
//! A [`Level`] says it for everything at once, and the user can change each [`Topic`] on its own.
//! [`allow`] puts the choice into effect. What a topic may not note is never written, not even to
//! the memory.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{otel, trace};

/// Where something may go.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Share {
    /// Ruck does not note it.
    Never,
    /// It stays in the memory, and goes out only with a bug report that the user sends.
    Reports,
    /// It also goes to Ruck's server by itself.
    Always,
}

/// The choice for everything at once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    Nothing,
    Reports,
    #[default]
    Basic,
    Everything,
}

macro_rules! topics {
    ($($topic:ident $id:literal $basic:ident,)*) => {
        /// A kind of thing that Ruck can note.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Topic { $($topic),* }

        impl Topic {
            pub const ALL: &[Self] = &[$(Self::$topic),*];

            /// Its name in the settings file.
            pub fn id(self) -> &'static str {
                match self { $(Self::$topic => $id),* }
            }

            /// What [`Level::Basic`] says about it.
            const fn basic(self) -> Share {
                match self { $(Self::$topic => Share::$basic),* }
            }
        }

        /// What [`allow`] put into effect. Until then nothing goes out by itself.
        static NOW: [AtomicU8; Topic::ALL.len()] =
            [const { AtomicU8::new(Share::Reports as u8) }; Topic::ALL.len()];
    };
}

// What a person does in the app goes out by itself only when they ask for that.
topics! {
    Errors "errors" Always,
    Refusals "refusals" Always,
    Requests "requests" Always,
    Connection "connection" Always,
    Speed "speed" Always,
    Counts "counts" Always,
    Pages "pages" Always,
    Dialogs "dialogs" Reports,
    Window "window" Reports,
    Clicks "clicks" Reports,
    Shortcuts "shortcuts" Reports,
    Keys "keys" Reports,
    Notifications "notifications" Reports,
    Downloads "downloads" Reports,
    Huddles "huddles" Reports,
    Media "media" Reports,
}

impl Topic {
    /// What the user lets Ruck do with it now.
    pub fn share(self) -> Share {
        match NOW[self as usize].load(Ordering::Relaxed) {
            0 => Share::Never,
            1 => Share::Reports,
            _ => Share::Always,
        }
    }

    pub fn is_noted(self) -> bool {
        self.share() != Share::Never
    }
}

/// How many seconds a bug report can look back.
pub const SPANS: [u32; 4] = [30, 120, 300, 600];

static SECONDS: AtomicU32 = AtomicU32::new(SPANS[1]);

/// How far back a bug report looks.
pub fn recent() -> Duration {
    Duration::from_secs(SECONDS.load(Ordering::Relaxed).into())
}

/// Whether anything goes out by itself.
pub(crate) fn shares() -> bool {
    Topic::ALL.iter().any(|it| it.share() == Share::Always)
}

/// The user's whole choice, as the settings file has it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Privacy {
    pub level: Level,
    /// The topics that differ from the level, by [`Topic::id`]. A topic that is new in a later
    /// version is not here, so it follows the level that the user chose.
    topics: BTreeMap<String, Share>,
    traces: Option<bool>,
    contents: Option<bool>,
    layout: Option<bool>,
    /// Whether a bug report starts with the picture of the window.
    pub picture: bool,
    /// How far back a bug report looks, in seconds.
    pub seconds: u32,
}

impl Default for Privacy {
    fn default() -> Self {
        Self::of(Level::default())
    }
}

impl Privacy {
    pub fn of(level: Level) -> Self {
        Self {
            level,
            topics: BTreeMap::new(),
            traces: None,
            contents: None,
            layout: None,
            picture: false,
            seconds: SPANS[1],
        }
    }

    /// Goes back to what a level says. How a bug report looks is no part of it.
    pub fn choose(&mut self, level: Level) {
        *self = Self {
            picture: self.picture,
            seconds: self.seconds,
            ..Self::of(level)
        };
    }

    /// Whether the user changed something that the level says.
    pub fn is_custom(&self) -> bool {
        let own = [self.traces, self.contents, self.layout];
        !self.topics.is_empty() || own.iter().any(Option::is_some)
    }

    pub fn share(&self, topic: Topic) -> Share {
        let own = self.topics.get(topic.id()).copied();
        own.unwrap_or_else(|| self.level.share(topic))
    }

    pub fn set(&mut self, topic: Topic, share: Share) {
        if share == self.level.share(topic) {
            self.topics.remove(topic.id());
        } else {
            self.topics.insert(topic.id().to_owned(), share);
        }
    }

    /// Whether a device that Ruck's server trusts sends its traces.
    pub fn traces(&self) -> bool {
        self.traces.unwrap_or(self.level.has_traces())
    }

    pub fn set_traces(&mut self, on: bool) {
        self.traces = (on != self.level.has_traces()).then_some(on);
    }

    /// Whether the traces hold what people wrote and who they are.
    pub fn contents(&self) -> bool {
        self.contents.unwrap_or(self.level.has_traces())
    }

    pub fn set_contents(&mut self, on: bool) {
        self.contents = (on != self.level.has_traces()).then_some(on);
    }

    /// Whether a bug report has the places of all parts of the window.
    pub fn layout(&self) -> bool {
        self.layout.unwrap_or(self.level != Level::Nothing)
    }

    pub fn set_layout(&mut self, on: bool) {
        self.layout = (on != (self.level != Level::Nothing)).then_some(on);
    }

    /// Whether this lets out all that an app from before these settings sends, when it is on.
    pub fn covers_older(&self) -> bool {
        let sent = |it: &&Topic| it.basic() == Share::Always;
        let mut sent = Topic::ALL.iter().filter(sent);
        self.traces() && self.contents() && sent.all(|it| self.share(*it) == Share::Always)
    }
}

impl Level {
    pub fn share(self, topic: Topic) -> Share {
        match self {
            Self::Nothing => Share::Never,
            Self::Reports => Share::Reports,
            Self::Basic => topic.basic(),
            Self::Everything => Share::Always,
        }
    }

    fn has_traces(self) -> bool {
        matches!(self, Self::Basic | Self::Everything)
    }
}

/// Puts the user's choice into effect. What they no longer allow is deleted from the memory and
/// from what waits on the disk.
pub fn allow(privacy: &Privacy) {
    let mut less = false;
    for topic in Topic::ALL {
        let share = privacy.share(*topic);
        let before = topic.share();
        NOW[*topic as usize].store(share as u8, Ordering::Relaxed);
        less |= share < before;
    }
    SECONDS.store(privacy.seconds, Ordering::Relaxed);
    if less {
        trace::forget();
    }
    otel::allow(privacy.traces(), privacy.contents(), less);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_choice_stays_beside_its_level() {
        let mut privacy = Privacy::default();
        assert_eq!(privacy.share(Topic::Errors), Share::Always);
        assert_eq!(privacy.share(Topic::Clicks), Share::Reports);
        assert!(privacy.covers_older() && !privacy.is_custom());

        privacy.set(Topic::Errors, Share::Never);
        assert_eq!(privacy.share(Topic::Errors), Share::Never);
        assert!(privacy.is_custom() && !privacy.covers_older());
        // The same as the level says is no change.
        privacy.set(Topic::Errors, Share::Always);
        assert!(!privacy.is_custom());

        privacy.set(Topic::Clicks, Share::Always);
        privacy.set_contents(false);
        privacy.picture = true;
        privacy.choose(Level::Nothing);
        assert!(!privacy.is_custom() && privacy.picture);
        assert!(!privacy.traces() && !privacy.contents() && !privacy.layout());
        let noted = |it: &&Topic| privacy.share(**it) != Share::Never;
        assert_eq!(Topic::ALL.iter().find(noted), None);
    }

    /// The file can come from a later version that knows more topics.
    #[test]
    fn an_unknown_topic_does_not_break_the_file() {
        let file = r#"{"level":"reports","topics":{"later":"always","keys":"never"}}"#;
        let privacy: Privacy = serde_json::from_str(file).unwrap();
        assert_eq!(privacy.share(Topic::Keys), Share::Never);
        assert_eq!(privacy.share(Topic::Errors), Share::Reports);
        let written = serde_json::to_string(&privacy).unwrap();
        assert!(written.contains(r#""later":"always""#), "{written}");
    }
}

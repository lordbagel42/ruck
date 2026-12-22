//! What plugins and profiles make of a message: its author, its text and its marks.
//!
//! Plugins run here, once for each change of a message, and never while a frame is drawn.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{El, SurfaceFit, el, text};
use rustc_hash::FxHashMap;
use taut_plugins::rules::{LinkRule, TextRule};
use taut_plugins::{Decoration, Tag};
use taut_slack::body::{self, Body};
use taut_slack::model::Message;
use taut_slack::{Id, Ts};

use crate::state::State;
use crate::{theme, ui};

/// How many answers to keep. A channel shows far fewer at once.
const MAX_LOOKS: usize = 6000;

pub enum Face {
    User(Id),
    Url(String),
    Emoji(String),
    /// A square with this letter.
    Letter(String),
}

pub struct Look {
    pub decoration: Decoration,
    pub name: Rc<str>,
    pub face: Face,
    /// Whose profile the name opens.
    pub user: Option<Id>,
    pub is_app: bool,
    pub status: Option<(String, String)>,
    pub tags: Vec<Tag>,
    /// The content where a plugin replaced the text.
    pub body: Option<Body>,
}

type Known = FxHashMap<(Id, Ts), (u64, Rc<Look>)>;

#[derive(Default)]
pub struct Cache {
    version: (u64, u64),
    looks: Known,
}

#[derive(Default)]
pub struct Rules {
    epoch: Option<u64>,
    pub text: Vec<TextRule>,
    pub links: Vec<LinkRule>,
}

impl Rules {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.links.is_empty()
    }
}

/// The text and link rules of the plugins that run now.
pub fn rules(s: &State) -> Rc<Rules> {
    let epoch = s.plugins.epoch();
    let known = s.messages.rules.borrow().clone();
    if known.epoch == Some(epoch) {
        return known;
    }
    let rules = Rc::new(Rules {
        epoch: Some(epoch),
        text: s.plugins.text_rules(),
        links: s.plugins.link_rules(),
    });
    s.messages.rules.replace(rules.clone());
    rules
}

pub fn get(s: &State, channel: &Id, message: &Message) -> Rc<Look> {
    let version = s.look();
    let key = (channel.clone(), message.ts);
    let cache: &RefCell<Cache> = &s.messages.looks;
    {
        let mut cache = cache.borrow_mut();
        if cache.version != version || cache.looks.len() > MAX_LOOKS {
            cache.version = version;
            cache.looks.clear();
        }
        if let Some((revision, look)) = cache.looks.get(&key)
            && *revision == message.revision
        {
            return look.clone();
        }
    }
    let look = Rc::new(build(s, channel, message));
    let entry = (message.revision, look.clone());
    cache.borrow_mut().looks.insert(key, entry);
    look
}

fn build(s: &State, channel: &Id, message: &Message) -> Look {
    let mut decoration = s.plugins.decorate(channel, message);
    let body = s
        .plugins
        .message_text(channel, message)
        .map(|text| body::mrkdwn(&text));
    let user = decoration.user.clone().or_else(|| message.user.clone());
    let profile = user.as_ref().and_then(|id| s.store().user(id).cloned());
    let is_bot = message.bot_id.is_some() || message.subtype.as_deref() == Some("bot_message");
    let slackbot = message
        .user
        .as_ref()
        .is_some_and(|user| &**user == "USLACKBOT");
    let is_app = !slackbot && (is_bot || profile.as_ref().is_some_and(|user| user.is_bot));
    // A bot may post under any name and picture, but a person may not.
    let given = |own: &Option<String>| own.clone().filter(|_| is_bot && decoration.user.is_none());
    let name: Rc<str> = if let Some(name) = decoration.name.take() {
        Rc::from(name)
    } else if let Some(name) = given(&message.username) {
        Rc::from(name)
    } else if let Some(user) = &user {
        s.user_name(user)
    } else {
        Rc::from(message.app_name.as_deref().unwrap_or("App"))
    };
    let face = if let Some(url) = given(&message.icon_url) {
        Face::Url(url)
    } else if let Some(emoji) = given(&message.icon_emoji) {
        Face::Emoji(emoji)
    } else if let Some(user) = &user {
        Face::User(user.clone())
    } else {
        Face::Letter(name.chars().next().unwrap_or('?').to_uppercase().collect())
    };
    let mut tags = profile
        .as_ref()
        .map(|user| s.plugins.member_tags(user))
        .unwrap_or_default();
    tags.append(&mut decoration.tags);
    Look {
        status: profile
            .filter(|user| !user.status_emoji.is_empty() && !is_bot)
            .map(|user| (user.status_emoji.clone(), user.status_text.clone())),
        decoration,
        name,
        face,
        user: user.filter(|user| !user.is_empty()),
        is_app,
        tags,
        body,
    }
}

impl Look {
    /// Whether two messages show as one block, as far as the author goes.
    pub fn same_author(&self, other: &Self) -> bool {
        self.user == other.user && self.name == other.name
    }

    /// The author's picture, with who else had a part in the message on its corner.
    pub fn avatar(&self, s: &State, size: f32) -> El {
        let face = self.face(s, size);
        let Some(badge) = &self.decoration.badge else {
            return face;
        };
        let small = size * 0.45;
        let picture = match (&badge.image, &badge.user) {
            (Some(url), _) => super::files::square(s, url, small, 4.0),
            (None, user) => {
                let user = user.as_ref().and_then(|id| s.store().user(id).cloned());
                ui::avatar(&s.pictures, user.as_deref(), small)
            }
        };
        el().size(size, size).child(face).child(
            el().pin(None, None, Some(-4.0), Some(-4.0))
                .padding(1.5)
                .radius(5.0)
                .fill(theme::bg())
                .child(picture)
                .help(badge.label.clone()),
        )
    }

    fn face(&self, s: &State, size: f32) -> El {
        match &self.face {
            Face::User(user) => {
                let user = s.store().user(user).cloned();
                ui::avatar(&s.pictures, user.as_deref(), size)
            }
            Face::Url(url) => {
                let square = el()
                    .size(size, size)
                    .radius(size * 0.22)
                    .fill(theme::raised());
                match s.pictures.get(url) {
                    Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
                    None => square,
                }
            }
            Face::Emoji(name) => {
                el().size(size, size)
                    .center()
                    .child(super::body::emoji(s, name, size * 0.86))
            }
            Face::Letter(letter) => el()
                .size(size, size)
                .center()
                .radius(size * 0.22)
                .fill(theme::selected())
                .child(text(letter.clone()).font(theme::NAME).color(theme::text())),
        }
    }
}

/// A small label beside a name.
pub fn tag(tag: &Tag) -> El {
    let color = tag.color.as_deref().and_then(theme::color);
    let mut style = theme::SMALL;
    if tag.chip {
        style = theme::BADGE;
    }
    let label = text(tag.text.clone()).font(style);
    let mut out = if tag.chip {
        el().h(14.0)
            .px(3.0)
            .center()
            .radius(2.0)
            .fill(color.unwrap_or(theme::surface()))
            .child(label.color(if color.is_some() {
                theme::text()
            } else {
                theme::muted()
            }))
    } else {
        el().child(label.color(color.unwrap_or(theme::muted())))
    };
    if let Some(help) = &tag.help {
        out = out.help(help.clone());
    }
    out
}

//! Message content: Slack's Block Kit, rich text and mrkdwn, parsed once into one small tree.
//!
//! Parsing runs on the network threads. The UI only walks the result.

use std::ops::Range;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::emoji;
use crate::id::{Id, Ts};

/// The addresses that a message links to, in its order.
pub fn links(content: &[Block]) -> Vec<&str> {
    let paragraphs = content.iter().flat_map(|block| match block {
        Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => {
            std::slice::from_ref(items)
        }
        Block::List { items, .. } => items,
        _ => &[],
    });
    let links = paragraphs.flatten().filter_map(|item| match item {
        Inline::Link { url, .. } | Inline::Message { url, .. } if url.starts_with("http") => {
            Some(url.as_str())
        }
        _ => None,
    });
    links.collect()
}

/// Text style bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Style(pub u8);

impl Style {
    pub const BOLD: Self = Self(1);
    pub const ITALIC: Self = Self(2);
    pub const STRIKE: Self = Self(4);
    pub const CODE: Self = Self(8);
    pub const UNDERLINE: Self = Self(16);

    pub fn has(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    pub fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    fn from_json(value: &Value) -> Self {
        let on = |name: &str| value[name].as_bool().unwrap_or(false);
        let mut style = Self::default();
        for (name, bit) in STYLES {
            if on(name) {
                style = style.with(bit);
            }
        }
        style
    }
}

/// Slack's names for the styles.
const STYLES: [(&str, Style); 5] = [
    ("bold", Style::BOLD),
    ("italic", Style::ITALIC),
    ("strike", Style::STRIKE),
    ("code", Style::CODE),
    ("underline", Style::UNDERLINE),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Broadcast {
    Here,
    Channel,
    Everyone,
}

impl Broadcast {
    pub fn name(self) -> &'static str {
        match self {
            Self::Here => "here",
            Self::Channel => "channel",
            Self::Everyone => "everyone",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        match name {
            "here" => Some(Self::Here),
            "channel" => Some(Self::Channel),
            "everyone" => Some(Self::Everyone),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Inline {
    Text(String, Style),
    Link {
        url: String,
        label: Option<String>,
        style: Style,
    },
    User(Id, Style),
    Channel {
        id: Id,
        name: Option<String>,
        style: Style,
    },
    Usergroup {
        id: Id,
        handle: Option<String>,
    },
    Broadcast(Broadcast),
    /// A shortcode without colons, with its skin tone as `name::skin-tone-2`.
    Emoji(String),
    /// An emoji with the picture Slack sent for it, which can belong to another workspace.
    EmojiPicture {
        name: String,
        url: String,
    },
    /// Unix seconds, Slack's date format and the fallback text.
    Date {
        secs: i64,
        format: String,
        fallback: String,
    },
    /// What a step of a workflow puts in when it runs: its reference, and Slack's type for it.
    Token {
        id: String,
        kind: String,
    },
    /// A link to a message, which shows as who wrote it and where.
    Message {
        channel: Id,
        ts: Ts,
        root: Option<Ts>,
        /// Slack leaves it out where the app that wrote the link did not say.
        url: String,
        style: Style,
    },
    /// A canvas by its title, which Slack leaves to the client.
    Canvas(Id, Style),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    pub url: String,
    pub alt: String,
    pub width: u32,
    pub height: u32,
}

/// Something in an app's block that the user can press or fill in.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Control {
    /// The ID of its block.
    pub block: String,
    /// The element as the app wrote it. The app gets most of it back.
    pub json: Value,
    /// The app only hears about it when the user sends the window.
    #[serde(default)]
    pub quiet: bool,
}

impl Control {
    fn parse(block: &Value, element: &Value) -> Option<Self> {
        let known = [
            "button",
            "workflow_button",
            "overflow",
            "static_select",
            "external_select",
            "users_select",
            "conversations_select",
            "channels_select",
            "multi_static_select",
            "multi_external_select",
            "multi_users_select",
            "multi_conversations_select",
            "multi_channels_select",
            "datepicker",
            "timepicker",
            "datetimepicker",
            "checkboxes",
            "radio_buttons",
            "plain_text_input",
            "rich_text_input",
            "email_text_input",
            "number_input",
            "url_text_input",
            "file_input",
        ];
        known.contains(&str_of(element, "type")).then(|| Self {
            block: str_of(block, "block_id").to_owned(),
            json: element.clone(),
            quiet: str_of(block, "type") == "input" && block["dispatch_action"] != true,
        })
    }

    /// The controls that apps put in attachments before there were blocks, as elements of a block.
    /// `legacy` keeps what the app must get back.
    pub fn of_attachment(attachment: &Value) -> Vec<Self> {
        let actions = attachment["actions"].as_array().into_iter().flatten();
        let plain = |text: &Value| json!({"type": "plain_text", "text": unescape(text.as_str().unwrap_or_default())});
        let choice = |option: &Value| json!({"text": plain(&option["text"]), "value": option["value"], "description": option["description"].as_str().map(|_| plain(&option["description"]))});
        let choices = |options: &Value| -> Value {
            options
                .as_array()
                .into_iter()
                .flatten()
                .map(choice)
                .collect()
        };
        let control = |(at, action): (usize, &Value)| {
            let kind = match (str_of(action, "type"), str_of(action, "data_source")) {
                ("select", "users") => "users_select",
                ("select", "channels") => "channels_select",
                ("select", "conversations") => "conversations_select",
                // The app sends these when it is asked in a way that has no block for it.
                ("select", "external") => return None,
                ("select", _) => "static_select",
                _ => "button",
            };
            let id = attachment["id"].as_u64().unwrap_or(1);
            let mut element = json!({
                "type": kind, "action_id": format!("legacy-{at}"), "value": action["value"],
                "style": action["style"], "url": action["url"], "text": plain(&action["text"]),
                "placeholder": plain(&action["text"]),
                "legacy": {
                    "action": action, "attachment_id": id.to_string(),
                    "callback_id": attachment["callback_id"],
                },
            });
            if let Some(ask) = action["confirm"].as_object() {
                let part = |name: &str| plain(ask.get(name).unwrap_or(&Value::Null));
                element["confirm"] = json!({
                    "title": part("title"), "text": part("text"), "confirm": part("ok_text"),
                    "deny": part("dismiss_text"),
                });
            }
            if let Some(groups) = action["option_groups"].as_array() {
                let group = |group: &Value| json!({"label": plain(&group["text"]), "options": choices(&group["options"])});
                element["option_groups"] = groups.iter().map(group).collect();
            } else if kind == "static_select" {
                element["options"] = choices(&action["options"]);
            }
            if let Some(chosen) = action["selected_options"][0].as_object() {
                element["initial_option"] = choice(&Value::Object(chosen.clone()));
            }
            Some(Self {
                block: format!("attachment-{id}"),
                json: element,
                quiet: false,
            })
        };
        actions.enumerate().filter_map(control).collect()
    }

    pub fn kind(&self) -> &str {
        str_of(&self.json, "type")
    }

    pub fn action(&self) -> &str {
        str_of(&self.json, "action_id")
    }

    /// The text on a button.
    pub fn label(&self) -> String {
        label(&self.json["text"])
    }

    /// The page that a button opens.
    pub fn url(&self) -> Option<&str> {
        let trigger = &self.json["workflow"]["trigger"]["url"];
        let url = self.json["url"].as_str().or(trigger.as_str());
        url.filter(|url| !url.is_empty())
    }
}

/// The text of a text object that has no mrkdwn, with its emoji.
pub fn label(value: &Value) -> String {
    emoji::replace_shortcodes(str_of(value, "text"))
}

/// A box of an app with a picture, words and buttons. One alone or several side by side.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub hero: Option<Picture>,
    pub icon: Option<Picture>,
    pub title: Vec<Inline>,
    pub subtitle: Vec<Inline>,
    pub text: Vec<Inline>,
    pub small: Vec<Inline>,
    pub buttons: Vec<Control>,
}

/// A video on another site. It plays there.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Video {
    pub title: String,
    pub url: String,
    pub text: String,
    /// The site and who made it. Both can be empty.
    pub by: [String; 2],
    pub icon: Option<String>,
    pub thumb: Option<String>,
}

/// A call in another app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub name: String,
    pub join: Option<String>,
    pub started: i64,
    pub ended: i64,
    pub people: Vec<Id>,
    /// The number that people use to join.
    pub number: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Block {
    Text(Vec<Inline>),
    /// A title and its level, from 1 to 3. The titles of apps have 0. Emoji are `:shortcode:`.
    Header(String, u8),
    Quote(Vec<Inline>),
    Code(String),
    List {
        ordered: bool,
        indent: u8,
        start: u32,
        items: Vec<Vec<Inline>>,
    },
    Divider,
    Image {
        picture: Picture,
        title: Option<String>,
    },
    Context {
        icons: Vec<Picture>,
        text: Vec<Inline>,
    },
    Fields(Vec<Vec<Inline>>),
    /// Text with a small picture on its right.
    Thumb {
        text: Vec<Inline>,
        picture: Picture,
    },
    Controls(Vec<Control>),
    /// Text with a control on its right.
    Aside {
        text: Vec<Inline>,
        control: Control,
    },
    /// A field with its label, in an app's window.
    Input {
        label: String,
        hint: String,
        optional: bool,
        control: Control,
    },
    /// Rows of cells. The first row is the header.
    Table(Vec<Vec<Vec<Inline>>>),
    Cards(Vec<Card>),
    Video(Box<Video>),
    Call(Box<Call>),
    /// A coloured box with Slack's name for its level, such as `warning`.
    Alert {
        level: String,
        text: Vec<Inline>,
    },
    /// A block Ruck cannot draw. Holds Slack's block type.
    Unsupported(String),
    /// A person that somebody introduced.
    Contact(Id),
    /// A section of somebody's sidebar.
    Section {
        name: String,
        emoji: String,
        channels: Vec<Id>,
    },
    /// A title that a person wrote between their words, and its level from 1 to 3. Unlike
    /// [`Block::Header`], it can hold all that a line of text can.
    Heading {
        level: u8,
        items: Vec<Inline>,
    },
}

pub type Body = Vec<Block>;

/// Parses a message's blocks, or its mrkdwn text where it has none.
pub fn parse(blocks: &Value, text: &str) -> Body {
    match blocks.as_array() {
        Some(blocks) if !blocks.is_empty() => {
            let mut out = Vec::with_capacity(blocks.len());
            for block in blocks {
                parse_block(block, &mut out);
            }
            if out.iter().all(|b| matches!(b, Block::Unsupported(_))) && !text.is_empty() {
                return mrkdwn(text);
            }
            out
        }
        _ => mrkdwn(text),
    }
}

/// The start of a long body, as Slack shows it on the card of a shared message: at most `lines`
/// lines and `chars` letters. None where all of it fits.
pub fn cut(content: &[Block], mut chars: usize, mut lines: usize) -> Option<Body> {
    // Answers with what fits of one text, and whether that is all of it.
    let mut take = |items: &[Inline], lines: &mut usize| {
        let mut out = Vec::new();
        for item in items {
            let Inline::Text(text, style) = item else {
                let size = match item {
                    Inline::Link { url, label, .. } => {
                        label.as_deref().unwrap_or(url).chars().count()
                    }
                    Inline::Emoji(_) | Inline::EmojiPicture { .. } => 1,
                    _ => 10,
                };
                out.push(item.clone());
                chars = chars.saturating_sub(size);
                continue;
            };
            let end = text.match_indices('\n').nth(*lines - 1).map(|(at, _)| at);
            let end = end.filter(|end| end + 1 < text.len());
            let part = &text[..end.unwrap_or(text.len())];
            if let Some((at, _)) = part.char_indices().nth(chars) {
                let start = part[..at].trim_end_matches([' ', '.', ',', '_', '-', '…']);
                out.push(Inline::Text(format!("{start}…"), *style));
                return (out, false);
            }
            out.push(Inline::Text(part.to_owned(), *style));
            if end.is_some() {
                return (out, false);
            }
            chars -= part.chars().count();
            *lines = lines.saturating_sub(part.matches('\n').count()).max(1);
        }
        (out, true)
    };
    let mut out = Body::new();
    for (at, block) in content.iter().enumerate() {
        let whole = match block {
            Block::Text(items) => {
                let (items, whole) = take(items, &mut lines);
                out.push(Block::Text(items));
                whole
            }
            Block::Quote(items) => {
                let (items, whole) = take(items, &mut lines);
                out.push(Block::Quote(items));
                whole
            }
            Block::Code(code) => {
                let text = [Inline::Text(code.clone(), Style::default())];
                let (items, whole) = take(&text, &mut lines);
                let part = items.into_iter().map(|item| match item {
                    Inline::Text(text, _) => text,
                    _ => String::new(),
                });
                out.push(Block::Code(part.collect()));
                whole
            }
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                let mut some = Vec::new();
                let mut whole = true;
                for (at, item) in items.iter().enumerate() {
                    let (item, fits) = take(item, &mut lines);
                    some.push(item);
                    let is_last = at + 1 == items.len();
                    whole = fits && (is_last || lines > 1);
                    if !whole {
                        break;
                    }
                    if !is_last {
                        lines -= 1;
                    }
                }
                out.push(Block::List {
                    ordered: *ordered,
                    indent: *indent,
                    start: *start,
                    items: some,
                });
                whole
            }
            other => {
                out.push(other.clone());
                true
            }
        };
        let is_last = at + 1 == content.len();
        if !whole || !is_last && lines <= 1 {
            return Some(out);
        }
        lines -= usize::from(!is_last);
    }
    None
}

/// The text of a body, for search, previews, copying and notifications. `name` resolves mentions.
pub fn plain_text(body: &[Block], mut name: impl FnMut(&Inline) -> String) -> String {
    let mut out = String::new();
    let mut line = |out: &mut String, items: &[Inline]| {
        for item in items {
            match item {
                Inline::Text(text, _) => out.push_str(text),
                Inline::Link { url, label, .. } => out.push_str(label.as_deref().unwrap_or(url)),
                Inline::Emoji(shortcode)
                | Inline::EmojiPicture {
                    name: shortcode, ..
                } => match emoji::unicode(shortcode) {
                    Some(glyph) => out.push_str(&glyph),
                    None => {
                        out.push(':');
                        out.push_str(shortcode);
                        out.push(':');
                    }
                },
                Inline::Date { fallback, .. } => out.push_str(fallback),
                Inline::Broadcast(kind) => {
                    out.push('@');
                    out.push_str(kind.name());
                }
                mention => out.push_str(&name(mention)),
            }
        }
    };
    for block in body {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        match block {
            Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => {
                line(&mut out, items)
            }
            Block::Context { text, .. } | Block::Thumb { text, .. } | Block::Aside { text, .. } => {
                line(&mut out, text)
            }
            Block::Header(text, _) => out.push_str(&emoji::replace_shortcodes(text)),
            Block::Code(text) => out.push_str(text),
            Block::Alert { text, .. } => line(&mut out, text),
            Block::Cards(cards) => {
                for card in cards {
                    line(&mut out, &card.title);
                    out.push('\n');
                    line(&mut out, &card.text);
                }
            }
            Block::Video(video) => out.push_str(&video.title),
            Block::Call(call) => out.push_str(&call.name),
            Block::Section { name, .. } => out.push_str(name),
            Block::List { items, .. } | Block::Fields(items) => {
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    line(&mut out, item);
                }
            }
            Block::Table(rows) => {
                for (index, row) in rows.iter().enumerate() {
                    if index > 0 {
                        out.push('\n');
                    }
                    for (column, cell) in row.iter().enumerate() {
                        if column > 0 {
                            out.push('\t');
                        }
                        line(&mut out, cell);
                    }
                }
            }
            Block::Image { picture, .. } => out.push_str(&picture.alt),
            Block::Controls(_)
            | Block::Contact(_)
            | Block::Input { .. }
            | Block::Divider
            | Block::Unsupported(_) => {}
        }
    }
    out.truncate(out.trim_end().len());
    out
}

fn str_of<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn opt(value: &Value, key: &str) -> Option<String> {
    value[key]
        .as_str()
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// A number that some apps send as text.
pub(crate) fn whole(value: &Value) -> Option<i64> {
    let text = || value.as_str()?.parse::<f64>().ok();
    value.as_f64().or_else(text).map(|number| number as i64)
}

fn dim(value: &Value, key: &str) -> u32 {
    whole(&value[key]).unwrap_or(0).clamp(0, 20_000) as u32
}

fn picture(value: &Value) -> Option<Picture> {
    let url = opt(value, "image_url").or_else(|| opt(&value["slack_file"], "url"))?;
    Some(Picture {
        url,
        alt: str_of(value, "alt_text").to_owned(),
        width: dim(value, "image_width"),
        height: dim(value, "image_height"),
    })
}

/// A text object: `mrkdwn` is parsed, `plain_text` only gets its emoji.
pub fn text_object(value: &Value) -> Vec<Inline> {
    let text = str_of(value, "text");
    if str_of(value, "type") == "plain_text" {
        with_emoji(text)
    } else {
        flatten(mrkdwn(text))
    }
}

/// Reads text without any style but with `:shortcode:` emoji.
pub fn with_emoji(text: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let (mut plain, mut at) = (0, 0);
    while let Some(colon) = text[at..].find(':').map(|colon| at + colon) {
        at = colon + 1;
        if let Some(end) = shortcode(text, colon) {
            push_text(&mut out, &text[plain..colon], Style::default());
            out.push(Inline::Emoji(text[colon + 1..end].to_owned()));
            at = end + 1;
            plain = at;
        }
    }
    push_text(&mut out, &text[plain..], Style::default());
    out
}

/// Joins a parsed body into one run of inlines, for places that hold a single paragraph.
pub(crate) fn flatten(body: Body) -> Vec<Inline> {
    let mut out: Vec<Inline> = Vec::new();
    for block in body {
        if !out.is_empty() {
            out.push(Inline::Text("\n".into(), Style::default()));
        }
        match block {
            Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => {
                out.extend(items)
            }
            Block::Code(text) => out.push(Inline::Text(text, Style::CODE)),
            _ => {}
        }
    }
    out
}

fn parse_block(block: &Value, out: &mut Body) {
    match str_of(block, "type") {
        "rich_text" => {
            for element in block["elements"].as_array().into_iter().flatten() {
                rich_element(element, out);
            }
        }
        "section" => {
            let text = text_object(&block["text"]);
            let accessory = &block["accessory"];
            match (picture(accessory), Control::parse(block, accessory)) {
                (Some(picture), _) => out.push(Block::Thumb { text, picture }),
                (None, Some(control)) => out.push(Block::Aside { text, control }),
                (None, None) if text.is_empty() => {}
                (None, None) => out.push(Block::Text(text)),
            }
            if let Some(fields) = block["fields"].as_array() {
                out.push(Block::Fields(fields.iter().map(text_object).collect()));
            }
        }
        "header" => out.push(Block::Header(
            str_of(&block["text"], "text").to_owned(),
            block["level"].as_u64().unwrap_or(0).min(3) as u8,
        )),
        "divider" => out.push(Block::Divider),
        "markdown" => out.extend(crate::markdown::parse(str_of(block, "text"))),
        "image" => {
            let title = opt(&block["title"], "text");
            out.push(match picture(block) {
                Some(picture) => Block::Image { picture, title },
                None => Block::Unsupported("image".into()),
            });
        }
        "video" => {
            let by = [str_of(block, "provider_name"), str_of(block, "author_name")];
            out.push(Block::Video(Box::new(Video {
                title: emoji::replace_shortcodes(str_of(&block["title"], "text")),
                url: opt(block, "title_url")
                    .unwrap_or_else(|| str_of(block, "video_url").to_owned()),
                text: emoji::replace_shortcodes(str_of(&block["description"], "text")),
                by: by.map(str::to_owned),
                icon: opt(block, "provider_icon_url"),
                thumb: opt(block, "thumbnail_url"),
            })));
        }
        "card" => out.push(Block::Cards(vec![card(block)])),
        "carousel" => {
            let cards = block["elements"].as_array().into_iter().flatten();
            out.push(Block::Cards(cards.map(card).collect()));
        }
        "contact_card" => out.push(Block::Contact(Id::new(str_of(block, "contact_user_id")))),
        "channel_section" => {
            let channels = block["channel_ids"].as_array().into_iter().flatten();
            out.push(Block::Section {
                name: str_of(block, "channel_set_name").to_owned(),
                emoji: str_of(block, "emoji").to_owned(),
                channels: channels.filter_map(|id| id.as_str().map(Id::new)).collect(),
            });
        }
        "alert" => out.push(Block::Alert {
            level: str_of(block, "level").to_owned(),
            text: text_object(&block["text"]),
        }),
        "call" => {
            let call = &block["call"]["v1"];
            let people = call["all_participants"].as_array().into_iter().flatten();
            out.push(Block::Call(Box::new(Call {
                name: opt(call, "name").unwrap_or_else(|| "Call".to_owned()),
                join: opt(call, "join_url"),
                started: call["date_start"].as_i64().unwrap_or(0),
                ended: call["date_end"].as_i64().unwrap_or(0),
                people: people
                    .filter_map(|user| Some(Id::new(&opt(user, "slack_id")?)))
                    .collect(),
                number: str_of(call, "display_id").to_owned(),
            })));
        }
        "context" => {
            let mut icons = Vec::new();
            let mut text = Vec::new();
            for element in block["elements"].as_array().into_iter().flatten() {
                if str_of(element, "type") == "image" {
                    icons.extend(picture(element));
                } else {
                    if !text.is_empty() {
                        text.push(Inline::Text("  ".into(), Style::default()));
                    }
                    text.extend(text_object(element));
                }
            }
            out.push(Block::Context { icons, text });
        }
        "actions" => {
            let elements = block["elements"].as_array().into_iter().flatten();
            let controls: Vec<_> = elements
                .filter_map(|element| Control::parse(block, element))
                .collect();
            if !controls.is_empty() {
                out.push(Block::Controls(controls));
            }
        }
        "input" => match Control::parse(block, &block["element"]) {
            Some(control) => out.push(Block::Input {
                label: label(&block["label"]),
                hint: label(&block["hint"]),
                optional: block["optional"] == true,
                control,
            }),
            None => out.push(Block::Unsupported("input".into())),
        },
        "table" => {
            let rows = block["rows"].as_array().into_iter().flatten();
            let cell = |cell: &Value| match str_of(cell, "type") {
                "rich_text" => {
                    let mut body = Body::new();
                    parse_block(cell, &mut body);
                    flatten(body)
                }
                _ => vec![Inline::Text(
                    str_of(cell, "text").to_owned(),
                    Style::default(),
                )],
            };
            out.push(Block::Table(
                rows.map(|row| row.as_array().into_iter().flatten().map(cell).collect())
                    .collect(),
            ));
        }
        // The file is also in the message's `files`.
        "file" => {}
        other => out.push(Block::Unsupported(other.to_owned())),
    }
}

fn card(block: &Value) -> Card {
    let actions = block["actions"].as_array().into_iter().flatten();
    let button = |element| Control::parse(block, element);
    Card {
        hero: picture(&block["hero_image"]),
        icon: picture(&block["icon"]),
        title: text_object(&block["title"]),
        subtitle: text_object(&block["subtitle"]),
        text: text_object(&block["body"]),
        small: text_object(&block["subtext"]),
        buttons: actions.filter_map(button).collect(),
    }
}

fn rich_element(element: &Value, out: &mut Body) {
    let items = || {
        element["elements"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(rich_inline)
            .collect::<Vec<_>>()
    };
    match str_of(element, "type") {
        "rich_text_section" => {
            let mut items = items();
            // Slack ends a section that precedes a list or code block with a line break.
            if let Some(Inline::Text(text, _)) = items.last_mut()
                && text.ends_with('\n')
            {
                text.pop();
                if text.is_empty() {
                    items.pop();
                }
            }
            if !items.is_empty() {
                out.push(Block::Text(items));
            }
        }
        "rich_text_quote" => out.push(Block::Quote(items())),
        "rich_text_divider" => out.push(Block::Divider),
        "rich_text_header" => out.push(Block::Heading {
            level: element["level"].as_u64().unwrap_or(1).clamp(1, 3) as u8,
            items: items(),
        }),
        "rich_text_preformatted" => {
            let code = items()
                .into_iter()
                .map(|item| match item {
                    Inline::Text(text, _) => text,
                    Inline::Link { url, label, .. } => label.unwrap_or(url),
                    Inline::Message { url, .. } => url,
                    _ => String::new(),
                })
                .collect();
            out.push(Block::Code(code));
        }
        "rich_text_list" => out.push(Block::List {
            ordered: str_of(element, "style") == "ordered",
            indent: element["indent"].as_u64().unwrap_or(0).min(8) as u8,
            start: element["offset"].as_u64().unwrap_or(0).min(1 << 30) as u32 + 1,
            items: element["elements"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    item["elements"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(rich_inline)
                        .collect()
                })
                .collect(),
        }),
        other => out.push(Block::Unsupported(other.to_owned())),
    }
}

fn rich_inline(value: &Value) -> Option<Inline> {
    let style = Style::from_json(&value["style"]);
    Some(match str_of(value, "type") {
        "text" => Inline::Text(opt(value, "text")?, style),
        "link" => Inline::Link {
            url: opt(value, "url")?,
            label: opt(value, "text"),
            style,
        },
        "user" => Inline::User(Id::new(str_of(value, "user_id")), style),
        "channel" => Inline::Channel {
            id: Id::new(str_of(value, "channel_id")),
            name: None,
            style,
        },
        "usergroup" => Inline::Usergroup {
            id: Id::new(str_of(value, "usergroup_id")),
            handle: None,
        },
        "broadcast" => match Broadcast::parse(str_of(value, "range")) {
            Some(range) => Inline::Broadcast(range),
            None => Inline::Text(format!("@{}", opt(value, "range")?), style),
        },
        "emoji" => {
            let name = str_of(value, "name");
            let name = match value["skin_tone"].as_u64() {
                Some(tone) => format!("{name}::skin-tone-{tone}"),
                None => name.to_owned(),
            };
            match opt(value, "display_url") {
                Some(url) => Inline::EmojiPicture { name, url },
                None => Inline::Emoji(name),
            }
        }
        "canvas" => Inline::Canvas(Id::new(&opt(value, "file_id")?), style),
        "color" => Inline::Text(opt(value, "value")?, style),
        "date" => Inline::Date {
            secs: whole(&value["timestamp"]).unwrap_or(0),
            format: opt(value, "format").unwrap_or_else(|| "{date_short}".into()),
            fallback: str_of(value, "fallback").to_owned(),
        },
        "team" => Inline::Text(opt(value, "team_id")?, style),
        "workflowtoken" => Inline::Token {
            id: opt(value, "id")?,
            kind: str_of(value, "data_type").to_owned(),
        },
        "message_mention" if Ts::parse(str_of(value, "message_ts")).is_some() => Inline::Message {
            channel: Id::new(str_of(value, "channel_id")),
            ts: Ts::parse(str_of(value, "message_ts"))?,
            root: Ts::parse(str_of(value, "thread_ts")),
            url: opt(value, "url").unwrap_or_default(),
            style,
        },
        // Something new, or something wrong. Its words are better than a hole in the text.
        _ => {
            let first = |names: &[&str]| names.iter().find_map(|name| opt(value, name));
            let words = first(&["text", "fallback", "name", "title", "value"]);
            match opt(value, "url").filter(|url| url.starts_with("http")) {
                Some(url) => Inline::Link {
                    label: words.filter(|words| *words != url),
                    url,
                    style,
                },
                None => Inline::Text(words?, style),
            }
        }
    })
}

// ---- mrkdwn ----

/// Whether a letter is a mark over or under the one before it.
pub fn is_mark(letter: char) -> bool {
    matches!(letter, '\u{300}'..='\u{36f}' | '\u{483}'..='\u{489}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{20d0}'..='\u{20ff}')
}

/// So many marks on a letter stay near its line. More of them cover the lines above and below.
pub const MOST_MARKS: usize = 3;

/// Takes the marks away that would go over other lines. Slack's client cuts a name off at the
/// edges of its line.
pub fn calm(mut text: String) -> String {
    let mut marks = 0;
    text.retain(|letter| {
        marks = if is_mark(letter) { marks + 1 } else { 0 };
        marks <= MOST_MARKS
    });
    text
}

/// Decodes Slack's three escapes.
pub fn unescape(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// Encodes text a person typed for `chat.postMessage`.
pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Parses Slack's mrkdwn.
pub fn mrkdwn(text: &str) -> Body {
    let mut out = Body::new();
    let mut rest = text;
    while let Some(start) = rest.find("```") {
        let after = &rest[start + 3..];
        let Some(end) = after.find("```") else { break };
        lines(rest[..start].trim_end_matches('\n'), &mut out);
        let code = after[..end].trim_matches('\n');
        out.push(Block::Code(unescape(&strip_tags(code))));
        rest = after[end + 3..].trim_start_matches('\n');
    }
    lines(rest, &mut out);
    out
}

/// Turns `<url|label>` into its label inside code, where Slack still sends link tags.
fn strip_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else {
            out.push_str(&rest[open..]);
            return out;
        };
        let tag = &after[..close];
        out.push_str(tag.split_once('|').map_or(tag, |(_, label)| label));
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// Splits text outside code blocks into paragraphs and quotes.
fn lines(text: &str, out: &mut Body) {
    if text.is_empty() {
        return;
    }
    let quoted = |line: &str| line.starts_with("&gt;") || line.starts_with('>');
    let mut group = String::new();
    let mut in_quote = false;
    let mut flush = |group: &mut String, quote: bool| {
        if group.is_empty() {
            return;
        }
        let mut items = Vec::new();
        inline(group, Style::default(), &mut items);
        out.push(if quote {
            Block::Quote(items)
        } else {
            Block::Text(items)
        });
        group.clear();
    };
    let mut first = true;
    for line in text.split('\n') {
        let quote = quoted(line);
        if quote != in_quote {
            flush(&mut group, in_quote);
            in_quote = quote;
            first = true;
        }
        if !first {
            group.push('\n');
        }
        first = false;
        if quote {
            let line = line
                .strip_prefix("&gt;")
                .or_else(|| line.strip_prefix('>'))
                .unwrap_or(line);
            group.push_str(line.strip_prefix(' ').unwrap_or(line));
        } else {
            group.push_str(line);
        }
    }
    flush(&mut group, in_quote);
}

pub(crate) fn push_text(out: &mut Vec<Inline>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    let text = unescape(text);
    for part in emoji::split_glyphs(&text) {
        match part {
            Err(name) => out.push(Inline::Emoji(name)),
            Ok(part) if !part.is_empty() => {
                if let Some(Inline::Text(last, last_style)) = out.last_mut()
                    && *last_style == style
                {
                    last.push_str(part);
                } else {
                    out.push(Inline::Text(part.to_owned(), style));
                }
            }
            Ok(_) => {}
        }
    }
}

/// The end of a `*bold*`-style span whose marker is at `start`, or `None` for a plain character.
fn span_end(text: &str, start: usize, marker: u8) -> Option<usize> {
    let bytes = text.as_bytes();
    let before = text[..start].chars().next_back();
    if before.is_some_and(|c| c.is_alphanumeric() || c == '\\') {
        return None;
    }
    let first = *bytes.get(start + 1)?;
    if first == marker || first.is_ascii_whitespace() {
        return None;
    }
    let mut at = start + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\n' => return None,
            // Links and mentions may contain any marker.
            b'<' if marker != b'`' => at += text[at..].find('>')?,
            b'`' if marker != b'`' => at += text[at + 1..].find('`').map_or(0, |end| end + 1),
            b if b == marker => {
                let after = text[at + 1..].chars().next();
                let closes = !bytes[at - 1].is_ascii_whitespace()
                    && !after.is_some_and(char::is_alphanumeric);
                if closes || marker == b'`' {
                    return Some(at);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn inline(text: &str, style: Style, out: &mut Vec<Inline>) {
    let bytes = text.as_bytes();
    let mut plain = 0;
    let mut at = 0;
    while at < bytes.len() {
        let marker = bytes[at];
        let next = match marker {
            b'*' | b'_' | b'~' | b'`' => span_end(text, at, marker).map(|end| {
                push_text(out, &text[plain..at], style);
                let inner = &text[at + 1..end];
                match marker {
                    b'`' => push_text(out, &strip_tags(inner), style.with(Style::CODE)),
                    b'*' => inline(inner, style.with(Style::BOLD), out),
                    b'_' => inline(inner, style.with(Style::ITALIC), out),
                    _ => inline(inner, style.with(Style::STRIKE), out),
                }
                end + 1
            }),
            b'<' => text[at..].find('>').and_then(|len| {
                let item = tag(&text[at + 1..at + len], style)?;
                push_text(out, &text[plain..at], style);
                out.push(item);
                Some(at + len + 1)
            }),
            b':' => shortcode(text, at).map(|end| {
                push_text(out, &text[plain..at], style);
                out.push(Inline::Emoji(text[at + 1..end].to_owned()));
                end + 1
            }),
            _ => None,
        };
        match next {
            Some(next) => {
                at = next;
                plain = next;
            }
            None => at += 1,
        }
    }
    push_text(out, &text[plain..], style);
}

/// The index of the closing colon of `:shortcode:` at `start`.
fn shortcode(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let valid = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'\'');
    let mut end = start + 1;
    while end < bytes.len() && (valid(bytes[end]) || bytes[end] >= 0x80) {
        end += 1;
    }
    if end == start + 1 || bytes.get(end) != Some(&b':') {
        return None;
    }
    // `10:30:45` is a time, not an emoji.
    let name = &text[start + 1..end];
    if name.bytes().all(|b| b.is_ascii_digit()) && emoji::unicode(name).is_none() {
        return None;
    }
    if text[end..].starts_with("::skin-tone-") {
        let tone = end + "::skin-tone-".len();
        if bytes.get(tone).is_some_and(u8::is_ascii_digit) && bytes.get(tone + 1) == Some(&b':') {
            return Some(tone + 1);
        }
    }
    Some(end)
}

fn tag(tag: &str, style: Style) -> Option<Inline> {
    let (target, label) = match tag.split_once('|') {
        Some((target, label)) => (target, Some(unescape(label)).filter(|l| !l.is_empty())),
        None => (tag, None),
    };
    if let Some(user) = target.strip_prefix('@') {
        return Some(Inline::User(Id::new(user), style));
    }
    if let Some(channel) = target.strip_prefix('#') {
        return Some(Inline::Channel {
            id: Id::new(channel),
            name: label,
            style,
        });
    }
    if let Some(special) = target.strip_prefix('!') {
        if let Some(group) = special.strip_prefix("subteam^") {
            return Some(Inline::Usergroup {
                id: Id::new(group),
                handle: label,
            });
        }
        if let Some(date) = special.strip_prefix("date^") {
            let mut parts = date.splitn(3, '^');
            return Some(Inline::Date {
                secs: parts.next()?.parse().ok()?,
                format: parts.next().unwrap_or("{date_short}").to_owned(),
                fallback: label.unwrap_or_default(),
            });
        }
        return Broadcast::parse(special)
            .map(Inline::Broadcast)
            .or_else(|| label.map(|label| Inline::Text(label, style)));
    }
    // Anything else must look like a link, so that `a < b > c` stays text.
    let scheme = target.split_once(':').map(|(scheme, _)| scheme)?;
    if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    Some(Inline::Link {
        url: unescape(target),
        label,
        style,
    })
}

// ---- writing ----

/// Finds the web addresses in text that a person typed and makes them links.
pub fn link_addresses(items: Vec<Inline>) -> Vec<Inline> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Inline::Text(text, style) = item else {
            out.push(item);
            continue;
        };
        if style.has(Style::CODE) || !text.contains(['.', ':']) {
            out.push(Inline::Text(text, style));
            continue;
        }
        let mut plain = 0;
        for found in addresses(&text) {
            if found.start > plain {
                out.push(Inline::Text(text[plain..found.start].to_owned(), style));
            }
            plain = found.end;
            let shown = &text[found];
            let url = address_url(shown);
            out.push(Inline::Link {
                label: (shown != url).then(|| shown.to_owned()),
                url,
                style,
            });
        }
        if plain < text.len() {
            out.push(Inline::Text(text[plain..].to_owned(), style));
        }
    }
    out
}

/// Where the web addresses in a text are.
pub fn addresses(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    for (found, c) in text.char_indices() {
        if found < at || !c.is_ascii_alphanumeric() {
            continue;
        }
        let before = text[..found].chars().next_back();
        let starts_word = before.is_none_or(|c| c.is_whitespace() || "([<{\"'“‘`".contains(c));
        let rest = &text[found..];
        if (starts_word || rest.starts_with("http") && !before.is_some_and(char::is_alphanumeric))
            && let Some(end) = address_end(rest)
        {
            at = found + end;
            out.push(found..at);
        }
    }
    out
}

/// Slack keeps a bare domain as the label and supplies HTTP for its target.
pub fn address_url(shown: &str) -> String {
    if shown.starts_with("https://") || shown.starts_with("http://") {
        shown.to_owned()
    } else {
        format!("http://{shown}")
    }
}

// Be conservative about filenames, version numbers and dotted names in prose.
fn domain(host: &str) -> bool {
    let Some((_, suffix)) = host.rsplit_once('.') else {
        return false;
    };
    let common = [
        "com", "net", "org", "edu", "gov", "io", "co", "dev", "app", "ai", "me", "info", "xyz",
        "uk", "de", "ca", "au", "us", "fm",
    ];
    common.iter().any(|name| suffix.eq_ignore_ascii_case(name))
        && host.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
}

/// The length of the web address at the start of `text`, without the punctuation after it.
pub fn address_end(text: &str) -> Option<usize> {
    let host = text
        .strip_prefix("https://")
        .or_else(|| text.strip_prefix("http://"));
    if host.is_some_and(|h| !h.starts_with(|c: char| c.is_alphanumeric() || c == '[')) {
        return None;
    }
    let mut end = text
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '`' | '|'))
        .unwrap_or(text.len());
    while let Some(last) = text[..end].chars().next_back() {
        let url = &text[..end];
        let closes = |open: char| url.matches(last).count() > url.matches(open).count();
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' | '_' | '~' => true,
            ')' => closes('('),
            ']' => closes('['),
            '}' => closes('{'),
            _ => false,
        };
        if !drop {
            break;
        }
        end -= last.len_utf8();
    }
    if host.is_none() && !domain(text[..end].split(['/', '?', '#']).next()?) {
        return None;
    }
    Some(end)
}

/// Writes mrkdwn with the fewest markers. Slack needs a marker to touch a word, so space moves
/// outside, and a style ends at each line break.
#[derive(Default)]
struct Writer {
    out: String,
    open: Vec<(Style, char)>,
    space: String,
}

impl Writer {
    const MARKERS: [(Style, char); 4] = [
        (Style::BOLD, '*'),
        (Style::ITALIC, '_'),
        (Style::STRIKE, '~'),
        (Style::CODE, '`'),
    ];

    /// Writes escaped content that holds no line break.
    fn put(&mut self, content: &str, style: Style) {
        while self.open.iter().any(|(open, _)| !style.has(*open)) {
            let (_, marker) = self.open.pop().unwrap_or_default();
            self.out.push(marker);
        }
        let inner = content.trim();
        if inner.is_empty() {
            self.space.push_str(content);
            return;
        }
        let lead = content.len() - content.trim_start().len();
        self.out.push_str(&self.space);
        self.out.push_str(&content[..lead]);
        for (bit, marker) in Self::MARKERS {
            if style.has(bit) && !self.open.iter().any(|(open, _)| *open == bit) {
                self.open.push((bit, marker));
                self.out.push(marker);
            }
        }
        self.out.push_str(inner);
        self.space.clear();
        self.space.push_str(&content[lead + inner.len()..]);
    }

    fn end_line(&mut self) {
        while let Some((_, marker)) = self.open.pop() {
            self.out.push(marker);
        }
        self.out.push_str(&self.space);
        self.space.clear();
    }

    fn items(&mut self, items: &[Inline], new_line: &str) {
        for item in items {
            match item {
                Inline::Text(text, style) => {
                    for (index, line) in text.split('\n').enumerate() {
                        if index > 0 {
                            self.end_line();
                            self.out.push('\n');
                            self.out.push_str(new_line);
                        }
                        self.put(&escape(line), *style);
                    }
                }
                Inline::Link { url, label, style } => {
                    let url = escape(url).replace('|', "%7C");
                    let tag = match label {
                        Some(label) => format!("<{url}|{}>", escape(label).replace('\n', " ")),
                        None => format!("<{url}>"),
                    };
                    self.put(&tag, *style);
                }
                Inline::Token { id, .. } => self.put(id, Style::default()),
                // mrkdwn has nothing for a canvas without its address.
                Inline::Canvas(id, style) => self.put(id, *style),
                Inline::Message { url, style, .. } => {
                    self.put(&format!("<{}>", escape(url)), *style);
                }
                Inline::User(user, style) => self.put(&format!("<@{user}>"), *style),
                Inline::Channel { id, style, .. } => self.put(&format!("<#{id}>"), *style),
                Inline::Usergroup { id, .. } => {
                    self.put(&format!("<!subteam^{id}>"), Style::default());
                }
                Inline::Broadcast(kind) => {
                    self.put(&format!("<!{}>", kind.name()), Style::default());
                }
                Inline::Emoji(name) | Inline::EmojiPicture { name, .. } => {
                    // An emoji carries no style, but it does not end one either.
                    let style = self.open.iter().fold(Style::default(), |all, (bit, _)| {
                        if *bit == Style::CODE {
                            all
                        } else {
                            all.with(*bit)
                        }
                    });
                    self.put(&format!(":{name}:"), style);
                }
                Inline::Date {
                    secs,
                    format,
                    fallback,
                } => self.put(
                    &format!("<!date^{secs}^{format}|{}>", escape(fallback)),
                    Style::default(),
                ),
            }
        }
        self.end_line();
    }
}

/// Writes content as Slack's mrkdwn, which [`mrkdwn`] reads back. Text that looks like a marker
/// stays as it is, because mrkdwn cannot escape one. [`to_blocks`] keeps the difference.
pub fn to_mrkdwn(content: &[Block]) -> String {
    let mut to = Writer::default();
    for block in content {
        if !to.out.is_empty() {
            to.out.push('\n');
        }
        match block {
            Block::Text(items) | Block::Context { text: items, .. } => to.items(items, ""),
            Block::Thumb { text, .. } | Block::Aside { text, .. } | Block::Alert { text, .. } => {
                to.items(text, "");
            }
            Block::Video(video) => to.put(&escape(&video.title), Style::BOLD),
            Block::Call(call) => to.put(&escape(&call.name), Style::BOLD),
            Block::Section { name, .. } => to.put(&escape(name), Style::BOLD),
            Block::Quote(items) => {
                to.out.push_str("&gt; ");
                to.items(items, "&gt; ");
            }
            Block::Code(code) => {
                to.out.push_str("```");
                to.out.push_str(&escape(code));
                to.out.push_str("```");
            }
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                for (index, item) in items.iter().enumerate() {
                    if index > 0 {
                        to.out.push('\n');
                    }
                    for _ in 0..*indent {
                        to.out.push_str("    ");
                    }
                    if *ordered {
                        to.out.push_str(&format!("{}. ", *start as usize + index));
                    } else {
                        to.out.push_str(["• ", "◦ ", "▪ "][*indent as usize % 3]);
                    }
                    to.items(item, "");
                }
            }
            Block::Header(text, _) => to.put(&escape(text), Style::BOLD),
            Block::Heading { items, .. } => to.items(&bold(items), ""),
            Block::Fields(fields) => {
                for field in fields {
                    to.items(field, "");
                }
            }
            Block::Table(rows) => {
                for cell in rows.iter().flatten() {
                    to.items(cell, "");
                }
            }
            Block::Divider
            | Block::Image { .. }
            | Block::Controls(_)
            | Block::Input { .. }
            | Block::Cards(_)
            | Block::Contact(_)
            | Block::Unsupported(_) => {}
        }
        to.end_line();
    }
    to.out
}

/// The words of a heading, for where there are no headings.
fn bold(items: &[Inline]) -> Vec<Inline> {
    let mut items = items.to_vec();
    for item in &mut items {
        if let Inline::Text(_, style) | Inline::Link { style, .. } = item {
            *style = style.with(Style::BOLD);
        }
    }
    items
}

/// Writes content as the blocks that Slack's own message box makes.
pub fn to_blocks(content: &[Block]) -> Value {
    let section = |items: &[Inline]| {
        let items: Vec<Value> = items.iter().map(write_inline).collect();
        json!({"type": "rich_text_section", "elements": items})
    };
    let mut blocks = Vec::new();
    let mut elements = Vec::new();
    for block in content {
        // Titles and lines stand between the parts of rich text.
        let apart = match block {
            Block::Header(title, level) => json!({
                "type": "header", "level": level,
                "text": {"type": "plain_text", "text": title, "emoji": true},
            }),
            Block::Divider => json!({"type": "divider"}),
            _ => Value::Null,
        };
        if !apart.is_null() {
            if !elements.is_empty() {
                let elements = std::mem::take(&mut elements);
                blocks.push(json!({"type": "rich_text", "elements": elements}));
            }
            blocks.push(apart);
            continue;
        }
        elements.push(match block {
            Block::Text(items) => section(items),
            Block::Quote(items) => {
                let mut quote = section(items);
                quote["type"] = json!("rich_text_quote");
                quote
            }
            Block::Heading { level, items } => {
                let mut heading = section(items);
                heading["type"] = json!("rich_text_header");
                heading["level"] = json!(level);
                // For clients that do not know headings.
                heading["fallback"] = section(&bold(items));
                heading
            }
            Block::Code(code) => json!({
                "type": "rich_text_preformatted", "border": 0,
                "elements": [{"type": "text", "text": code}],
            }),
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                let items: Vec<Value> = items.iter().map(|item| section(item)).collect();
                let mut list = json!({
                    "type": "rich_text_list", "border": 0, "indent": indent, "elements": items,
                    "style": if *ordered { "ordered" } else { "bullet" },
                });
                if *ordered && *start > 1 {
                    list["offset"] = json!(start - 1);
                }
                list
            }
            _ => continue,
        });
    }
    if !elements.is_empty() || blocks.is_empty() {
        blocks.push(json!({"type": "rich_text", "elements": elements}));
    }
    blocks.into()
}

fn write_inline(item: &Inline) -> Value {
    let (mut value, style) = match item {
        Inline::Text(text, style) => (json!({"type": "text", "text": text}), *style),
        Inline::Link { url, label, style } => {
            let mut link = json!({"type": "link", "url": url});
            if let Some(label) = label {
                link["text"] = json!(label);
            }
            (link, *style)
        }
        Inline::User(user, style) => (json!({"type": "user", "user_id": user}), *style),
        Inline::Canvas(id, style) => (json!({"type": "canvas", "file_id": id}), *style),
        Inline::Channel { id, style, .. } => (json!({"type": "channel", "channel_id": id}), *style),
        Inline::Usergroup { id, .. } => (
            json!({"type": "usergroup", "usergroup_id": id}),
            Style::default(),
        ),
        Inline::Message {
            channel,
            ts,
            root,
            url,
            style,
        } => {
            let mut link = json!({
                "type": "message_mention", "channel_id": channel, "message_ts": ts, "text": url,
            });
            if !url.is_empty() {
                link["url"] = json!(url);
            }
            if let Some(root) = root {
                link["thread_ts"] = json!(root);
            }
            (link, *style)
        }
        Inline::Token { id, kind } => (
            json!({"type": "workflowtoken", "id": id, "data_type": kind}),
            Style::default(),
        ),
        Inline::Broadcast(kind) => (
            json!({"type": "broadcast", "range": kind.name()}),
            Style::default(),
        ),
        Inline::Emoji(shortcode)
        | Inline::EmojiPicture {
            name: shortcode, ..
        } => {
            let (name, tone) = match shortcode.split_once("::skin-tone-") {
                Some((name, tone)) => (name, tone.parse::<u8>().ok()),
                None => (shortcode.as_str(), None),
            };
            let mut emoji = json!({"type": "emoji", "name": name});
            if let Some(tone) = tone {
                emoji["skin_tone"] = json!(tone);
            }
            (emoji, Style::default())
        }
        Inline::Date {
            secs,
            format,
            fallback,
        } => (
            json!({"type": "date", "timestamp": secs, "format": format, "fallback": fallback}),
            Style::default(),
        ),
    };
    if style != Style::default() {
        let mut on = serde_json::Map::new();
        for (name, bit) in STYLES {
            if style.has(bit) {
                on.insert(name.to_owned(), json!(true));
            }
        }
        value["style"] = Value::Object(on);
    }
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str, style: Style) -> Inline {
        Inline::Text(text.into(), style)
    }

    #[test]
    fn mrkdwn_styles_need_word_boundaries() {
        let plain = Style::default();
        assert_eq!(
            mrkdwn("snake_case_name and _real_ *bo ld* 2*3*4 ~x~"),
            vec![Block::Text(vec![
                text("snake_case_name and ", plain),
                text("real", Style::ITALIC),
                text(" ", plain),
                text("bo ld", Style::BOLD),
                text(" 2*3*4 ", plain),
                text("x", Style::STRIKE),
            ])]
        );
    }

    #[test]
    fn mrkdwn_nests_and_keeps_code_literal() {
        assert_eq!(
            mrkdwn("*a _b_* `*c* &lt;d&gt;`"),
            vec![Block::Text(vec![
                text("a ", Style::BOLD),
                text("b", Style::BOLD.with(Style::ITALIC)),
                text(" ", Style::default()),
                text("*c* <d>", Style::CODE),
            ])]
        );
    }

    #[test]
    fn mrkdwn_tags() {
        let plain = Style::default();
        assert_eq!(
            mrkdwn(
                "<@U1> in <#C1|general> <!here> <https://a.b/?x=1&amp;y=2|site> 1 &lt; 2 10:30:45 :wave::skin-tone-3:"
            ),
            vec![Block::Text(vec![
                Inline::User("U1".into(), plain),
                text(" in ", plain),
                Inline::Channel {
                    id: "C1".into(),
                    name: Some("general".into()),
                    style: plain
                },
                text(" ", plain),
                Inline::Broadcast(Broadcast::Here),
                text(" ", plain),
                Inline::Link {
                    url: "https://a.b/?x=1&y=2".into(),
                    label: Some("site".into()),
                    style: plain
                },
                text(" 1 < 2 10:30:45 ", plain),
                Inline::Emoji("wave::skin-tone-3".into()),
            ])]
        );
    }

    #[test]
    fn mrkdwn_blocks() {
        let plain = Style::default();
        assert_eq!(
            mrkdwn("hi\n&gt; one\n&gt; two\nbye\n```\nlet a = 1;\n```\nend"),
            vec![
                Block::Text(vec![text("hi", plain)]),
                Block::Quote(vec![text("one\ntwo", plain)]),
                Block::Text(vec![text("bye", plain)]),
                Block::Code("let a = 1;".into()),
                Block::Text(vec![text("end", plain)]),
            ]
        );
    }

    #[test]
    fn rich_text_blocks() {
        let blocks = json!([{"type": "rich_text", "elements": [
            {"type": "rich_text_section", "elements": [
                {"type": "text", "text": "hi "},
                {"type": "user", "user_id": "U1"},
                {"type": "text", "text": "\n"},
            ]},
            {"type": "rich_text_list", "style": "ordered", "indent": 1, "offset": 4, "elements": [
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "x", "style": {"bold": true}}]},
            ]},
            {"type": "rich_text_divider"},
        ]}]);
        assert_eq!(
            parse(&blocks, "fallback"),
            vec![
                Block::Text(vec![
                    text("hi ", Style::default()),
                    Inline::User("U1".into(), Style::default())
                ]),
                Block::List {
                    ordered: true,
                    indent: 1,
                    start: 5,
                    items: vec![vec![text("x", Style::BOLD)]]
                },
                Block::Divider,
            ]
        );
    }

    #[test]
    fn emoji_keep_the_picture_slack_sent_for_them() {
        let url = "https://emoji.slack-edge.com/T0ACME0001/badge/abc.png";
        let blocks = json!([{"type": "rich_text", "elements": [
            {"type": "rich_text_section", "elements": [
                {"type": "emoji", "name": "heart", "unicode": "2764-fe0f"},
                {"type": "emoji", "name": "badge", "display_team_id": "E0ACME0001", "display_url": url},
            ]},
        ]}]);
        assert_eq!(
            parse(&blocks, ""),
            vec![Block::Text(vec![
                Inline::Emoji("heart".into()),
                Inline::EmojiPicture {
                    name: "badge".into(),
                    url: url.into()
                },
            ])]
        );
    }

    #[test]
    fn unknown_blocks_fall_back_to_text() {
        let blocks = json!([{"type": "hologram"}]);
        assert_eq!(
            parse(&blocks, "read me"),
            vec![Block::Text(vec![text("read me", Style::default())])]
        );
    }

    #[test]
    fn written_mrkdwn_reads_back() {
        let plain = Style::default();
        let user = |style| Inline::User("U1".into(), style);
        // (content, mrkdwn that Slack receives)
        let cases = [
            (
                vec![Block::Text(vec![text("a < b && c > d", plain)])],
                "a &lt; b &amp;&amp; c &gt; d",
            ),
            (
                vec![Block::Text(vec![
                    text("so ", plain),
                    text("very", Style::BOLD),
                    text(" ", plain),
                    text("good", Style::BOLD.with(Style::ITALIC)),
                    text(", ", plain),
                    text("x < y", Style::CODE),
                ])],
                "so *very* *_good_*, `x &lt; y`",
            ),
            (
                vec![Block::Text(vec![
                    text("hey ", Style::BOLD),
                    user(Style::BOLD),
                    text(" ok", Style::BOLD),
                    text(" ", plain),
                    Inline::Emoji("wave::skin-tone-3".into()),
                    text(" ", plain),
                    Inline::Broadcast(Broadcast::Here),
                ])],
                "*hey <@U1> ok* :wave::skin-tone-3: <!here>",
            ),
            (
                vec![
                    Block::Text(vec![text("one\n\ntwo", plain)]),
                    Block::Quote(vec![text("q1\nq2", plain)]),
                    Block::Code("let a = b < c;\n  *no*".into()),
                    Block::Text(vec![Inline::Link {
                        url: "https://a.b/?x=1&y=2".into(),
                        label: Some("a > b".into()),
                        style: plain,
                    }]),
                ],
                "one\n\ntwo\n&gt; q1\n&gt; q2\n```let a = b &lt; c;\n  *no*```\n<https://a.b/?x=1&amp;y=2|a &gt; b>",
            ),
        ];
        for (content, expected) in cases {
            assert_eq!(to_mrkdwn(&content), expected);
            assert_eq!(mrkdwn(expected), content);
        }
    }

    #[test]
    fn markers_stay_on_words_and_lines() {
        let content = vec![Block::Text(vec![
            text("a ", Style::default()),
            text(" b \n c ", Style::BOLD),
            text("d", Style::default()),
        ])];
        assert_eq!(to_mrkdwn(&content), "a  *b* \n *c* d");
    }

    #[test]
    fn written_blocks_read_back() {
        let plain = Style::default();
        let content = vec![
            Block::Text(vec![
                text("2*3*4 _is_ :not: <!here> & ", plain),
                text("b", Style::BOLD.with(Style::STRIKE)),
                Inline::User("U1".into(), plain),
                Inline::Channel {
                    id: "C1".into(),
                    name: None,
                    style: plain,
                },
                Inline::Usergroup {
                    id: "S1".into(),
                    handle: None,
                },
                Inline::Broadcast(Broadcast::Channel),
                Inline::Canvas("F1".into(), plain),
                Inline::Emoji("wave::skin-tone-2".into()),
                Inline::Message {
                    channel: "C1".into(),
                    ts: Ts(1_700_000_000_000_100),
                    root: Some(Ts(1_700_000_000_000_000)),
                    url: "https://a.slack.com/archives/C1/p1700000000000100".into(),
                    style: plain,
                },
                Inline::Link {
                    url: "https://a.b".into(),
                    label: None,
                    style: Style::ITALIC,
                },
            ]),
            Block::List {
                ordered: true,
                indent: 1,
                start: 4,
                items: vec![vec![text("x", plain)], vec![text("y", Style::CODE)]],
            },
            Block::Quote(vec![text("q\nr", plain)]),
            Block::Heading {
                level: 2,
                items: vec![text("t ", plain), Inline::User("U1".into(), plain)],
            },
            Block::Code("a\n\nb".into()),
        ];
        assert_eq!(parse(&to_blocks(&content), ""), content);
    }

    #[test]
    fn long_shared_messages_are_cut_after_five_lines_or_700_letters() {
        let plain = Style::default();
        let words = |words: &str| Block::Text(vec![text(words, plain)]);
        let list = |items: &[&str]| Block::List {
            ordered: false,
            indent: 0,
            start: 1,
            items: items.iter().map(|item| vec![text(item, plain)]).collect(),
        };
        let cut = |content: &[Block]| cut(content, 700, 5);
        let long = [words("a"), list(&["b", "c", "d", "e", "f"]), words("g")];
        let start = vec![words("a"), list(&["b", "c", "d", "e"])];
        assert_eq!(cut(&long), Some(start));
        assert_eq!(cut(&[words("a"), list(&["b", "c", "d", "e"])]), None);
        assert_eq!(cut(&[words("a\nb\nc\nd\ne")]), None);
        let five = Some(vec![words("a\nb\nc\nd\ne")]);
        assert_eq!(cut(&[words("a\nb\nc\nd\ne\nf")]), five);
        assert_eq!(cut(&[words("a\nb\nc\nd\ne"), words("f")]), five);
        assert_eq!(cut(&[words(&"é".repeat(700))]), None);
        let start = words(&format!("{}…", "é".repeat(700)));
        assert_eq!(cut(&[words(&"é".repeat(701))]), Some(vec![start]));
    }

    #[test]
    fn typed_addresses_become_links() {
        let plain = Style::default();
        let find = |typed: &str| {
            link_addresses(vec![text(typed, plain)])
                .into_iter()
                .filter_map(|item| match item {
                    Inline::Link { url, .. } => Some(url),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            find("see https://a.b/c_(d), (http://e.f/g) and https://h.i/?j=k&l."),
            ["https://a.b/c_(d)", "http://e.f/g", "https://h.i/?j=k&l"]
        );
        assert_eq!(find("https:// xhttps://a.b http"), Vec::<String>::new());
        let code = vec![text("https://a.b", Style::CODE)];
        assert_eq!(link_addresses(code.clone()), code);
    }
}

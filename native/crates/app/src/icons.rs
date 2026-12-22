//! Line icons on a 20 point grid. Add one as an SVG path.

use std::cell::RefCell;

use rune::{Area, Color, El, FillRule, LineCap, Path, Shape, canvas};
use rustc_hash::FxHashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    /// A box with a T, for a field with text.
    TextBox,
    /// The digits 0 and 1.
    Digits,
    /// A box with an arrow, for a field with choices.
    ChoiceBox,
    DoubleLeft,
    DoubleRight,
    /// A turn back, for what comes out of the archive.
    Unarchive,
    Subtasks,
    Paste,
    /// Arrows up and down.
    Move,
    Upload,
    AddReaction,
    Alert,
    ArrowDown,
    Forward,
    Reply,
    Audio,
    Bookmark,
    Document,
    CloudUp,
    CloudDown,
    Download,
    Image,
    Minus,
    Play,
    Pause,
    Volume,
    VolumeOff,
    Table,
    Close,
    Hash,
    Lock,
    Search,
    Send,
    Thread,
    Smile,
    More,
    /// Six dots, on what can be dragged.
    Grip,
    Down,
    Right,
    Left,
    Plus,
    Compose,
    Star,
    Starred,
    Bell,
    BellOff,
    People,
    Sidebar,
    List,
    Check,
    CheckList,
    Expand,
    Heading1,
    Heading2,
    Heading3,
    Info,
    Sliders,
    Offline,
    Home,
    HomeFilled,
    Dms,
    DmsFilled,
    BellFilled,
    Later,
    LaterFilled,
    Dots,
    /// Nine dots, for apps.
    Apps,
    Clock,
    Help,
    Drafts,
    Schedule,
    Burger,
    Peace,
    Files,
    Archive,
    Pin,
    Filter,
    AddPerson,
    Mention,
    Trash,
    External,
    Copy,
    Gear,
    Sort,
    ArrowLeft,
    ArrowRight,
    Eye,
    EyeOff,
    CaretDown,
    /// A triangle with an exclamation mark.
    Warning,
    CaretUp,
    CaretRight,
    CaretLeft,
    Bold,
    BulletList,
    Code,
    CodeBlock,
    Edit,
    File,
    Italic,
    Link,
    Mute,
    NumberList,
    Paperclip,
    Person,
    PersonOff,
    /// The letter T, for the words of a message.
    Letter,
    Keyboard,
    Gift,
    Lifebuoy,
    Quote,
    Retry,
    Strike,
    Text,
    Unread,
    Underline,
    Bolt,
    Megaphone,
    Leaf,
    Plane,
    Ball,
    Bulb,
    Flag,
    Slack,
    Mail,
    Phone,
    HashBox,
    HeartFilled,
    Canvas,
    /// A canvas that does not exist yet.
    AddCanvas,
    /// Emails that arrive in a channel.
    MailIn,
    BellRing,
    Headphones,
    Bubble,
    BubbleFilled,
    Folder,
    Directory,
    CheckBox,
    FilesFilled,
    ArrowUp,
    Calendar,
    Divider,
    Laptop,
    Mic,
    Paragraph,
    SendNow,
    Slash,
    Glasses,
    /// Text in a file.
    Snippet,
    Video,
    Heading(u8),
    Vip,
    /// Leaves a mode.
    Exit,
    /// The letters alone, for the filled mark.
    VipLetters,
    Rail,
    /// Two companies in one conversation.
    Shared,
    Brush,
    Message,
    Globe,
    CheckCircle,
    /// Opens something in the side pane.
    Pane,
    /// Two cards side by side, with an arrow to the second one.
    Split,
    Group,
    Board,
    Wrap,
    AddComment,
    Plug,
    Puzzle,
    /// Starts a workflow.
    Run,
    /// A ruler across a pencil.
    Tools,
    Building,
    /// A building with a line through it, for somebody without an account.
    Outsider,
    Connect,
    Sun,
    Moon,
    MicFilled,
    MicOff,
    /// How strong a connection is.
    Signal,
    Grow,
    Shrink,
    Up,
    MessageFilled,
    /// They point to the top and the bottom left corner.
    Pencil,
    Pen,
    Screen,
    VideoOff,
    /// A page in front of another one, with an arrow out of it.
    NewWindow,
    VideoFilled,
    /// A variable of a workflow.
    Braces,
    Branch,
    AddBranch,
    Form,
    History,
    Radio,
    Webhook,
    Badge,
    Map,
}

impl Icon {
    const fn path(self) -> &'static str {
        match self {
            Self::AddReaction => {
                "M16.2 9.2A6.8 6.8 0 1 1 10.8 3.8M7 11.5a3.5 3.5 0 0 0 6 0M7.5 8v.5M12 8v.5M15.5 2.5v5M13 5h5"
            }
            Self::TextBox => "M3 6V3.500h7V6M6.500 3.500v6M11.500 5H17v11.500H3.500V11",
            Self::Digits => {
                "M6.500 5A2.500 2.500 0 0 0 4 7.500v5a2.500 2.500 0 0 0 5 0v-5A2.500 2.500 0 0 0 6.500 5zM12 7l2.500-2v10M12 15h5"
            }
            Self::ChoiceBox => {
                "M3 5a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM7 9l3 3 3-3"
            }
            Self::DoubleLeft => "M10 5l-5 5 5 5M15.500 5l-5 5 5 5",
            Self::DoubleRight => "M10 5l5 5-5 5M4.500 5l5 5-5 5",
            Self::Upload => "M10 13V3.500M6 7l4-4 4 4M3.500 16.500h13",
            Self::Subtasks => {
                "M4 3.500v9a2 2 0 0 0 2 2h4M4 7.500h6M12 5.500h5v4h-5zM12 12.500h5v4h-5z"
            }
            Self::Paste => "M7 4H4.500v13h11V4H13M7 2.500h6v3H7z",
            Self::Move => "M10 3v14M7 6l3-3 3 3M7 14l3 3 3-3",
            Self::Unarchive => "M3 4h14v3.500H3zM4 7.500V16h12V7.500M10 14V9.500M8 11.500l2-2 2 2",
            Self::Alert => "M10 3L2.5 16.5h15zM10 8.5v3.5M10 14.3v.1",
            Self::Forward => {
                "M11.5 4l5.500 5-5.500 5v-3c-4.200 0-6.700 1.300-8.500 4.300.2-5 3.400-8 8.500-8.300z"
            }
            Self::Reply => {
                "M10 3.300a6.500 6.500 0 1 1-3 12.200l-3.600.9 1-3.300A6.500 6.500 0 0 1 10 3.300zM7.200 8.500h5.800M7.200 11.400h4"
            }
            Self::ArrowDown => "M10 4v12M5 11l5 5 5-5",
            Self::Audio => "M4 8.5v3M7 6v8M10 3.5v13M13 6v8M16 8.5v3",
            Self::Bookmark => "M5.5 3.5h9v13L10 13l-4.5 3.5z",
            Self::Document => "M5 2.5h6.5L15.5 6.5v11h-10.5zM11.5 2.5v4h4M7.5 10h5M7.5 13h5",
            Self::Download => "M10 3v9.5M6 9l4 4 4-4M3.5 16.5h13",
            Self::Image => "M3 4h14v12H3zM3 13l4-4 3.5 3.5L13 10l4 4M13 7.3v.1",
            Self::CloudUp => {
                "M6 15.500h-.500a3.700 3.700 0 0 1-.6-7.300 5.200 5.200 0 0 1 10.200 0 3.700 3.700 0 0 1-.6 7.300H14M10 17v-6.500M7.500 12.700L10 10.200l2.500 2.500"
            }
            Self::CloudDown => {
                "M6 15.500h-.500a3.700 3.700 0 0 1-.6-7.300 5.200 5.200 0 0 1 10.200 0 3.700 3.700 0 0 1-.6 7.300H14M10 10v6.700M7.500 14.300l2.500 2.500 2.500-2.500"
            }
            Self::Minus => "M4 10h12",
            Self::Play => "M6.5 4l9 6-9 6z",
            Self::Pause => "M7 4.500v11M13 4.500v11",
            Self::Volume => {
                "M3.500 8v4h2.500l4 3.500v-11l-4 3.500zM13 7.500a3.500 3.500 0 0 1 0 5M15 5a7 7 0 0 1 0 10"
            }
            Self::VolumeOff => "M3.500 8v4h2.500l4 3.500v-11l-4 3.500zM13.500 8l4 4M17.500 8l-4 4",
            Self::Table => "M3.5 4h13v12h-13zM3.5 8h13M3.5 12h13M8.5 4v12",
            Self::Close => "M5 5l10 10M15 5L5 15",
            Self::Hash => {
                "M8.2 3.2L6 16.800M14 3.200l-2.200 13.600M3.600 7.300h13.600M2.800 12.700h13.600"
            }
            Self::Lock => {
                "M4.800 8.800h10.400a.8.8 0 0 1 .8.8v6.600a.8.8 0 0 1-.8.8H4.800a.8.8 0 0 1-.8-.8V9.600a.8.8 0 0 1 .8-.8zM6.800 8.800V6.200a3.200 3.200 0 0 1 6.400 0v2.600"
            }
            Self::Search => {
                "M8.900 15.300a6.400 6.400 0 1 0 0-12.800 6.400 6.400 0 0 0 0 12.800zM13.500 13.500l3.800 3.800"
            }
            Self::Send => "M3 10L17 3l-4 14-3-6zM10 11l7-8",
            Self::Bubble => {
                "M10 17.200a7.200 7.200 0 1 1 7.200-7.200c0 1.600-.400 2.900-1.200 4.100l1 3-3-.900c-1.200.600-2.500 1-4 1z"
            }
            Self::Thread => {
                "M10 17.200a7.200 7.200 0 1 1 7.200-7.200c0 1.600-.400 2.900-1.200 4.100l1 3-3-.900c-1.200.600-2.500 1-4 1zM6.800 8.500h6.400M6.800 11.500h4.200"
            }
            Self::Smile => {
                "M10 18.200a8.200 8.200 0 1 0 0-16.400 8.200 8.200 0 0 0 0 16.400zM5.900 11.400c.8 2.200 2.300 3.200 4.100 3.200s3.300-1 4.100-3.200M7.200 7.200v.800M12.800 7.200v.800"
            }
            Self::More => "M10 4.300v.01M10 10v.01M10 15.700v.01",
            Self::Down => "M5.700 8l4.300 4.300L14.300 8",
            Self::Right => "M8 5.700l4.300 4.300L8 14.300",
            Self::Left => "M12 5.700L7.700 10l4.300 4.300",
            Self::CheckList => {
                "M9.500 5.500H17M9.500 14.500H17M3 5.500l1.500 1.500L7 4M3 14.500l1.500 1.500L7 13"
            }
            Self::Expand => {
                "M11.500 3.500h5v5M16.500 3.500l-6 6M8.500 16.500h-5v-5M3.500 16.500l6-6"
            }
            Self::Heading1 => "M3 4.500v11M10 4.500v11M3 10h7M13.500 9l2.500-1.500v8",
            Self::Heading2 => {
                "M3 4.500v11M10 4.500v11M3 10h7M13 9.500c.4-2.500 4-2.300 4 0 0 1.800-4 6-4 6h4.200"
            }
            Self::Heading3 => {
                "M3 4.500v11M10 4.500v11M3 10h7M13 8h4l-2.300 3c3.300 0 3.200 4.500.1 4.500-1 0-1.600-.4-2-1.200"
            }
            Self::Plus => "M10 4v12M4 10h12",
            Self::Compose => {
                "M10.500 3.200H5.500a2.300 2.300 0 0 0-2.300 2.300v9a2.300 2.300 0 0 0 2.300 2.300h9a2.300 2.300 0 0 0 2.300-2.300v-4.500M8.300 11.700l.6-2.600 6.600-6.600a1.400 1.400 0 0 1 2 2l-6.600 6.600z"
            }
            Self::Star | Self::Starred => {
                "M10 2.500l2 4.900 5.300.4-4 3.500 1.200 5.200a.4.4 0 0 1-.6.4L10 14.100l-3.900 2.800a.4.4 0 0 1-.6-.4l1.200-5.200-4-3.500 5.300-.4z"
            }
            Self::Bell | Self::BellFilled => {
                "M10 2.500a4.700 4.700 0 0 0-4.700 4.600c0 3.300-.8 5-2.300 6.700a.6.6 0 0 0 .4 1h13.200a.6.6 0 0 0 .4-1c-1.500-1.700-2.300-3.400-2.300-6.700A4.700 4.700 0 0 0 10 2.500zM7.800 15a2.250 2.250 0 0 0 4.400 0"
            }
            Self::BellOff => {
                "M10 2.500a4.700 4.700 0 0 0-4.700 4.600c0 3.300-.8 5-2.300 6.700a.6.6 0 0 0 .4 1h13.200a.6.6 0 0 0 .4-1c-1.500-1.700-2.300-3.400-2.300-6.700A4.700 4.700 0 0 0 10 2.500zM7.800 15a2.250 2.250 0 0 0 4.400 0M3 2.500l14 15"
            }
            Self::People => {
                "M7.5 10a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM2 16.5c.5-3 2.5-4.5 5.5-4.5s5 1.5 5.5 4.5M13 4.3a3 3 0 0 1 0 5.4M15 12.3c1.7 .7 2.7 2.1 3 4.2"
            }
            Self::Sidebar => "M3 4h14v12H3zM8 4v12",
            Self::List => "M4 5v.01M4 10v.01M4 15v.01M8 5h9M8 10h9M8 15h9",
            Self::Check => "M4 10.5l4 4 8-9",
            Self::Info => "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM10 9.5v4M10 6.5v.01",
            Self::Sliders => {
                "M3 5h7.400M13.600 5H17M10.400 5a1.600 1.600 0 1 0 3.200 0a1.600 1.600 0 1 0-3.200 0M3 10h2.400M8.600 10H17M5.400 10a1.600 1.600 0 1 0 3.200 0a1.600 1.600 0 1 0-3.200 0M3 15h7.400M13.600 15H17M10.400 15a1.600 1.600 0 1 0 3.200 0a1.600 1.600 0 1 0-3.200 0"
            }
            Self::Home | Self::HomeFilled => {
                "M3.900 8.200L9.300 3.300a1 1 0 0 1 1.400 0l5.400 4.900 1.100 1M3.900 8.200l-1.100 1M4 8.500v6.300A2.200 2.200 0 0 0 6.200 17h7.600a2.200 2.200 0 0 0 2.200-2.200V8.500M12.300 11.600v.01"
            }
            Self::Dms | Self::DmsFilled => {
                "M7.300 5.400a4.900 4.900 0 0 1 9.700 1.100c0 1.100-.3 2.100-.9 2.900l.9 3.300h-3M7.500 7.200a5 5 0 0 1 0 10H2.700l.7-3a5 5 0 0 1 4.100-7z"
            }
            Self::Later | Self::LaterFilled => {
                "M5.500 3h9a.7.7 0 0 1 .7.7V17L10 13.200 4.800 17V3.700a.7.7 0 0 1 .7-.7z"
            }
            Self::Grip => {
                "M7.500 5v.01M7.500 10v.01M7.500 15v.01M12.500 5v.01M12.500 10v.01M12.500 15v.01"
            }
            Self::Dots => "M4.500 10v.01M10 10v.01M15.500 10v.01",
            Self::Apps => {
                "M4.1 4.5h.8M9.6 4.5h.8M15.1 4.5h.8M4.1 10h.8M9.6 10h.8M15.1 10h.8M4.1 15.5h.8M9.6 15.5h.8M15.1 15.5h.8"
            }
            Self::Clock => "M10 18a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM10 6.200v4.400h4",
            Self::Help => {
                "M10 18a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM7.700 8a2.300 2.300 0 1 1 3.300 2.100c-.7.4-1 .8-1 1.500M10 14.200v.01"
            }
            Self::Drafts => "M3.500 3.700L17 10 3.500 16.300 5 10zM5 10h6",
            Self::Burger => {
                "M3 8.500a7 5.500 0 0 1 14 0zM2.800 11.300c1.200 0 1.200 1 2.400 1s1.200-1 2.400-1 1.200 1 2.400 1 1.200-1 2.400-1 1.200 1 2.400 1 1.200-1 2.400-1M3.200 14.300h13.600v.5a2 2 0 0 1-2 2H5.200a2 2 0 0 1-2-2zM8 5.800v.01M12 5.800v.01"
            }
            Self::Peace => {
                "M10 18a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM10 2v16M10 10l-5.600 5.700M10 10l5.600 5.700"
            }
            Self::Schedule => {
                "M17.700 8.600A8 8 0 1 0 9.500 18M10 5.500V10h4M13.300 12.800l4.900 2.600-4.900 2.600z"
            }
            Self::Files | Self::FilesFilled => {
                "M4.300 13.600a2.100 2.100 0 0 1-1.800-2.100V5a2.500 2.500 0 0 1 2.500-2.500h6.500a2.100 2.100 0 0 1 2.100 1.800M8 5.600h7a2.400 2.400 0 0 1 2.400 2.400v5.500l-4 4H8a2.400 2.400 0 0 1-2.400-2.400V8A2.400 2.400 0 0 1 8 5.600zM17.300 13.300h-2.300a1.700 1.700 0 0 0-1.700 1.700v2.300"
            }
            Self::Archive => "M3 4h14v3.500H3zM4 7.500V16h12V7.500M8 10.500h4",
            Self::Pin => {
                "M12.500 3l4.500 4.500-1.800.5-3 3 .3 3.200-1.300 1.300L5 9.500l1.300-1.300 3.200.3 3-3zM7.500 12.500L3.500 16.500"
            }
            Self::Filter => "M3 5.500h14M5.500 10h9M8 14.500h4",
            Self::AddPerson => {
                "M8 10a3.200 3.200 0 1 0 0-6.400A3.200 3.200 0 0 0 8 10zM2 17c.5-3 2.700-4.500 6-4.500 1.500 0 2.800.300 3.800 1M15 11.500v6M12 14.500h6"
            }
            Self::Mention => {
                "M13.300 10a3.300 3.300 0 1 1-6.600 0 3.300 3.300 0 0 1 6.600 0zM13.500 6.500v4.800c0 1.500.9 2.200 2.100 2.200 1.500 0 2.600-1.300 2.600-3.500a8.200 8.200 0 1 0-3.600 6.800"
            }
            Self::Trash => {
                "M3.500 5.500h13M8 5.500V3.500h4v2M5 5.500l.8 11h8.400l.8-11M8.500 8.500v5M11.500 8.500v5"
            }
            Self::External => "M8 4H4v12h12v-4M11 4h5v5M16 4l-7 7",
            Self::Copy => "M7 7h9v9H7zM4 13V4h9",
            Self::Gear => {
                "M10 12.500a2.500 2.500 0 1 0 0-5 2.500 2.500 0 0 0 0 5zM8.700 2.600a1.340 1.340 0 0 1 2.600 0l.2 1a.9.9 0 0 0 1.300.5l.9-.5a1.340 1.340 0 0 1 1.800 1.800l-.5.900a.9.9 0 0 0 .5 1.300l1 .3a1.340 1.340 0 0 1 0 2.500l-1 .3a.9.9 0 0 0-.5 1.300l.5.9a1.340 1.340 0 0 1-1.800 1.800l-.9-.5a.9.9 0 0 0-1.300.5l-.2 1a1.340 1.340 0 0 1-2.600 0l-.2-1a.9.9 0 0 0-1.300-.5l-.9.5a1.340 1.340 0 0 1-1.800-1.800l.5-.9a.9.9 0 0 0-.5-1.300l-1-.3a1.340 1.340 0 0 1 0-2.500l1-.3a.9.9 0 0 0 .5-1.300l-.5-.9a1.340 1.340 0 0 1 1.800-1.800l.9.5a.9.9 0 0 0 1.300-.5z"
            }
            Self::Warning => "M10 3.500 17.500 16.500h-15zM10 8.500v3.500M10 14.300v.01",
            Self::CaretDown => "M6 8.500l4 4.200 4-4.200z",
            Self::CaretUp => "M6 11.500l4-4.200 4 4.200z",
            Self::CaretRight => "M8.500 6l4.200 4-4.200 4z",
            Self::CaretLeft => "M11.500 6l-4.200 4 4.200 4z",
            Self::Eye => {
                "M2.500 10C4 6.800 6.700 5 10 5s6 1.800 7.500 5c-1.500 3.200-4.200 5-7.500 5s-6-1.800-7.500-5zM10 12.300a2.300 2.300 0 1 0 0-4.600 2.300 2.300 0 0 0 0 4.600z"
            }
            Self::EyeOff => {
                "M3 3l14 14M7.500 5.500A8 8 0 0 1 10 5c3.300 0 6 1.800 7.500 5a9.500 9.500 0 0 1-2 2.900M12.700 14.500A8 8 0 0 1 10 15c-3.300 0-6-1.800-7.500-5a9.500 9.500 0 0 1 2.700-3.500M8.300 8.300a2.300 2.300 0 0 0 3.300 3.300"
            }
            Self::ArrowLeft => "M16.800 10H3.200M9 4.500L3.200 10 9 15.500",
            Self::ArrowRight => "M3.200 10h13.600M11 4.500l5.800 5.500-5.800 5.500",
            Self::BellRing => {
                "M10 3.500a4.200 4.200 0 0 0-4.200 4.100c0 2.900-.7 4.500-2 6a.6.6 0 0 0 .4.900h11.600a.6.6 0 0 0 .4-.9c-1.300-1.500-2-3.100-2-6A4.200 4.200 0 0 0 10 3.500zM8 14.700a2 2 0 0 0 4 0M3 6.500a6.500 6.500 0 0 1 2.300-3.700M17 6.500a6.500 6.500 0 0 0-2.300-3.700"
            }
            Self::Canvas => {
                "M5 2.700h10a2.300 2.300 0 0 1 2.300 2.300v7.300l-5 5H5A2.300 2.300 0 0 1 2.700 15V5A2.300 2.300 0 0 1 5 2.700zM12.300 17v-3.200a1.500 1.500 0 0 1 1.500-1.500h3.200M6 6.800h8M6 10h5"
            }
            Self::AddCanvas => {
                "M10 2.700h5a2.300 2.300 0 0 1 2.300 2.300v7.300l-5 5H5A2.300 2.300 0 0 1 2.700 15v-5M12.300 17v-3.200a1.500 1.500 0 0 1 1.500-1.500h3.200M4.800 1.500v6M1.800 4.500h6"
            }
            Self::MailIn => {
                "M2.700 9V5.500A1.500 1.500 0 0 1 4.200 4h11.600a1.500 1.500 0 0 1 1.500 1.500v9a1.500 1.500 0 0 1-1.500 1.500H10M3.200 4.800 10 10.300l6.800-5.500M2.500 17l5-5M4 12h3.500v3.500"
            }
            Self::HeartFilled => {
                "M10 16.500C6.500 13.900 3.500 11.200 3.500 8a3.300 3.300 0 0 1 6.500-1.100A3.300 3.300 0 0 1 16.500 8c0 3.200-3 5.900-6.500 8.500z"
            }
            Self::HashBox => {
                "M5.300 2.700h9.400a2.600 2.600 0 0 1 2.600 2.600v9.400a2.600 2.600 0 0 1-2.600 2.600H5.300a2.600 2.600 0 0 1-2.600-2.600V5.300a2.600 2.600 0 0 1 2.600-2.600zM9 6l-1 8M12.500 6l-1 8M6.300 8.500h8M5.900 11.700h8"
            }
            Self::Headphones => {
                "M2.900 11V9.700a7.100 7.100 0 0 1 14.200 0V11M2.900 10.900h3.600a.9.9 0 0 1 .9.9v5.300H6a3.100 3.100 0 0 1-3.100-3.100zM17.100 10.900h-3.600a.9.9 0 0 0-.9.9v5.300H14a3.100 3.100 0 0 0 3.100-3.100z"
            }
            Self::BubbleFilled => "M10 3a7 7 0 1 0 0 14h6.700l-.9-3.200A7 7 0 0 0 10 3z",
            Self::Folder => {
                "M2.700 5.500a1.500 1.500 0 0 1 1.500-1.500h3.300l2 2.300h6.300a1.500 1.500 0 0 1 1.500 1.500v6.700a1.500 1.500 0 0 1-1.500 1.500H4.200a1.500 1.500 0 0 1-1.500-1.500zM2.700 9h14.600"
            }
            Self::Directory => {
                "M5 2.700h10a1.800 1.800 0 0 1 1.800 1.800v11a1.800 1.800 0 0 1-1.800 1.800H5a1.800 1.800 0 0 1-1.800-1.800v-11A1.800 1.800 0 0 1 5 2.700zM10 9.500a1.700 1.700 0 1 0 0-3.400 1.700 1.700 0 0 0 0 3.400zM6.700 13.800c.3-1.600 1.500-2.400 3.300-2.400s3 .8 3.300 2.400"
            }
            Self::CheckBox => {
                "M17 9.500v5.200a2.300 2.300 0 0 1-2.300 2.300H5.300A2.300 2.300 0 0 1 3 14.700V5.300A2.300 2.300 0 0 1 5.300 3h7.200M7 9.500l3 3 7-8"
            }
            Self::ArrowUp => "M10 16V4M5 9l5-5 5 5",
            Self::Sort => "M7 13V3.500M4 6.500l3-3 3 3M13 7v9.500M10 13.500l3 3 3-3",
            Self::Offline => {
                "M3 3l14 14M5 10.500a7 7 0 0 1 3-1.800M10 15.500v.01M2.5 7.500a11 11 0 0 1 4-2.300M13 9.200a7 7 0 0 1 2 1.300M10 4.500c2.8 0 5.5 1 7.5 3M7.5 13a3.5 3.5 0 0 1 5 0"
            }
            Self::Bold => "M6 3.5h4.6a3.1 3.1 0 0 1 0 6.3H6zM6 9.8h5.4a3.3 3.3 0 0 1 0 6.7H6z",
            Self::BulletList => "M8 5h9M8 10h9M8 15h9M3.7 5v.01M3.7 10v.01M3.7 15v.01",
            Self::Code => "M5.800 6L1.800 10l4 4M14.200 6l4 4-4 4M11.500 5.500l-3 9",
            Self::CodeBlock => {
                "M4 3.200L1.800 5.500 4 7.800M9.500 3.200l2.200 2.300-2.200 2.300M7.500 2.800l-1.500 5.400M14 3.500h2A1.500 1.500 0 0 1 17.500 5v10.500a1.500 1.500 0 0 1-1.500 1.500H5.500A1.500 1.500 0 0 1 4 15.500V11"
            }
            Self::Edit => {
                "M3.5 16.5l.9-3.7L13.6 3.6a1.7 1.7 0 0 1 2.4 0l.4.4a1.7 1.7 0 0 1 0 2.4L7.2 15.6zM12 5.2L14.8 8"
            }
            Self::File => {
                "M5.5 2.5h6l3.5 3.5v10a1.5 1.5 0 0 1-1.5 1.5h-8A1.5 1.5 0 0 1 4 16V4a1.5 1.5 0 0 1 1.5-1.5zM11.5 2.5V6H15"
            }
            Self::Italic => "M8.5 3.5h6M5.5 16.5h6M11.8 3.5l-3.6 13",
            Self::Link => {
                "M8.5 11.5a3.2 3.2 0 0 0 4.6 0l2.7-2.7a3.25 3.25 0 0 0-4.6-4.6L10 5.4M11.5 8.5a3.2 3.2 0 0 0-4.6 0l-2.7 2.7a3.25 3.25 0 0 0 4.6 4.6L10 14.6"
            }
            Self::Mute => {
                "M10 3.2a4.6 4.6 0 0 0-4.6 4.6c0 3.4-1.7 5-1.7 5h12.6s-1.7-1.6-1.7-5A4.6 4.6 0 0 0 10 3.2zM8.5 15.8a1.7 1.7 0 0 0 3 0M3 3l14 14"
            }
            Self::NumberList => {
                "M9 5h8M9 10h8M9 15h8M3.2 3.8l1.3-.8v4.2M3 12.4c.3-1 2.4-1 2.4.3 0 .8-2.4 2.6-2.4 2.6h2.5"
            }
            Self::Paperclip => {
                "M14.8 9.2l-5.3 5.3a3.3 3.3 0 0 1-4.7-4.7l6-6a2.2 2.2 0 0 1 3.1 3.1l-5.8 5.8a1.1 1.1 0 0 1-1.6-1.6l5-5"
            }
            Self::Person => {
                "M10 10a3.3 3.3 0 1 0 0-6.6A3.3 3.3 0 0 0 10 10zM3.8 17c.4-3.2 3-4.6 6.2-4.6s5.8 1.4 6.2 4.6"
            }
            Self::Letter => "M4.500 6.500V4h11v2.500M10 4v12M8 16h4",
            Self::PersonOff => {
                "M11.500 9.200a3.400 3.400 0 1 0-3.300 0M2.500 16.200h5.700M2.500 16.200c.2-2.900 2.200-4.300 5.700-7M14 17.800a3.900 3.900 0 1 0 0-7.800 3.900 3.900 0 0 0 0 7.800zM11.300 16.600l5.400-5.400"
            }
            Self::Keyboard => {
                "M3.500 5h13a1.500 1.500 0 0 1 1.500 1.500v7a1.500 1.500 0 0 1-1.500 1.500h-13A1.500 1.500 0 0 1 2 13.500v-7A1.500 1.500 0 0 1 3.500 5zM5 8h.01M7.500 8h.01M10 8h.01M12.500 8h.01M15 8h.01M5 10.200h.01M7.500 10.200h.01M10 10.200h.01M12.500 10.200h.01M15 10.200h.01M7 12.600h6"
            }
            Self::Gift => {
                "M3 7h14v3.500H3zM4.200 10.500h11.600V17H4.200zM10 7v10M10 7C8.500 7 6 6.200 6 4.500 6 3 8 2.500 9 4c.5.8 1 2 1 3zM10 7c1.500 0 4-.8 4-2.500 0-1.500-2-2-3-.5-.5.8-1 2-1 3z"
            }
            Self::Lifebuoy => {
                "M10 17.500a7.500 7.500 0 1 0 0-15 7.500 7.500 0 0 0 0 15zM10 13.300a3.300 3.300 0 1 0 0-6.600 3.300 3.300 0 0 0 0 6.600zM4.700 4.700l3 3M15.300 4.700l-3 3M4.700 15.300l3-3M15.300 15.300l-3-3"
            }
            Self::Quote => "M4 4v12M8 6h9M8 10h9M8 14h6",
            Self::Split => {
                "M4.800 7.300h3.700a1.800 1.800 0 0 1 1.800 1.800v5.700a1.800 1.800 0 0 1-1.800 1.800h-3.700a1.800 1.800 0 0 1-1.800-1.800v-5.700a1.800 1.800 0 0 1 1.800-1.800zM14.700 7.300a1.900 1.900 0 0 1 1.900 1.900v5.500a1.900 1.900 0 0 1-3.800 0v-5.500a1.900 1.900 0 0 1 1.900-1.900zM3.200 11.300l3.700-3.700M3.700 15l6.200-6.200M7 16.200l3.100-3.100M5.700 4.800c1-2.300 5.800-2.700 7.800.300M14.200 2.400v3.200h-3.200"
            }
            Self::Pane => {
                "M4.500 3.500h11a1.500 1.500 0 0 1 1.500 1.500v10a1.500 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 3 15V5a1.500 1.500 0 0 1 1.500-1.500zM11 3.500v13M13.500 7h1M13.500 10h1"
            }
            Self::Group => {
                "M3.500 3.500h5v5h-5zM11.500 3.500h5v5h-5zM3.500 11.500h5v5h-5zM11.500 11.500h5v5h-5z"
            }
            Self::Board => {
                "M4 3.500h4a.5.5 0 0 1 .5.5v8a.5.5 0 0 1-.5.5H4a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5zM4 15v1.500h4.500V15M12 3.500h4a.5.5 0 0 1 .5.5v3a.5.5 0 0 1-.5.5h-4a.5.5 0 0 1-.5-.5V4a.5.5 0 0 1 .5-.5zM12 10.500h4a.5.5 0 0 1 .5.5v5a.5.5 0 0 1-.5.5h-4a.5.5 0 0 1-.5-.5v-5a.5.5 0 0 1 .5-.5z"
            }
            Self::Wrap => "M16.500 5v3a3 3 0 0 1-3 3H4M7.500 7.500L4 11l3.500 3.500",
            Self::AddComment => {
                "M10 3a7 7 0 1 0 0 14h6.700l-.9-3.200A7 7 0 0 0 10 3zM10 7v6M7 10h6"
            }
            Self::Retry => "M15.8 8A6.2 6.2 0 1 0 16.2 11M16.3 3.8V8h-4.2",
            Self::Strike => {
                "M3 10h14M14 6.3C13.6 4.6 12 3.5 10 3.5c-2.3 0-4 1.2-4 3 0 1.5 1 2.3 2.6 2.9M6 13.5c.3 1.9 1.9 3 4.1 3 2.4 0 4.2-1.2 4.2-3.2 0-.7-.2-1.3-.6-1.8"
            }
            Self::Text => {
                "M1.800 16L6 4l4.200 12M3.100 12.300h5.800M17.800 9v7M17.800 12.500c0 2-1.200 3.500-2.900 3.500s-2.900-1.500-2.900-3.500S13.200 9 14.900 9s2.900 1.500 2.900 3.500z"
            }
            Self::Underline => "M6 3.5v6a4 4 0 0 0 8 0v-6M5 17h10",
            Self::Run => "M6 4.200v11.600L15.500 10z",
            Self::Outsider => {
                "M5 14V4.500A1.500 1.500 0 0 1 6.500 3h7A1.500 1.500 0 0 1 14.600 3.500M15 7.500V17H7M10 17v-2.500M8 6.500v.01M11 6.500v.01M8 9.500v.01M12 13v.01M17 3L3 17"
            }
            Self::Building => {
                "M3.500 17V4.500A1.500 1.500 0 0 1 5 3h5a1.500 1.500 0 0 1 1.500 1.500V17M11.500 8H15a1.500 1.500 0 0 1 1.500 1.500V17M2 17h16M6.300 6.300v.01M8.800 6.300v.01M6.300 9.300v.01M8.800 9.300v.01M14 11.200v.01M14 13.700v.01M7.500 17v-3.500"
            }
            Self::Connect => {
                "M9.300 7L6.800 4.500 1.500 10l5.300 5.500L12 10M10.700 13l2.500 2.500L18.500 10l-5.300-5.500L8 10"
            }
            Self::Tools => {
                "M3 5.200L5.200 3 17 14.800 14.800 17zM6 8l1.300-1.300M12.700 14.700l1.300-1.300M12.300 5.700l2.400-2.400 2.300 2.300-2.400 2.400M7.700 10.300l-3.900 3.900L3 17l2.800-.8 3.900-3.900"
            }
            Self::Bolt => "M11.5 2.5L4.5 11.5h5l-1 6 7-9h-5z",
            Self::Megaphone => "M3 8v4h3l8 4V4L6 8zM16.8 8.2a3 3 0 0 1 0 3.6M6 12l1.2 4.5h2",
            Self::Leaf => "M4 16C3 8 8 3.5 16.5 3.5c.3 8.5-4 13-11 11.5M4 17c1.5-4 4-6.5 7.5-8.5",
            Self::Plane => {
                "M10 2.5c.9 0 1.4 1 1.4 2.2v3.1l5.6 3.5v1.6l-5.6-1.7v3.3l1.9 1.4v1.3L10 16.4l-3.3.8v-1.3l1.9-1.4v-3.3L3 12.9v-1.6l5.6-3.5V4.7C8.6 3.5 9.100 2.5 10 2.5z"
            }
            Self::Ball => {
                "M3.200 16.800c-1.400-5.200.6-12.600 13.600-13.600 1.400 5.200-.6 12.600-13.600 13.600zM7.300 12.700l5.400-5.400M8 9.800l2.200 2.200M9.800 8l2.200 2.200"
            }
            Self::Bulb => {
                "M7.500 14.500c0-2-2.500-3-2.500-6a5 5 0 0 1 10 0c0 3-2.500 4-2.500 6zM8 17.300h4"
            }
            Self::Flag => "M4.500 17.500v-14M4.500 4c4-2 6.500 2 11 0v7.500c-4.500 2-7-2-11 0",
            Self::Mail => {
                "M4 4.5h12A1.500 1.500 0 0 1 17.500 6v8a1.500 1.500 0 0 1-1.500 1.500H4A1.500 1.500 0 0 1 2.500 14V6A1.500 1.500 0 0 1 4 4.500zM3 5.500l7 5.500 7-5.500"
            }
            Self::Phone => {
                "M4 3.500h3l1.500 4-2 1.500a10 10 0 0 0 4.500 4.500l1.500-2 4 1.500v3c0 .600-.500 1-1 1A12.500 12.500 0 0 1 3 4.500c0-.500.400-1 1-1z"
            }
            Self::Calendar => {
                "M4.5 4h11a1.500 1.500 0 0 1 1.500 1.500v10a1.500 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 3 15.500v-10A1.500 1.500 0 0 1 4.500 4zM3 8h14M6.800 11v.01M10 11v.01M13.200 11v.01M6.800 14v.01M10 14v.01M13.200 14v.01"
            }
            Self::Divider => "M2.500 10h15M5 7V4h10v3M5 13v3h10v-3",
            Self::Laptop => {
                "M5.500 3.500h9a1 1 0 0 1 1 1V11h-11V4.500a1 1 0 0 1 1-1zM4.500 11L2.500 16.500h15L15.500 11M6.500 13.800v.01M9 13.800v.01M11.300 13.800v.01M13.500 13.800v.01"
            }
            Self::Mic => {
                "M10 3a2.500 2.500 0 0 1 2.500 2.500v4a2.500 2.500 0 0 1-5 0v-4A2.500 2.500 0 0 1 10 3zM4.500 9.500a5.500 5.500 0 0 0 11 0M10 15v2.500M7 17.500h6"
            }
            Self::Paragraph => {
                "M9.500 16.500v-13M13.500 16.500v-13M16 3.500H8a3.500 3.500 0 0 0 0 7h1.500"
            }
            Self::SendNow => {
                "M3.300 3.200L17.500 9.700a.35.35 0 0 1 0 .6L3.300 16.800a.4.4 0 0 1-.550-.480L4.200 11.500 11 10 4.200 8.500 2.750 3.700a.4.4 0 0 1 .550-.500z"
            }
            Self::Glasses => "M2.500 8h15M3 8v2.500a3 3 0 0 0 6 0V8M11 8v2.500a3 3 0 0 0 6 0V8",
            Self::Slash => {
                "M4.500 3h11A1.500 1.500 0 0 1 17 4.500v11a1.500 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 3 15.500v-11A1.500 1.500 0 0 1 4.500 3zM12 6.500l-4 7"
            }
            Self::Snippet => {
                "M2.500 3h6M5.500 3v6M11.500 4.500h4A1.500 1.500 0 0 1 17 6v8.500a1.500 1.500 0 0 1-1.500 1.500H5a1.500 1.500 0 0 1-1.500-1.500V12"
            }
            Self::Video => {
                "M3.500 5h8A1.500 1.500 0 0 1 13 6.500v7a1.500 1.500 0 0 1-1.500 1.500h-8A1.500 1.500 0 0 1 2 13.500v-7A1.500 1.500 0 0 1 3.500 5zM13 9l5-3v8l-5-3"
            }
            Self::Heading(1) => "M2.500 5v10M9 5v10M2.500 10H9M12.500 11.500l2-1.500v6M12.500 16h4",
            Self::Heading(2) => {
                "M2.500 5v10M9 5v10M2.500 10H9M12.500 11.500c.3-2 3.800-2 3.800.3 0 1.500-3.800 4.200-3.800 4.200h4"
            }
            Self::Heading(_) => {
                "M2.500 5v10M9 5v10M2.500 10H9M12.500 10.500h3.600l-2.100 2.300c3.300 0 3 3.400.4 3.400-1 0-1.700-.4-2-1.200"
            }
            Self::Vip => {
                "M4.5 3h11A1.5 1.5 0 0 1 17 4.5v11a1.5 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 3 15.500v-11A1.500 1.500 0 0 1 4.500 3zM5.500 8l1.500 4 1.500-4M10.500 8v4M12.500 12V8h1a1.200 1.200 0 0 1 0 2.400h-1"
            }
            Self::Exit => {
                "M10.500 3.500H6A1.500 1.500 0 0 0 4.500 5v10A1.500 1.500 0 0 0 6 16.500h4.500M8.500 10h8.300M13.800 6.800L17 10l-3.200 3.200"
            }
            Self::VipLetters => {
                "M5 7.700l1.700 4.600 1.700-4.600M10.600 7.700v4.600M13 12.300V7.700h1.200a1.400 1.400 0 0 1 0 2.800h-1.200"
            }
            Self::Shared => {
                "M7.500 4.500L2 10l5.500 5.500L13 10zM12.500 4.500L7 10l5.500 5.500L18 10z"
            }
            Self::Rail => {
                "M6 3h3.500v3.500H6zM6 8.300h3.500v3.500H6zM6 13.500h3.500V17H6zM13.500 3v14"
            }
            Self::Brush => {
                "M8.500 11.500C11 7 14 4 17 3c-1 3-4 6-8.500 8.500zM8.300 11.300c-2.600-.600-4 1-4 2.700 0 1.500-1.300 2-1.300 2 3.500 1.300 7 .200 7-2.500 0-1-.600-1.800-1.700-2.200z"
            }
            // The lines are holes: they turn the other way than the bubble.
            Self::MessageFilled => {
                "M10 1.700a8.200 8.200 0 1 0 3.300 15.700l5 .9-1-4.800A8.200 8.200 0 0 0 10 1.700zM6.200 7.600h7.600V9H6.200zM6.200 10.800h5.600v1.400H6.200z"
            }
            Self::Message => {
                "M10 2.300a7.600 7.600 0 1 0 3.200 14.500l4.200.8-.8-4.200A7.600 7.600 0 0 0 10 2.300zM6.200 8.300h7.600M6.200 11.500h5.600"
            }
            Self::Globe => {
                "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM3 10h14M10 3c-4.500 4-4.500 10 0 14M10 3c4.500 4 4.500 10 0 14"
            }
            Self::CheckCircle => {
                "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM7 10.200l2.200 2.200 4-4.400"
            }
            Self::Plug => {
                "M3 17l3-3M8 7.500l4.500 4.500-1.500 1.500a3.600 3.600 0 0 1-5 0 3.600 3.600 0 0 1 0-5zM10 7l3-3M13 10l3-3M7 6.500l6.500 6.500"
            }
            Self::Puzzle => {
                "M4 6.500h3.300a2 2 0 1 1 3.700 0H14v3.300a2 2 0 1 1 0 3.700V17H4v-3.500a2 2 0 1 0 0-3.700z"
            }
            Self::Sun => {
                "M10 13.500a3.500 3.500 0 1 0 0-7 3.500 3.500 0 0 0 0 7zM10 2v1.500M10 16.500V18M2 10h1.500M16.500 10H18M4.300 4.300l1.100 1.100M14.600 14.600l1.100 1.100M4.300 15.700l1.100-1.100M14.600 5.400l1.100-1.100"
            }
            Self::Moon => "M16.500 11.800A7 7 0 0 1 8.200 3.500a7 7 0 1 0 8.300 8.300z",
            Self::MicFilled => {
                "M10 3a2.500 2.500 0 0 1 2.500 2.500v4a2.500 2.500 0 0 1-5 0v-4A2.500 2.500 0 0 1 10 3z"
            }
            Self::MicOff => {
                "M12.500 8V5.500a2.500 2.500 0 0 0-5 0V9.500a2.500 2.500 0 0 0 .5 1.500M4.500 9.500a5.500 5.500 0 0 0 1.400 3.700M9 12a2.500 2.500 0 0 0 3.300-1.600M8 14.600a5.500 5.500 0 0 0 7.500-5.100M10 15v2.500M7 17.500h6M16.500 3L3.500 17"
            }
            Self::Signal => {
                "M2 14.500h2V17H2zM6.500 11.500h2V17h-2zM11 8h2v9h-2zM15.500 3.500h2V17h-2z"
            }
            Self::Pen => {
                "M2.500 17.500l1.400-5.300 9.300-9.300a1.900 1.900 0 0 1 2.700 0l1.200 1.200a1.900 1.900 0 0 1 0 2.700L7.800 16.100zM7.800 16.100L6.300 13.700 3.900 12.200M10.900 5.200l3.900 3.900"
            }
            Self::Pencil => {
                "M2.500 2.500l1.400 5.300 9.300 9.300a1.900 1.900 0 0 0 2.700 0l1.200-1.200a1.900 1.900 0 0 0 0-2.700L7.800 3.900zM7.800 3.900L6.300 6.300 3.900 7.800M10.900 14.800l3.900-3.900"
            }
            Self::Screen => {
                "M3.500 3.500h13a1 1 0 0 1 1 1v8a1 1 0 0 1-1 1h-13a1 1 0 0 1-1-1v-8a1 1 0 0 1 1-1zM10 13.500v3M6 17h8"
            }
            Self::NewWindow => {
                "M9 2.500h7a1.500 1.500 0 0 1 1.500 1.500v7a1.500 1.500 0 0 1-1.500 1.500H9A1.500 1.500 0 0 1 7.500 11V4A1.500 1.500 0 0 1 9 2.500zM7.500 7.500H4A1.500 1.500 0 0 0 2.500 9v7A1.500 1.500 0 0 0 4 17.500h7a1.500 1.500 0 0 0 1.500-1.500v-3.500M11 5.500h3.500V9M14.200 5.800L10.500 9.500M2.800 12.200l4-4M3 16.500l5-4M7.500 17l4-4"
            }
            Self::VideoOff => {
                "M11.500 4H3.500A1.500 1.500 0 0 0 2 5.500V14M6.500 16h5a1.500 1.500 0 0 0 1.500-1.500V9M13 12.500l5 3v-10l-2 1.200M15.500 2.500L2.500 17.500"
            }
            Self::VideoFilled => {
                "M4 4h7.500A1.500 1.500 0 0 1 13 5.500v9a1.500 1.500 0 0 1-1.500 1.500H4a1.500 1.500 0 0 1-1.500-1.500v-9A1.500 1.500 0 0 1 4 4zM14.500 8.500l3.500-2.500v8l-3.500-2.500z"
            }
            Self::Grow => {
                "M4 3.500h12a1.500 1.500 0 0 1 1.500 1.500v10a1.500 1.500 0 0 1-1.500 1.500H4A1.500 1.500 0 0 1 2.500 15V5A1.500 1.500 0 0 1 4 3.500z"
            }
            Self::Shrink => {
                "M4 3.500h12a1.500 1.500 0 0 1 1.500 1.500v10a1.500 1.500 0 0 1-1.500 1.500H4A1.500 1.500 0 0 1 2.500 15V5A1.500 1.500 0 0 1 4 3.500z"
            }
            Self::Braces => {
                "M7.500 4H7A1.700 1.700 0 0 0 5.300 5.700V8A1.800 1.800 0 0 1 3.500 10 1.800 1.800 0 0 1 5.300 12v2.300A1.700 1.700 0 0 0 7 16h.500M12.500 4h.500a1.700 1.700 0 0 1 1.700 1.700V8a1.800 1.800 0 0 0 1.800 2 1.800 1.800 0 0 0-1.800 2v2.300A1.700 1.700 0 0 1 13 16h-.500"
            }
            Self::Branch => {
                "M5 7a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM5 17a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM15 17a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM5 7v6M15 13V7.500A2.500 2.500 0 0 0 12.500 5H9.500"
            }
            Self::AddBranch => {
                "M5 7a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM5 17a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM5 7v6M8.500 5h4A2.500 2.500 0 0 1 15 7.500V9.500M15 12v6M12 15h6"
            }
            Self::Form => {
                "M7.500 4H5.500A1.500 1.500 0 0 0 4 5.500v10A1.500 1.500 0 0 0 5.500 17h2.500M12.500 4h2A1.500 1.500 0 0 1 16 5.500V7M7.500 2.700h5v2.800h-5zM10.500 17.300l.500-2.600 5-5 2.100 2.100-5 5z"
            }
            Self::History => {
                "M4 6.500A7 7 0 1 1 3 10M3.500 3v3.800h3.800M10 6.500v3.800l2.700 1.500"
            }
            Self::Radio => {
                "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM10 12a2 2 0 1 0 0-4 2 2 0 0 0 0 4z"
            }
            Self::Webhook => {
                "M10 7.200a2.300 2.300 0 1 0 0-4.600 2.300 2.300 0 0 0 0 4.600zM4.800 16.700a2.300 2.300 0 1 0 0-4.600 2.300 2.300 0 0 0 0 4.600zM15.200 16.700a2.300 2.300 0 1 0 0-4.600 2.300 2.300 0 0 0 0 4.600zM8.900 7L6 12.300M11.100 7l2.900 5.300M7.200 14.400h5.600"
            }
            Self::Badge => {
                "M6 5.500h8A1.500 1.500 0 0 1 15.500 7v8.500A1.500 1.500 0 0 1 14 17H6a1.500 1.500 0 0 1-1.500-1.500V7A1.500 1.500 0 0 1 6 5.500zM8.500 5.500V3h3v2.500M7.500 14a2.500 2.500 0 0 1 5 0M10 9.500v.01"
            }
            Self::Map => {
                "M3 5.200l4.500-1.700 5 1.700L17 3.500v11.300l-4.500 1.700-5-1.700L3 16.500zM7.500 3.500v11.300M12.500 5.200v11.300"
            }
            Self::Up => "M5.700 12l4.300-4.300 4.300 4.300",
            Self::Slack => {
                "M8.300 3v5.300H3M17 8.300h-5.300V3M11.700 17v-5.300H17M3 11.700h5.300V17"
            }
            Self::Unread => "M10 17a7 7 0 1 1 5.2-11.7M10 10v.01M16 10.5v.01",
        }
    }

    pub fn el(self, size: f32, color: Color) -> El {
        thread_local! {
            /// To read a path costs more than the rest of a small button.
            static SHAPES: RefCell<FxHashMap<(Icon, [u32; 4]), Shape>> = RefCell::default();
        }
        let key = (self, [color.r, color.g, color.b, color.a].map(f32::to_bits));
        let shape = SHAPES.with_borrow_mut(|shapes| {
            // Colours that move, as in a fade, must not fill the memory.
            if shapes.len() > 2000 {
                shapes.clear();
            }
            let shape = shapes.entry(key).or_insert_with(|| self.shape(color));
            shape.clone()
        });
        canvas(shape).size(size, size)
    }

    fn shape(self, color: Color) -> Shape {
        let weight = if matches!(self, Self::Dots | Self::More | Self::Grip) {
            2.8
        } else if matches!(self, Self::Bold) {
            2.0
        } else {
            1.4
        };
        let weight = if matches!(self, Self::MessageFilled | Self::Signal) {
            0.0
        } else {
            weight
        };
        let mut shape = Shape::new().view_box(20.0, 20.0).stroke_svg(
            self.path(),
            weight,
            LineCap::Round,
            color,
        );
        if matches!(
            self,
            Self::Starred
                | Self::Play
                | Self::HomeFilled
                | Self::DmsFilled
                | Self::BellFilled
                | Self::LaterFilled
                | Self::CaretDown
                | Self::CaretUp
                | Self::SendNow
                | Self::CaretRight
                | Self::CaretLeft
                | Self::BubbleFilled
                | Self::MicFilled
                | Self::VideoFilled
                | Self::Signal
                | Self::MessageFilled
                | Self::FilesFilled
                | Self::HeartFilled
        ) {
            shape = shape.fill_area(&area(self.path()), color);
        }
        if self == Self::MicFilled {
            let stand = "M4.500 9.500a5.500 5.500 0 0 0 11 0M10 15v2.500M7 17.500h6";
            shape = shape.stroke_svg(stand, weight, LineCap::Round, color);
        }
        let corners = match self {
            Self::Grow => "M10.500 5.500H15.500V9.500zM4.500 10.500V14.500H9.500z",
            Self::Shrink => "M10.500 5.500V9.500H15.500zM4.500 10.500H9.500V14.500z",
            _ => "",
        };
        if !corners.is_empty() {
            shape = shape.fill_area(&area(corners), color);
        }
        shape
    }

    /// The icon a plugin names, such as `lock`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "add-reaction" => Self::AddReaction,
            "alert" => Self::Alert,
            "arrow-up" => Self::ArrowUp,
            "forward" => Self::Forward,
            "reply" => Self::Reply,
            "arrow-down" => Self::ArrowDown,
            "audio" => Self::Audio,
            "bookmark" => Self::Bookmark,
            "document" => Self::Document,
            "download" => Self::Download,
            "image" => Self::Image,
            "minus" => Self::Minus,
            "play" => Self::Play,
            "table" => Self::Table,
            "close" => Self::Close,
            "hash" => Self::Hash,
            "lock" => Self::Lock,
            "search" => Self::Search,
            "send" => Self::Send,
            "thread" => Self::Thread,
            "smile" => Self::Smile,
            "glasses" => Self::Glasses,
            "more" => Self::Dots,
            "down" => Self::Down,
            "right" => Self::Right,
            "left" => Self::Left,
            "plus" => Self::Plus,
            "edit" => Self::Edit,
            "compose" => Self::Compose,
            "star" => Self::Star,
            "bell" => Self::Bell,
            "bell-off" => Self::BellOff,
            "people" => Self::People,
            "list" => Self::List,
            "check" => Self::Check,
            "info" => Self::Info,
            "bold" => Self::Bold,
            "bolt" => Self::Bolt,
            "clock" => Self::Clock,
            "code" => Self::Code,
            "copy" => Self::Copy,
            "external" => Self::External,
            "eye" => Self::Eye,
            "eye-off" => Self::EyeOff,
            "file" => Self::File,
            "filter" => Self::Filter,
            "help" => Self::Help,
            "italic" => Self::Italic,
            "link" => Self::Link,
            "mic" => Self::Mic,
            "video" => Self::Video,
            "calendar" => Self::Calendar,
            "mention" => Self::Mention,
            "mute" => Self::Mute,
            "paperclip" => Self::Paperclip,
            "person" => Self::Person,
            "pin" => Self::Pin,
            "quote" => Self::Quote,
            "retry" => Self::Retry,
            "settings" => Self::Gear,
            "text" => Self::Text,
            "trash" => Self::Trash,
            "up-down" => Self::Sort,
            _ => return None,
        })
    }
}

/// A filled outline, cut into triangles once and not at each frame.
fn area(path: &str) -> Area {
    Area::new(&Path::from_svg(path), FillRule::NonZero)
}

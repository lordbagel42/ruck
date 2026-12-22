//! Line icons on a 20 point grid. Add one as an SVG path.

use rune::{Color, El, LineCap, Shape, canvas};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Close,
    Hash,
    Lock,
    Search,
    Send,
    Thread,
    Smile,
    More,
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
    Info,
    Sliders,
    Keyboard,
    Leave,
    Offline,
    Home,
    HomeFilled,
    Dms,
    DmsFilled,
    BellFilled,
    Later,
    LaterFilled,
    Dots,
    Clock,
    Help,
    Drafts,
    Files,
    Archive,
    Pin,
    Filter,
    AddPerson,
    Mention,
    Trash,
    External,
    Copy,
    Swap,
    Gear,
    Sort,
    ArrowLeft,
    ArrowRight,
    CaretDown,
    CaretRight,
}

impl Icon {
    const fn path(self) -> &'static str {
        match self {
            Self::Close => "M5 5l10 10M15 5L5 15",
            Self::Hash => "M8 3L6 17M14 3l-2 14M3.5 7.5h14M2.5 12.5h14",
            Self::Lock => "M5 9h10v8H5zM7 9V6a3 3 0 0 1 6 0v3",
            Self::Search => "M9 15A6 6 0 1 0 9 3a6 6 0 0 0 0 12zM13.5 13.5L17 17",
            Self::Send => "M3 10L17 3l-4 14-3-6zM10 11l7-8",
            Self::Thread => "M3 4h14v10H9l-4 3v-3H3z",
            Self::Smile => {
                "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM7 11.5a3.5 3.5 0 0 0 6 0M7.5 8v.5M12.5 8v.5"
            }
            Self::More => "M10 4.5v.01M10 10v.01M10 15.5v.01",
            Self::Down => "M5 8l5 5 5-5",
            Self::Right => "M8 5l5 5-5 5",
            Self::Left => "M12 5l-5 5 5 5",
            Self::Plus => "M10 4v12M4 10h12",
            Self::Compose => "M10 4H4v12h12v-6M8 12l1-3 6.5-6.5 2 2L11 11z",
            Self::Star | Self::Starred => {
                "M10 2.8l2.2 4.6 5 .7-3.6 3.5.9 5-4.5-2.4-4.5 2.4.9-5L2.8 8.1l5-.7z"
            }
            Self::Bell | Self::BellFilled => "M5 14V9a5 5 0 0 1 10 0v5l1.5 1.5h-13zM8.5 17.5h3",
            Self::BellOff => "M5 14V9a5 5 0 0 1 10 0v5l1.5 1.5h-13zM8.5 17.5h3M3 3l14 14",
            Self::People => {
                "M7.5 10a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM2 16.5c.5-3 2.5-4.5 5.5-4.5s5 1.5 5.5 4.5M13 4.3a3 3 0 0 1 0 5.4M15 12.3c1.7 .7 2.7 2.1 3 4.2"
            }
            Self::Sidebar => "M3 4h14v12H3zM8 4v12",
            Self::List => "M4 5v.01M4 10v.01M4 15v.01M8 5h9M8 10h9M8 15h9",
            Self::Check => "M4 10.5l4 4 8-9",
            Self::Info => "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM10 9.5v4M10 6.5v.01",
            Self::Sliders => "M3 6h8M15 6h2M13 4v4M3 14h2M9 14h8M7 12v4",
            Self::Keyboard => "M2.5 5h15v10h-15zM5.5 8v.01M8.5 8v.01M11.5 8v.01M14.5 8v.01M7 12h6",
            Self::Leave => "M8 4H4v12h4M12 6l4 4-4 4M16 10H8",
            Self::Home | Self::HomeFilled => {
                "M3.500 8.800L10 3.200l6.500 5.600v7.200a.8.8 0 0 1-.8.8h-3.400v-4.300h-4.600v4.300H4.300a.8.8 0 0 1-.8-.8z"
            }
            Self::Dms | Self::DmsFilled => {
                "M7.200 3.200h5.300a5 5 0 0 1 5 5v5.100h-1.200M3.200 16.800v-5.400a4.600 4.600 0 0 1 4.600-4.600h.9a4.600 4.600 0 0 1 4.600 4.600v.6a4.600 4.600 0 0 1-4.600 4.800z"
            }
            Self::Later | Self::LaterFilled => {
                "M5.500 3h9a.7.7 0 0 1 .7.7V17L10 13.200 4.800 17V3.700a.7.7 0 0 1 .7-.7z"
            }
            Self::Dots => "M4.500 10v.01M10 10v.01M15.500 10v.01",
            Self::Clock => "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM10 6v4.300l2.700 1.700",
            Self::Help => {
                "M10 17a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM8 8.200a2 2 0 1 1 2.900 1.800c-.6.3-.9.7-.9 1.300M10 13.500v.01"
            }
            Self::Drafts => "M3 9.500L17 3l-5 14-2.500-5.500zM9.500 11.500L17 3",
            Self::Files => "M7 3h9v11H7zM4 6v11h9",
            Self::Archive => "M3 4h14v3.500H3zM4 7.500V16h12V7.500M8 10.500h4",
            Self::Pin => {
                "M12.500 3l4.500 4.500-1.800.5-3 3 .3 3.200-1.300 1.300L5 9.500l1.300-1.300 3.200.3 3-3zM7.500 12.500L3.500 16.500"
            }
            Self::Filter => "M3.500 6h13M6 10h8M8.500 14h3",
            Self::AddPerson => {
                "M8 10a3.200 3.200 0 1 0 0-6.400A3.200 3.200 0 0 0 8 10zM2 17c.5-3 2.700-4.500 6-4.500 1.500 0 2.800.300 3.800 1M15 11.500v6M12 14.500h6"
            }
            Self::Mention => {
                "M13 10a3 3 0 1 1-6 0 3 3 0 0 1 6 0zM13 7v4a2 2 0 0 0 4 0v-1a7 7 0 1 0-3 5.700"
            }
            Self::Trash => {
                "M3.500 5.500h13M8 5.500V3.500h4v2M5 5.500l.8 11h8.400l.8-11M8.500 8.500v5M11.500 8.500v5"
            }
            Self::External => "M8 4H4v12h12v-4M11 4h5v5M16 4l-7 7",
            Self::Copy => "M7 7h9v9H7zM4 13V4h9",
            Self::Swap => {
                "M5 8l-2.500 2.500L5 13M2.500 10.500h10M15 7l2.500 2.500L15 12M17.500 9.500h-10"
            }
            Self::Gear => {
                "M10 12.800a2.800 2.800 0 1 0 0-5.600 2.800 2.800 0 0 0 0 5.600zM8.600 2.800h2.800l.4 2 1.500.8 1.900-.7 1.400 2.400-1.500 1.400v2.600l1.500 1.400-1.400 2.400-1.900-.7-1.500.8-.4 2H8.600l-.4-2-1.500-.8-1.900.7-1.400-2.400 1.500-1.400V8.700L3.400 7.300l1.400-2.400 1.900.7 1.500-.8z"
            }
            Self::CaretDown => "M6 8.500l4 4.200 4-4.200z",
            Self::CaretRight => "M8.500 6l4.200 4-4.200 4z",
            Self::ArrowLeft => "M16.500 10h-13M8.500 5l-5 5 5 5",
            Self::ArrowRight => "M3.500 10h13M11.500 5l5 5-5 5",
            Self::Sort => "M6 4v12M3 13l3 3 3-3M14 16V4M11 7l3-3 3 3",
            Self::Offline => {
                "M3 3l14 14M5 10.500a7 7 0 0 1 3-1.800M10 15.500v.01M2.5 7.500a11 11 0 0 1 4-2.300M13 9.200a7 7 0 0 1 2 1.300M10 4.500c2.8 0 5.5 1 7.5 3M7.5 13a3.5 3.5 0 0 1 5 0"
            }
        }
    }

    pub fn el(self, size: f32, color: Color) -> El {
        let weight = if matches!(self, Self::Dots | Self::More) {
            2.6
        } else {
            1.6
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
                | Self::HomeFilled
                | Self::DmsFilled
                | Self::BellFilled
                | Self::LaterFilled
                | Self::CaretDown
                | Self::CaretRight
        ) {
            shape = shape.fill_svg(self.path(), color);
        }
        canvas(shape).size(size, size)
    }

    /// The icon a plugin names, such as `lock`.
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "close" => Self::Close,
            "hash" => Self::Hash,
            "lock" => Self::Lock,
            "search" => Self::Search,
            "send" => Self::Send,
            "thread" => Self::Thread,
            "smile" => Self::Smile,
            "more" => Self::More,
            "down" => Self::Down,
            "right" => Self::Right,
            "left" => Self::Left,
            "plus" => Self::Plus,
            "edit" => Self::Compose,
            "star" => Self::Star,
            "bell" => Self::Bell,
            "bell-off" => Self::BellOff,
            "people" => Self::People,
            "list" => Self::List,
            "check" => Self::Check,
            "info" => Self::Info,
            "settings" => Self::Sliders,
            _ => return None,
        })
    }
}

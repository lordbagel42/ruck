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
        }
    }

    pub fn el(self, size: f32, color: Color) -> El {
        let shape =
            Shape::new()
                .view_box(20.0, 20.0)
                .stroke_svg(self.path(), 1.6, LineCap::Round, color);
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
            _ => return None,
        })
    }
}

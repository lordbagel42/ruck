//! The workspace's name and the list of conversations.

use rune::{Cursor, Cx, El, ScrollSpec, Tx, col, row, text};

use crate::state::{Page, State};
use crate::theme;

#[derive(Default)]
pub struct Ui {}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let sections = s.store().sidebar();
    let mut list = col().key("channels").w_full().py(8.0);
    for section in sections {
        list = list.child(
            text(section.name)
                .key(format!("section-{}", section.id))
                .font(theme::LABEL)
                .color(theme::MUTED)
                .px(16.0),
        );
        for id in section.channels {
            let selected = matches!(&s.page, Page::Channel(open) if *open == id);
            let name = s.channel_name(&id).to_string();
            let mut item = row()
                .key(format!("channel-{id}"))
                .role("link")
                .label(name.clone())
                .focusable(true)
                .cursor(Cursor::Pointer)
                .w_full()
                .h(28.0)
                .px(16.0)
                .center_y()
                .hover_fill(theme::HOVER)
                .child(text(name).font(theme::BODY).color(theme::MUTED).truncate());
            if selected {
                item = item.fill(theme::SELECTED);
            }
            list = list
                .child(item.on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)));
        }
    }
    col()
        .key("sidebar")
        .role("navigation")
        .w(260.0)
        .h_full()
        .min_h(0.0)
        .fill(theme::SIDEBAR)
        .child(
            row().h(50.0).px(16.0).center_y().child(
                text(s.store().team.name.clone())
                    .font(theme::TITLE)
                    .color(theme::STRONG),
            ),
        )
        .child(
            col()
                .key("channels-viewport")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(list),
        )
}

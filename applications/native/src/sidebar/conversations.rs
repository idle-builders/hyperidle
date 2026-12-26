//! The list below the separator while Conversations is shown.

use super::{Sidebar, Spine, mode, rows};
use crate::{State, design::nav};
use rune::El;

const EMPTY: &str = "No conversations yet. Start one, or @mention someone anywhere.";

pub(super) fn list(sidebar: &Sidebar, picked: Option<&str>) -> Vec<El> {
    let other = sidebar.views.conversations;
    let add =
        nav::nav_add("new-conversation", picked == Some("new")).on_press(State::new_conversation);
    let switch = mode(
        Spine::Conversations,
        "Conversations view",
        "My order",
        other,
    );
    let mut out = vec![nav::nav_bar([add, switch])];
    if sidebar.cache.new > 0 {
        out.push(nav::nav_new(sidebar.cache.new));
    }
    out.extend(rows(sidebar, Spine::Conversations, other, EMPTY));
    out
}

//! The list below the separator while Conversations is shown.

use super::{Sidebar, Spine, Ways, mode, section};
use crate::{State, design::nav, reader::object};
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
    let ways = Ways {
        archive: Some(archive),
        place: Some("adjust_thread"),
        head: Some("Pinned"),
    };
    out.extend(section(sidebar, Spine::Conversations, other, EMPTY, ways));
    out
}

/// Resolves a conversation; once that is accepted, what you were told about it is read.
fn archive(s: &mut State, id: &str) {
    let Some(sidebar) = &s.sidebar else {
        return;
    };
    let read = sidebar.unread_about("thread", id);
    let body = object([("id", id.into()), ("resolved", true.into())]);
    s.sidebar_write(vec![("adjust_thread", body)], move |s, accepted| {
        if accepted {
            s.mark_read(read);
        }
        s.reread("conversations");
    });
}

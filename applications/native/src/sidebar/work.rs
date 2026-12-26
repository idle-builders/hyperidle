//! The list below the separator while Work is shown.

use super::{Sidebar, Spine, Ways, mode, rows};
use crate::design::nav;
use rune::El;

const EMPTY: &str =
    "No tasks here yet. Hand something to an agent in a conversation and it shows up here.";

pub(super) fn list(sidebar: &Sidebar) -> Vec<El> {
    let other = sidebar.views.work;
    let switch = mode(Spine::Work, "Work view", "My order", other);
    let mut out = vec![nav::nav_bar_end(switch)];
    out.extend(rows(sidebar, Spine::Work, other, EMPTY, Ways::default()));
    out
}

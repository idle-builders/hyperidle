//! The list below the separator while Knowledge is shown.

use super::{Sidebar, Spine, Ways, mode, rows};
use crate::design::nav;
use rune::El;

pub(super) fn list(sidebar: &Sidebar) -> Vec<El> {
    let tree = sidebar.views.knowledge;
    let switch = mode(Spine::Knowledge, "Knowledge view", "Tree", tree);
    let mut out = vec![nav::nav_bar_end(switch)];
    if !tree {
        out.extend(rows(sidebar, Spine::Knowledge, false, "", Ways::default()));
    }
    out
}

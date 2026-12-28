//! splash.html: what the window shows while the workspace starts. Its second, migration line
//! was never filled by the old app, so it is not here.
use super::{Look, apply, tokens};
use rune::{Cx, El, Icon, col, el, icon, text};
use std::path::Path;

pub const STARTING: &str = "Starting server...";
pub const CONNECTING: &str = "Connecting to remote server...";

/// The sentence for a workspace's folder.
pub fn waiting(profile: &Path) -> &'static str {
    if profile.join("joined.json").is_file() {
        CONNECTING
    } else {
        STARTING
    }
}

pub fn is_waiting(status: &str) -> bool {
    status == STARTING || status == CONNECTING
}

/// The spinner's two parts, the 2px border of a 24px box (28 with it): the top quarter and the
/// rest, both turning once in 0.8s.
macro_rules! ring {
    ($name:ident, $path:literal) => {
        static $name: Icon = Icon {
            name: concat!("hyperidle-splash-", stringify!($name)),
            view: 28.0,
            body: concat!(
                r#"<g fill="none" stroke="currentColor" stroke-width="2"><path d=""#,
                $path,
                r#""/><animateTransform attributeName="transform" type="rotate" from="0 14 14" to="360 14 14" dur="0.8s" repeatCount="indefinite"/></g>"#
            ),
        };
    };
}
ring!(TOP, "M4.808 4.808A13 13 0 0 1 23.192 4.808");
ring!(REST, "M23.192 4.808A13 13 0 1 1 4.808 4.808");

pub fn view<S>(cx: &mut Cx<S>, status: &'static str) -> El {
    let theme = apply(
        Look::System,
        cx.system_dark(),
        cx.system_reduced_transparency(),
    );
    // The old page's spinner turns whatever the Mac's Reduce Motion says.
    cx.reduced_motion(false);
    let part = |part: &'static Icon, color| {
        icon(part, 28.)
            .color(color)
            .icon_anim_fps(0.)
            .pin(Some(0.), Some(0.), None, None)
    };
    col()
        .w_full()
        .h_full()
        .center()
        .gap(theme.sp_3)
        .fill(theme.canvas)
        .child(
            el().size(28., 28.)
                .child(part(&REST, theme.line_strong))
                .child(part(&TOP, theme.ink_3)),
        )
        .child(
            text(status)
                .font(tokens::splash_status())
                .color(theme.ink)
                .opacity(0.6),
        )
}

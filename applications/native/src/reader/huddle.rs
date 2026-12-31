//! What a conversation shows of huddles: the header's button, the strip or banner under it and
//! the fold in the messages. The call itself is the app's (`crate::huddle`).

use super::*;
use crate::design::{
    compose,
    controls::{Kind, Size, btn, button_in_words},
    surfaces,
};

/// The huddle going on here, as Thread.tsx `liveHuddle`: its message.
pub(super) fn live(page: &Page) -> Option<&Value> {
    page.rows.iter().find(|m| {
        let payload = m.get("payload");
        !redacted(m)
            && string(m, "type") == Some("huddle")
            && payload.is_some_and(|p| {
                string(p, "startedAt").is_some() && p.get("endedAt") == Some(&Value::Null)
            })
    })
}

/// The huddle going on that the server counts `you` in.
pub(super) fn mine<'a>(page: &'a Page, you: &str) -> Option<&'a str> {
    let huddle = live(page)?;
    let people = huddle.get("payload")?.get("people")?.as_array()?;
    people
        .iter()
        .any(|p| string(p, "id") == Some(you) && p.get("leftAt").is_some_and(Value::is_null))
        .then(|| string(huddle, "id"))?
}

/// Thread.tsx `canStartHuddle`: another person is in the conversation and no huddle is live.
pub(super) fn start_button(state: &State) -> Option<El> {
    let session = state.status.as_ref().ok()?;
    let (thread, page) = (state.reader.thread.as_deref()?, state.reader.page.as_ref()?);
    if session.user.is_empty()
        || live(page).is_some()
        || !page.people.iter().any(|person| *person != session.user)
    {
        return None;
    }
    let thread = thread.to_owned();
    Some(
        btn(Kind::Huddle, Size::Normal, "start-huddle", "Huddle")
            .on_press(move |s: &mut State| s.start_huddle(&thread, None)),
    )
}

/// What stands under the header: your call here, or else another's huddle to join, then what
/// went wrong with a call.
pub(super) fn strip(state: &State) -> Vec<El> {
    let reader = &state.reader;
    let (Ok(session), Some(thread), Some(page)) =
        (&state.status, reader.thread.as_deref(), &reader.page)
    else {
        return vec![];
    };
    let mut shown = vec![];
    if let Some(huddle) = live(page)
        && let Some(id) = string(huddle, "id")
    {
        match state.huddle.call(&state.status) {
            Some((mine, mic_open, muted)) if mine == id => {
                shown.push(in_call(mic_open, muted));
            }
            _ => {
                let people = people(state);
                let starter = string(huddle, "senderId").unwrap_or_default();
                let words = format!(
                    "{} started a huddle",
                    first_name(&people, &session.user, starter)
                );
                let (thread, id) = (thread.to_owned(), id.to_owned());
                let join = button_in_words("join-huddle", "Join")
                    .on_press(move |s: &mut State| s.start_huddle(&thread, Some(id.clone())));
                shown.push(surfaces::banner(&words, Some(join)).key("huddle-banner"));
            }
        }
    }
    shown.extend(
        reader
            .call_problem
            .as_deref()
            .map(|said| compose::problem(said).key("huddle-problem")),
    );
    shown
}

fn in_call(mic_open: bool, muted: bool) -> El {
    let label = if mic_open {
        "In huddle"
    } else {
        "Waiting for the microphone. If macOS asks, allow it."
    };
    let (kind, word) = if muted {
        (Kind::Accent, "Unmute")
    } else {
        (Kind::Plain, "Mute")
    };
    let mute =
        btn(kind, Size::Normal, "mute-huddle", word).on_press(|s: &mut State| s.mute_huddle());
    let leave = btn(Kind::Leave, Size::Normal, "leave-huddle", "Leave")
        .on_press(|s: &mut State| s.leave_huddle());
    surfaces::call_strip(label, [mute, leave]).key("huddle-strip")
}

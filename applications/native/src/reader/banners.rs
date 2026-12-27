//! Thread.tsx's banners under the header: who is working, or who is waiting to.

use super::*;

/// What a refused Stop says when the refusal gives no reason.
const NOT_STOPPED: &str = "Could not stop the session.";

/// thread-timeline.ts `runBanner`: a run whose latest ask since it started is still open waits on
/// the answer, not works. `rows` oldest first; `who` names a person.
pub(super) fn run_banner(
    agent: &str,
    rows: &[Value],
    who: &dyn Fn(&str) -> String,
    you: &str,
    started: Option<&str>,
) -> String {
    let name = who(agent);
    let started = started.and_then(parse_iso_ms);
    let ask = rows.iter().rev().find(|m| {
        string(m, "senderId") == Some(agent)
            && matches!(string(m, "type"), Some("review" | "questionnaire"))
            && started
                .zip(string(m, "createdAt").and_then(parse_iso_ms))
                .is_some_and(|(start, asked)| asked >= start)
    });
    let Some(ask) =
        ask.filter(|m| string(m, "resolvedAt").is_none() && string(m, "redactedAt").is_none())
    else {
        return format!("{name} is working on this");
    };
    if string(ask, "type") == Some("questionnaire") {
        return format!("{name} is waiting for an answer");
    }
    // A reviewer of null is nobody known, not you.
    match ask.get("payload").and_then(|p| p.get("reviewer")) {
        Some(reviewer) if reviewer.as_str() != Some(you) => {
            let reviewer = who(reviewer.as_str().unwrap_or_default());
            format!("{name} is waiting for {reviewer}'s review")
        }
        _ => format!("{name} is waiting for your review"),
    }
}

/// thread-page.ts `pendingAgentMention`: the agent a person's message, the newest one, mentions
/// first, and whether it is a run that `disconnected` says no runner serves.
fn pending_mention<'a>(
    rows: &'a [Value],
    people: &HashMap<&str, marks::Sender<'_>>,
    disconnected: &dyn Fn(&str) -> bool,
) -> Option<(&'a str, bool)> {
    let newest = rows.last()?;
    let sender = string(newest, "senderId")?;
    // The system is no person, so its notices ask nothing.
    if string(newest, "type") != Some("plain") || !people.get(sender)?.human {
        return None;
    }
    let refs = newest.get("payload")?.get("refs")?.as_array()?;
    refs.iter()
        .filter(|r| string(r, "kind") == Some("mention"))
        .find_map(|r| {
            let id = string(r, "identityId")?;
            let agent = people.get(id).filter(|p| !p.human)?;
            let name = string(r, "displayName").unwrap_or_default();
            Some((name, agent.run && disconnected(id)))
        })
}

/// thread-page.ts `threadWaitingText`. `queued` names the agent whose run is queued.
pub(super) fn waiting_text(
    rows: &[Value],
    people: &HashMap<&str, marks::Sender<'_>>,
    disconnected: &dyn Fn(&str) -> bool,
    queued: Option<String>,
) -> Option<String> {
    let pending = pending_mention(rows, people, disconnected);
    if let Some((name, true)) = pending {
        return Some(format!(
            "Waiting for {name} to respond — No runner is connected. Open the HyperIdle app to let it reply."
        ));
    }
    queued
        .filter(|agent| !agent.is_empty())
        .map(|agent| format!("{agent} is waiting to work on this"))
        .or_else(|| pending.map(|(name, _)| format!("Waiting for {name} to respond")))
}

/// The banner of the running agent, or else the quieter one of who is waited for.
pub(super) fn view(state: &State, page: Option<&Page>) -> Option<El> {
    let Ok(session) = &state.status else {
        return None;
    };
    let thread = state.reader.thread.as_deref()?;
    let rows = page.map_or(&[][..], |p| &p.rows);
    let sessions = rows_of(&state.reader.sessions);
    let in_state = |wanted| sessions.iter().find(|s| string(s, "state") == Some(wanted));
    let agent = |s: &Value| string(s, "agentId").unwrap_or_default().to_owned();
    let people = people(state);
    let you = session.user.as_str();
    let who = |id: &str| first_name(&people, you, id);
    if let Some(run) = in_state("running") {
        let words = run_banner(&agent(run), rows, &who, you, string(run, "startedAt"));
        let thread = thread.to_owned();
        let id = string(run, "id").unwrap_or_default().to_owned();
        let stop = button_in_words("stop-session", "Stop")
            .on_press(move |s: &mut State| s.stop_session(&thread, &id));
        return Some(surfaces::banner(&words, Some(stop)).key("session-banner"));
    }
    let disconnected = |id: &str| {
        state.sidebar.iter().flat_map(|s| s.data.users()).any(|u| {
            string(u, "id") == Some(id)
                && u.get("runnerConnected").and_then(Value::as_bool) == Some(false)
        })
    };
    let queued = in_state("queued").map(|s| who(&agent(s)));
    let words = waiting_text(rows, &people, &disconnected, queued)?;
    Some(surfaces::banner(&words, None).key("session-waiting"))
}

impl State {
    /// Asks for the run to be stopped. Each press sends.
    fn stop_session(&mut self, thread: &str, session: &str) {
        self.write_in_thread(
            thread,
            After::Stopped,
            Write {
                action: "stop_session",
                body: object([("id", session.into())]),
                refused: NOT_STOPPED,
            },
        );
    }
}

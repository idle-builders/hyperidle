//! Every word an agent reads that is not a document: word for word today's app.

use serde_json::Value;

/// `context/session.toon` of a task run: `key.path: value` lines.
pub(crate) fn toon(bundle: &Value) -> String {
    let mut lines = Vec::new();
    for key in ["task", "ancestors", "agent", "team"] {
        if let Some(value) = bundle.get(key) {
            flatten(value, key, key, &mut lines);
        }
    }
    lines.join("\n")
}

fn flatten(value: &Value, path: &str, field: &str, lines: &mut Vec<String>) {
    match value {
        Value::Null => lines.push(format!("{path}:")),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten(item, &format!("{path}[{index}]"), field, lines);
            }
        }
        Value::Object(object) => {
            // The order the server writes these fields in; parsing loses it.
            let fields: &[&str] = match field {
                "task" => &["id", "title", "description", "state", "doneWhen", "reasons"],
                "ancestors" => &["id", "title", "description", "doneWhen"],
                "agent" => &["id", "name", "role"],
                "team" => &["id", "name"],
                "doneWhen" => &["id", "what", "by", "state", "how"],
                "reasons" => &["id", "kind", "what", "state", "why"],
                _ => &[],
            };
            let known = fields.iter().filter_map(|key| object.get_key_value(*key));
            let rest = object
                .iter()
                .filter(|(key, _)| !fields.contains(&key.as_str()));
            for (key, item) in known.chain(rest) {
                flatten(item, &format!("{path}.{key}"), key, lines);
            }
        }
        Value::String(text) if text.contains('\n') => {
            lines.push(format!("{path}: |"));
            lines.extend(text.split('\n').map(|line| format!("  {line}")));
        }
        Value::String(text) => lines.push(format!("{path}: {text}")),
        other => lines.push(format!("{path}: {other}")),
    }
}

/// ECMAScript `trim`: it takes the BOM and leaves NEL.
pub(crate) fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c == '\u{feff}' || (c.is_whitespace() && c != '\u{85}'))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

/// What a program is asked to do when a task run starts.
pub(crate) fn task_instruction(bundle: &Value) -> String {
    let task = &bundle["task"];
    let mut parts = vec![format!("Your task: {}", text(&task["title"]))];
    if !text(&task["description"]).is_empty() {
        parts.push(text(&task["description"]).to_owned());
    }
    let chain: Vec<_> = list(&bundle["ancestors"])
        .iter()
        .map(|ancestor| {
            let open: Vec<_> = list(&ancestor["doneWhen"])
                .iter()
                .filter(|line| matches!(text(&line["state"]), "open" | "failed"))
                .map(|line| text(&line["what"]))
                .collect();
            let title = text(&ancestor["title"]);
            if open.is_empty() {
                title.to_owned()
            } else {
                format!("{title} (done when: {})", open.join("; "))
            }
        })
        .collect();
    if !chain.is_empty() {
        parts.push(format!("This serves: {}", chain.join(" → ")));
    }
    parts.join("\n\n")
}

/// What a person's verdict, answer or message says to the session it reopens.
pub(crate) fn verdict_message(resume: &Value) -> String {
    let note = trim(text(&resume["note"]));
    let quoted = |lead: &str| {
        if note.is_empty() {
            String::new()
        } else {
            format!(" {lead}: \"{note}\"")
        }
    };
    let answer = &resume["answer"];
    match text(&resume["decision"]) {
        "approve" => format!(
            "A human read the review you submitted and approved it.{} Go ahead with what you proposed, then carry on with your work and decide when you are done.",
            quoted("They added")
        ),
        "decline" => format!(
            "A human read the review you submitted and declined it.{} What was declined is the approach you proposed, not the task itself — keep working toward the same goal another way, and submit another review if you want to make a different case.",
            quoted("Their reason")
        ),
        "answer" => {
            let said = if let Some(option) = answer["option"].as_str() {
                format!(" They picked \"{option}\".")
            } else if let Some(said) = answer["text"].as_str() {
                format!(" They wrote: \"{said}\"")
            } else {
                String::new()
            };
            format!(
                "A human answered the question you asked.{said} Carry on with your work using that answer, and decide when you are done."
            )
        }
        _ => text(&answer["text"]).to_owned(),
    }
}

/// The conversation's plain messages, each under its author's name and handle.
fn conversation(rows: &[Value], agent: &str) -> String {
    let lines: Vec<_> = rows
        .iter()
        .filter(|row| row["type"] == "plain")
        .filter_map(|row| {
            let payload: Value = serde_json::from_str(row["payload"].as_str()?).ok()?;
            let said = payload["text"].as_str()?;
            if payload.get("notice").is_some() || trim(said).is_empty() {
                return None;
            }
            let id = text(&row["senderId"]);
            Some(if id == agent {
                format!("You: {said}")
            } else {
                match row["senderName"].as_str().filter(|name| !name.is_empty()) {
                    Some(name) => format!("{name} (@{id}): {said}"),
                    None => format!("@{id}: {said}"),
                }
            })
        })
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "## Conversation\nEach line from someone else starts with their name and the @handle that reaches them; to address someone, write their handle in your message.\n{}",
        lines.join("\n")
    )
}

const REVIEW: &str = "## When work needs a person
Nothing here stops you. You decide when work deserves a person's agreement before you do it — an irreversible change, something that reaches beyond this workspace, a call where being wrong would be expensive, or anything you would want a second opinion on. When you judge that it does, ask by calling `mcp__hyperidle__send_message` with a `review`: a `title`, short `reasoning` points — what you have done, what you want to do next and why — the `parts` a person should look at (a live page, a code diff, an image, numbers, a text, or a batch of items), and `flags` on the spots you decided without asking, are not sure about, or that touch customers. For a document, use a `text` part with its Markdown in `body`. A person checks rather than reads, so the flags are where they look. It goes to the conversation you were called from, or else to your person. A plain message without a `review` (or a `questionnaire` for a question) does not wait for an answer — if you need one, the message must carry it. Then end your turn; the answer arrives as your next message in this same conversation. A person approves or rejects it with a reason; their comments on your parts are messages in that conversation, each with an `anchor` — reply with the same anchor. After a reject, send the next round as a new review with `previousReviewId` and what `changed`. A reject turns down the approach you proposed, not the task — keep working toward the same goal another way. When you are about to build or change something, call `mcp__hyperidle__create_task` first and do the work on it before sending a review.";

/// The stored correlation, its fields in the order they are written in.
pub(crate) fn correlation(stored: &str) -> String {
    let fields = serde_json::from_str::<Value>(stored).unwrap_or_default();
    let Some(fields) = fields.as_object() else {
        return "{}".into();
    };
    const ORDER: [&str; 11] = [
        "taskId",
        "knowledgeItemId",
        "action",
        "teamId",
        "scopeId",
        "reviewMessageId",
        "threadId",
        "messageId",
        "userId",
        "agentId",
        "resumedSessionId",
    ];
    let known = ORDER.iter().filter_map(|key| fields.get_key_value(*key));
    let rest = fields
        .iter()
        .filter(|(key, _)| !ORDER.contains(&key.as_str()));
    let pairs: Vec<_> = known
        .chain(rest)
        .map(|(key, value)| format!("{}:{value}", Value::from(key.as_str())))
        .collect();
    format!("{{{}}}", pairs.join(","))
}

/// `AGENTS.md` and `CLAUDE.md`, but for the people a run works with.
pub(crate) fn instructions(lease: &crate::queue::Lease) -> String {
    let data = &lease.payload;
    let task = lease.task.as_deref();
    let agent = &lease.agent;

    let mut system = text(&data["agentConfig"]["persona"]).to_owned();
    system.push_str("\n\n");
    system.push_str(REVIEW);
    if let Some(id) = task {
        system.push_str(&format!(
            "\n\n## Finishing your task\nThe task you are working on (`{id}`) is yours until you hand it over. When it is finished, call `mcp__hyperidle__edit_task` with `id: \"{id}\"` and `state: \"done\"`, or set its `ownerAgentId` to whoever carries it on. A message alone does not hand it over. To ask a person for a review or an answer before you finish, call `mcp__hyperidle__send_message` with a `review` (or a `questionnaire`) — your run waits for their reply. A plain message does not wait for an answer."
        ));
    }
    system.push_str(&format!(
        "\n\nYour handle is @{agent}: anyone who writes it in a message reaches you, and you reach others by writing theirs."
    ));

    let transcript = data["transcript"].as_array();
    let source = if transcript.is_some() {
        "## Session request\nYou are replying in an ongoing conversation.".to_owned()
    } else {
        format!(
            "## Session request\nSource kind: {}\nSource ID: {}\nCorrelation: {}",
            lease.source_kind,
            lease.source_id,
            correlation(&lease.correlation)
        )
    };
    let said = transcript.map_or_else(String::new, |rows| conversation(rows, agent));
    let answer_here = if task.is_none() && !text(&data["callingThreadId"]).is_empty() {
        "When you are done, call `mcp__hyperidle__send_message` to answer in this conversation."
    } else {
        ""
    };
    // Every run has `return_status`, and what the agent reads never listed it.
    let lines: Vec<_> = crate::actions::CATALOG
        .iter()
        .filter(|tool| tool["name"] != "return_status")
        .map(|tool| format!("- {}: {}", text(&tool["name"]), text(&tool["description"])))
        .collect();
    let tools = format!("\n\n## Tools\n{}", lines.join("\n"));

    [system, source, said, answer_here.to_owned(), tools]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

//! A Markdown document while somebody types in it: the write that goes out as they type, and the
//! one that still goes after its page is left.

use super::*;
use crate::load::Call;
use crate::transport::WriteKey;
use hyperidle_domain::js_space;
use serde_json::Map;

/// How often a write is made on a newer text before it is given up.
const TRIES: usize = 20;

/// One `type_document` write. Unanswered, it is sent again as it stands, under the same key.
#[derive(Clone)]
pub(super) struct Type {
    pub(super) id: String,
    pub(super) version: u64,
    pub(super) title: Option<String>,
    pub(super) body: Option<String>,
    pub(super) key: WriteKey,
}

impl Request for Type {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let fields = [
            ("id", Some(Value::from(self.id))),
            ("version", Some(self.version.into())),
            ("title", self.title.map(Value::from)),
            ("body", self.body.map(Value::from)),
        ];
        let body = fields
            .into_iter()
            .filter_map(|(k, v)| Some((k.to_owned(), v?)));
        let write = Write("type_document", Value::Object(body.collect()));
        self.key.write(|| write.run(client, session))
    }
}

/// What is still to be written when the page is left: one background job that sends it, on a
/// colleague's newer text if need be, and then sets what waited for it.
pub(super) struct Leave {
    pub(super) id: String,
    /// The version and text last in common with the server.
    pub(super) version: u64,
    pub(super) body: String,
    /// The title and text as they are typed, where some of it is not yet accepted.
    pub(super) typed_title: Option<String>,
    pub(super) typed_body: Option<String>,
    /// Which of them were changed since the write on its way was sent.
    pub(super) since: (bool, bool),
    /// The write on its way.
    pub(super) saving: Option<Saving>,
    /// `status` and `discipline`, as chosen before everything typed was accepted.
    pub(super) then: Map<String, Value>,
    /// Where changes queued behind this one read the version they build on.
    pub(super) shared: Arc<AtomicU64>,
}

impl Request for Leave {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let Leave {
            id,
            mut version,
            mut body,
            mut typed_title,
            mut typed_body,
            since,
            saving,
            mut then,
            shared,
        } = self;
        let mut wrote = false;
        if let Some(mut saving) = saving {
            let mut answer = Pending::poll(&mut saving.pending, navigation::UNSENT)
                .and_then(|answer| answer.ok().flatten());
            // No answer yet: the same write, under the same key, says how it went.
            if answer.is_none()
                && let Some(again) = saving.again.take()
            {
                wrote = true;
                answer = again.run(client, session)?;
                if answer.is_none() {
                    return Ok(None);
                }
            }
            match answer {
                Some(Ok(next)) => {
                    // A title alone does not confirm the version of the body.
                    if saving.body.is_some() || saving.publishing {
                        version = next;
                    }
                    body = saving.body.unwrap_or(body);
                    // What went out with it is written.
                    typed_title = typed_title.filter(|_| since.0);
                    typed_body = typed_body.filter(|_| since.1);
                }
                // Refused for what it is, not for its version: more of the same would be too.
                Some(Err(refusal)) if !refusal.stale => return Ok(Some(Err(refusal))),
                _ if saving.publishing => {
                    then.insert("status".into(), "active".into());
                }
                _ => {}
            }
        }
        // A change queued behind this one was made from this page's text: it must not write over
        // what was merged here.
        let mut merged = false;
        for attempt in 1..=TRIES {
            if typed_title.is_none() && typed_body.is_none() {
                break;
            }
            wrote = true;
            let write = Type {
                id: id.clone(),
                version,
                title: typed_title.clone(),
                body: typed_body.clone(),
                key: WriteKey::default(),
            };
            match write.run(client, session)? {
                Some(Ok(next)) => {
                    version = next;
                    break;
                }
                Some(Err(Refusal {
                    theirs: Some(theirs),
                    ..
                })) => {
                    if attempt == TRIES {
                        crate::transport::begin_write();
                        return Err(navigation::UNSENT);
                    }
                    if let Some(mine) = &mut typed_body {
                        let mut editor = Editor::load(mine);
                        editor.take_in(&body, &theirs.body);
                        *mine = editor.save();
                    }
                    (version, body) = (theirs.version, theirs.body);
                    merged = true;
                }
                other => return Ok(other),
            }
        }
        if !merged {
            shared.fetch_max(version, Ordering::Relaxed);
        }
        for attempt in 1..=TRIES {
            if then.is_empty() {
                break;
            }
            wrote = true;
            let mut fields = then.clone();
            fields.insert("id".into(), id.clone().into());
            fields.insert("version".into(), version.into());
            match Write("edit_document", Value::Object(fields)).run(client, session)? {
                Some(Err(refusal)) if refusal.stale => {
                    if attempt == TRIES {
                        crate::transport::begin_write();
                        return Err(navigation::UNSENT);
                    }
                    let read = Call("open_document", object([("id", id.clone().into())]));
                    let now = read.run(client, session)?.and_then(Result::ok);
                    match now.and_then(|d| d.get("document")?.get("version")?.as_u64()) {
                        Some(now) => version = now,
                        None => return Ok(None),
                    }
                }
                Some(Ok(next)) => {
                    version = next;
                    then.clear();
                }
                other => return Ok(other),
            }
        }
        if !wrote {
            crate::transport::settled();
        }
        Ok(Some(Ok(version)))
    }
}

/// The title and text of a page's writing where `saving`, or nothing, has not brought them to the
/// server yet.
pub(super) fn typed(
    editor: Option<&writing::Editor>,
    saving: Option<&Saving>,
) -> (Option<String>, Option<String>) {
    let Some(editor) = editor else {
        return (None, None);
    };
    let titled = editor.titled || saving.is_some_and(|s| s.title.is_some());
    let title = Some(editor.title.text.trim_matches(js_space))
        .filter(|t| titled && !t.is_empty())
        .map(str::to_owned);
    let dirty = editor.dirty || saving.is_some_and(|s| s.body.is_some());
    let body = dirty.then(|| editor.text.markdown());
    (title, body)
}

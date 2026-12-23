use crate::{
    State, field,
    local::{Connection, json},
    reader::{Failure, Query, Window, button},
};
use rune::{Color, El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_http::{Client, Request};
use rune_json::Value;
use std::{fmt::Write as _, time::Duration};

#[derive(Debug, PartialEq)]
pub struct Hit {
    id: String,
    title: String,
    snippet: String,
    message: Option<String>,
}

impl Hit {
    pub fn window(&self) -> Query {
        let mode = self.message.clone().map_or(Window::Latest, Window::Match);
        Query::Window(self.id.clone(), mode)
    }

    fn parse(value: &Value) -> Option<Self> {
        let string = |key| value.get(key)?.as_str().map(str::to_owned);
        Some(Self {
            id: string("id").filter(|id| !id.is_empty())?,
            title: string("title")?,
            snippet: string("snippet")?,
            message: match value.get("matchedMessageId")? {
                Value::Null => None,
                value => Some(value.as_str().filter(|id| !id.is_empty())?.to_owned()),
            },
        })
    }
}

pub fn load(client: &Client, link: &Connection, query: &str) -> Result<Vec<Hit>, Failure> {
    let mut url = format!("http://127.0.0.1:{}/api/search?q=", link.port);
    for byte in query.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            url.push(char::from(byte));
        } else {
            write!(url, "%{byte:02X}").unwrap();
        }
    }
    let response = client
        .send(
            &Request::get(url)
                .header("X-API-Key", &link.key)
                .timeout(Duration::from_secs(5)),
        )
        .map_err(|_| Failure::Other)?;
    match response.status() {
        200 => {}
        401 | 403 => return Err(Failure::Denied),
        _ => return Err(Failure::Other),
    }
    let bytes = response
        .read_to_end_limited(8 * 1024 * 1024)
        .map_err(|_| Failure::Other)?;
    let data = std::str::from_utf8(&bytes)
        .ok()
        .and_then(json)
        .ok_or(Failure::Other)?;
    data.get("conversations")
        .and_then(Value::as_array)
        .ok_or(Failure::Other)?
        .iter()
        .map(Hit::parse)
        .collect::<Option<_>>()
        .ok_or(Failure::Other)
}

#[derive(Default)]
pub struct Find {
    pub active: bool,
    pub(crate) ask: Option<(crate::draft::Scope, String)>,
    edit: TextEdit,
    submitted: Option<String>,
    result: Option<Result<Vec<Hit>, Failure>>,
    return_to: Option<String>,
}

impl Find {
    pub fn can_go_back(&self) -> bool {
        self.return_to.is_some()
    }

    pub fn clear_return(&mut self) {
        self.return_to = None;
    }

    pub(crate) fn ask_initial_text(&self) -> String {
        if self.edit.preedit().is_none() {
            self.edit.text.trim().to_owned()
        } else {
            String::new()
        }
    }

    pub(crate) fn blur(&mut self) {
        self.edit.focused = false;
    }

    pub fn active_query(&self) -> Option<&str> {
        self.active
            .then(|| {
                self.submitted
                    .as_deref()
                    .filter(|submitted| self.query() == Some(*submitted))
            })
            .flatten()
    }

    pub fn purge(&mut self) {
        self.result = None;
        self.submitted = None;
    }

    fn query(&self) -> Option<&str> {
        let query = self.edit.text.trim();
        (self.edit.preedit().is_none() && (1..=200).contains(&query.encode_utf16().count()))
            .then_some(query)
    }

    pub fn finish(&mut self, query: String, result: Result<Vec<Hit>, Failure>, tx: &mut Tx) {
        if !self.active || self.submitted.as_deref() != Some(&query) {
            return;
        }
        if let Some(id) = self.return_to.take()
            && result
                .as_ref()
                .is_ok_and(|hits| hits.iter().any(|hit| hit.id == id))
            && self.query() == Some(&query)
        {
            let key = format!("find-hit-{id}");
            tx.focus(key.clone(), false);
            tx.scroll_into_view(key);
        }
        self.result = Some(result);
    }
}

impl State {
    fn submit_find(&mut self) {
        let Some(query) = self.find.query().map(str::to_owned) else {
            self.find.purge();
            return;
        };
        self.find.result = None;
        self.find.submitted = Some(query.clone());
        self.navigate(Query::Find(query));
    }

    pub fn show_find(&mut self, tx: &mut Tx) {
        self.find.active = true;
        tx.clear_text_selection();
        tx.focus("find-query", false);
        if self.find.query().is_some() {
            self.submit_find();
        } else {
            self.navigate(Query::Recent);
        }
    }
}

pub fn view(state: &State, base: El) -> El {
    let find = &state.find;
    let mut base = base
        .child(
            button("close-find", "All conversations").on_press(|s: &mut State, tx: &mut Tx| {
                s.find = Find::default();
                s.navigate(Query::Recent);
                tx.focus("open-find", false);
            }),
        )
        .child(
            row()
                .gap(8.)
                .child(
                    field(&find.edit, "find-query", "Find in conversations")
                        .on_edit(|s: &mut State| &mut s.find.edit)
                        .on_input_change(|s: &mut State, _| {
                            s.find.purge();
                            s.find.clear_return();
                        })
                        .on_submit(|s: &mut State, _| s.submit_find()),
                )
                .child(button("submit-find", "Search").on_press(|s: &mut State| s.submit_find())),
        );
    base = base.child(button("ask-from-find", "Ask an agent or program").on_press(State::open_ask));
    let mut results = col().gap(8.).w_full();
    let status = match (&find.submitted, &find.result) {
        (Some(query), result) if find.query() == Some(query) => match result {
            None => "Searching…",
            Some(Err(Failure::Denied)) => "Search access unavailable.",
            Some(Err(_)) => "Search unavailable. Try again.",
            Some(Ok(hits)) if hits.is_empty() => "No matching conversations.",
            Some(Ok(hits)) => {
                for hit in hits {
                    let id = hit.id.clone();
                    let query = hit.window();
                    let title = if hit.title.is_empty() {
                        "Untitled conversation"
                    } else {
                        &hit.title
                    };
                    results = results.child(
                        col()
                            .gap(3.)
                            .child(button(format!("find-hit-{id}"), title).on_press(
                                move |s: &mut State, tx: &mut Tx| {
                                    tx.clear_text_selection();
                                    tx.focus("back-to-find", false);
                                    s.find.active = false;
                                    s.find.purge();
                                    s.find.return_to = Some(id.clone());
                                    s.navigate(query.clone());
                                },
                            ))
                            .child(
                                text(hit.snippet.clone())
                                    .color(Color::srgb(0x282622))
                                    .wrap(),
                            ),
                    );
                }
                ""
            }
        },
        _ if find.edit.text.trim().encode_utf16().count() > 200 => "Use 200 characters or fewer.",
        _ => "",
    };
    if !status.is_empty() {
        base = base.child(text(status).color(Color::srgb(0x655e53)).wrap());
    }
    base.child(
        col()
            .grow(1.)
            .shrink()
            .w_full()
            .scroll(ScrollSpec::default())
            .child(results),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_parses_title_only_rejects_empty_and_expires_or_drops_stale_results() {
        assert!(Hit::parse(&json(r#"{"id":"s","title":"T","snippet":"S"}"#).unwrap()).is_none());
        let title_only = Hit::parse(
            &json(r#"{"id":"s","title":"Day 7","snippet":"Day 7","matchedMessageId":null}"#)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            title_only.window(),
            Query::Window("s".into(), Window::Latest)
        );
        assert!(
            Hit::parse(
                &json(r#"{"id":"s","title":"T","snippet":"S","matchedMessageId":""}"#).unwrap()
            )
            .is_none()
        );

        let mut find = Find {
            active: true,
            edit: TextEdit::new("Day 7"),
            submitted: Some("Day 7".into()),
            ..Default::default()
        };
        assert_eq!(find.active_query(), Some("Day 7"));
        find.finish("Day 7".into(), Ok(vec![title_only]), &mut Tx::default());
        assert!(matches!(find.result, Some(Ok(ref hits)) if hits.len() == 1));
        find.finish("Day 7".into(), Err(Failure::Denied), &mut Tx::default());
        assert_eq!(find.result, Some(Err(Failure::Denied)));
        find.purge();
        assert_eq!(find.active_query(), None);
        find.finish("Day 7".into(), Ok(vec![]), &mut Tx::default());
        assert_eq!(find.result, None);
    }
}

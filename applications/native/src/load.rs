//! One way to load and to fail, the equal of the old `useAction` and `call`: the last good
//! answer, the server's reason beside it, and `reload`.
use crate::transport::{Client, Request};
use crate::{
    app::Session,
    local::{Connection, json},
    navigation,
};
use rune::Waker;
use serde_json::Value;
use std::{
    sync::{
        LazyLock,
        mpsc::{self, Receiver},
    },
    thread,
};

/// Failed.tsx: what stands for the reason when a refusal gives none.
pub const NO_REASON: &str = "The server did not answer.";

/// The server's answer to a change: what it gave back, or why not. `None` when the server did
/// not answer: the old screens then stay as they are.
pub type Answer = Option<Result<Value, Option<String>>>;

/// One change through an action, as the old `call` sends it.
pub struct Call(pub &'static str, pub Value);

impl navigation::Request for Call {
    type Output = Answer;
    fn writes(&self) -> bool {
        true
    }
    fn run(self, client: &Client, session: &Session) -> navigation::Result<Answer> {
        let path = format!("actions/{}", self.0);
        Ok(crate::reader::ask(client, &session.link, &path, &self.1).ok())
    }
}

static CLIENT: LazyLock<Client> = LazyLock::new(crate::transport::client);

// Every read under way holds a copy, so a test can tell when those it started have ended.
#[cfg(test)]
thread_local! {
    static UNDER_WAY: std::sync::Arc<()> = std::sync::Arc::new(());
}

/// Whether every read this test started has been answered, or given up.
#[cfg(test)]
pub(crate) fn quiet() -> bool {
    UNDER_WAY.with(|reads| std::sync::Arc::strong_count(reads) == 1)
}

pub struct Load {
    link: Connection,
    action: &'static str,
    /// `x-hyperidle-document-view`: what a document read leaves out.
    view: Option<&'static str>,
    input: String,
    topics: Vec<String>,
    wake: Waker,
    data: Option<Value>,
    problem: Option<Option<String>>,
    /// The read under way. Replacing or dropping it leaves its answer nowhere to go.
    answer: Option<Receiver<Answer>>,
    /// Something changed: one more read at the next `poll` that finds none under way.
    due: bool,
    /// Something changed that the read under way may not hold: one more after it.
    again: bool,
}

impl Load {
    /// Starts the first read at once.
    pub fn new(
        link: &Connection,
        action: &'static str,
        input: impl Into<String>,
        topics: &[&str],
        wake: Waker,
    ) -> Self {
        Self::viewing(None, link, action, input, topics, wake)
    }

    pub fn viewing(
        view: Option<&'static str>,
        link: &Connection,
        action: &'static str,
        input: impl Into<String>,
        topics: &[&str],
        wake: Waker,
    ) -> Self {
        let mut load = Self {
            link: link.clone(),
            action,
            view,
            input: input.into(),
            topics: topics.iter().map(|&t| t.into()).collect(),
            wake,
            data: None,
            problem: None,
            answer: None,
            due: false,
            again: false,
        };
        load.reload();
        load
    }

    /// A read is under way, or due.
    pub fn pending(&self) -> bool {
        self.answer.is_some() || self.due
    }

    /// The last good answer.
    pub fn data(&self) -> Option<&Value> {
        self.data.as_ref()
    }

    /// The last good answer, for a reader that takes rows out of it instead of copying them.
    pub fn data_mut(&mut self) -> Option<&mut Value> {
        self.data.as_mut()
    }

    /// Why the last read was refused, in the server's words.
    pub fn problem(&self) -> Option<&str> {
        self.problem
            .as_ref()
            .map(|why| why.as_deref().unwrap_or(NO_REASON))
    }

    /// The server's own words, for pages with their own fallback.
    pub fn reason(&self) -> Option<&str> {
        self.problem.as_ref()?.as_deref()
    }

    pub fn topics(&self) -> &[String] {
        &self.topics
    }

    /// Points the loader at the workspace's new address without losing what is shown, and reads
    /// again. Does nothing when the link is unchanged.
    pub fn reconnect(&mut self, link: &Connection) {
        if self.link != *link {
            self.link = link.clone();
            self.reload();
        }
    }

    pub fn changed(&mut self, topic: &str) {
        if self.topics.iter().any(|t| t == topic) {
            self.reload_later();
        }
    }

    /// Reads again for a change: once, however many asked before the next `poll`, and only
    /// after a read under way has ended.
    pub fn reload_later(&mut self) {
        self.due = true;
    }

    /// Like [`Self::reload_later`], but the read under way still counts: changes that keep coming
    /// would else leave nothing ever read.
    pub fn read_again(&mut self) {
        if self.answer.is_some() {
            self.again = true;
        } else {
            self.due = true;
        }
    }

    /// Like useAction, keep the last answer while a changed input is read.
    pub fn set_input(&mut self, input: Value) {
        let input = input.to_string();
        if self.input != input {
            self.input = input;
            self.reload();
        }
    }

    pub fn set_query(&mut self, input: Value, topic: String) {
        self.topics = vec![topic];
        self.set_input(input);
    }

    /// Reads now. A read under way is left behind: its answer goes nowhere.
    pub fn reload(&mut self) {
        let (send, receive) = mpsc::channel();
        self.answer = Some(receive);
        self.due = false;
        self.again = false;
        let link = &self.link;
        let path = format!("actions/{}", self.action);
        let mut request = Request::action(&link.endpoint, &path, &link.key, &self.input);
        if let Some(view) = self.view {
            request = request.header("x-hyperidle-document-view", view);
        }
        let wake = self.wake.clone();
        #[cfg(test)]
        let under_way = UNDER_WAY.with(std::sync::Arc::clone);
        thread::spawn(move || {
            #[cfg(test)]
            let _under_way = under_way;
            // Also with no answer: a read that is due starts then.
            if send.send(call(&request)).is_ok() {
                wake();
            }
        });
    }

    /// Takes an answer that has arrived and says whether there was one. After a change it is out
    /// of date: it is dropped, and the read that is due starts.
    pub fn poll(&mut self) -> bool {
        let answer = match self.answer.as_ref().map(Receiver::try_recv) {
            Some(Err(mpsc::TryRecvError::Empty)) => return false,
            Some(Ok(answer)) => answer,
            _ => None,
        };
        self.answer = None;
        if self.due {
            self.reload();
            return false;
        }
        if self.again {
            self.reload();
        }
        match answer {
            Some(Ok(data)) => {
                self.data = Some(data);
                self.problem = None;
            }
            Some(Err(problem)) => self.problem = Some(problem),
            // The server did not answer: what was read before stays.
            _ => return false,
        }
        true
    }
}

/// Far above any conversation, but a server cannot fill the memory.
const MOST: usize = 256 * 1024 * 1024;

/// The data, or the reason for a refusal. `None` when the server did not answer: the old
/// screens then stay as they are, since their `fetch` throws and nothing catches it.
fn call(request: &Request) -> Answer {
    let response = CLIENT.send(request).ok()?;
    let reason = response.reason().to_owned();
    let bytes = response.read_to_end_limited(MOST).ok()?;
    read(&reason, &bytes)
}

/// An action's answer as `api.ts` reads it. A refusal may come without a reason.
pub fn read(reason: &str, bytes: &[u8]) -> Answer {
    decoded(reason, json(std::str::from_utf8(bytes).ok()?)?)
}

pub(crate) fn decoded(reason: &str, mut body: Value) -> Answer {
    match body.get("ok").map(|ok| ok.as_bool() == Some(true)) {
        Some(true) => Some(Ok(body
            .get_mut("data")
            .map(Value::take)
            .unwrap_or(Value::Null))),
        Some(false) => {
            let problems = body.get("problems")?.as_array()?;
            let message = problems.first().and_then(|p| p.get("message")?.as_str());
            Some(Err(message.map(str::to_owned)))
        }
        None => {
            body.as_object()?;
            let error = body.get("error").and_then(Value::as_str);
            Some(Err(Some(error.unwrap_or(reason).to_owned())))
        }
    }
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;

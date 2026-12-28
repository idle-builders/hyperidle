//! Where an agent runs and which folders are linked to it, asked of this computer's runner through
//! the host's socket. Folder changes and moves each run in order, independently.

use crate::reader::{object, string};
use rune::Waker;
use rune_json::Value;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};

const MAX_REQUEST_LINE: usize = 8192;
const MAX_REPLY: u64 = 1024 * 1024;

/// The runner to ask.
#[derive(Clone)]
pub struct To {
    pub profile: PathBuf,
    pub boot: String,
    pub wake: Waker,
}

#[derive(Clone, PartialEq)]
pub enum Ask {
    State,
    /// Move here, with the agent's name for what is said when it does not.
    Take(String),
    List,
    Add(String),
    Remove(String),
}

enum Said {
    State(Option<(bool, bool)>),
    Took(Option<(bool, bool)>, String),
    /// The linked folders' names; none when the runner did not say.
    Folders(Option<Vec<String>>),
    /// A folder was linked, or why it was not.
    Added(Result<Option<Vec<String>>, String>),
}

/// What one agent's page has heard.
#[derive(Default)]
pub struct Device {
    /// Held here and moved away; none until the runner says, and when it does not.
    pub runner: Option<(bool, bool)>,
    pub folders: Vec<String>,
    pub problem: Option<String>,
    moves: Option<Requests>,
    links: Option<Requests>,
}

struct Requests {
    send: Sender<(To, Ask)>,
    replies: Receiver<Said>,
    pending: std::collections::VecDeque<Ask>,
}

impl Requests {
    fn new(agent: String) -> Self {
        let (send, requests) = mpsc::channel::<(To, Ask)>();
        let (said, replies) = mpsc::channel();
        thread::spawn(move || {
            for (to, ask) in requests {
                if said.send(run(&to, &agent, ask)).is_ok() {
                    (to.wake)();
                }
            }
        });
        Self {
            send,
            replies,
            pending: Default::default(),
        }
    }
}

impl Device {
    pub fn ask(&mut self, to: To, agent: &str, ask: Ask) {
        let lane = match ask {
            Ask::State | Ask::Take(_) => &mut self.moves,
            _ => &mut self.links,
        };
        let requests = lane.get_or_insert_with(|| Requests::new(agent.to_owned()));
        // Keep one fresh read after an outstanding read. Double presses on Remove need only one.
        let pending = &mut requests.pending;
        if (ask == Ask::State && pending.len() > 1 && pending.back() == Some(&ask))
            || (matches!(ask, Ask::Remove(_)) && pending.contains(&ask))
        {
            return;
        }
        if requests.send.send((to, ask.clone())).is_ok() {
            pending.push_back(ask);
        }
    }

    /// Takes in what has come. The second answer is what "Move here" leaves in the page's problem
    /// line: none when nothing was moved.
    pub fn poll(&mut self) -> (bool, Option<Option<String>>) {
        let mut heard = false;
        let mut moved = None;
        for requests in [&mut self.moves, &mut self.links].into_iter().flatten() {
            while let Ok(one) = requests.replies.try_recv() {
                requests.pending.pop_front();
                heard = true;
                match one {
                    Said::State(state) => self.runner = state,
                    Said::Took(state, agent) => {
                        let problem = super::words::move_here_problem(state.map(|s| s.0), &agent);
                        if problem.is_none() {
                            self.runner = state;
                        }
                        moved = Some(problem);
                    }
                    Said::Folders(folders) => Self::keep(&mut self.folders, folders),
                    // Only a link that was made takes the last problem away.
                    Said::Added(Ok(folders)) => {
                        self.problem = None;
                        Self::keep(&mut self.folders, folders);
                    }
                    Said::Added(Err(code)) => self.problem = Some(code),
                }
            }
        }
        (heard, moved)
    }

    /// A list that did not come leaves the one shown.
    fn keep(shown: &mut Vec<String>, folders: Option<Vec<String>>) {
        if let Some(folders) = folders {
            *shown = folders;
        }
    }
}

fn run(to: &To, agent: &str, ask: Ask) -> Said {
    let call = |kind, extra, seconds| call(to, agent, kind, extra, Duration::from_secs(seconds));
    let list = || folders(call("folder_list", None, 15));
    match ask {
        Ask::State => Said::State(state(call("state", None, 3))),
        Ask::Take(name) => Said::Took(state(call("take", None, 10)), name),
        Ask::List => Said::Folders(list()),
        Ask::Remove(name) => {
            call("folder_remove", Some(("name", &name)), 15);
            Said::Folders(list())
        }
        Ask::Add(path) => {
            let reply = call("folder_add", Some(("path", &path)), 15);
            let data = reply
                .as_ref()
                .filter(|r| string(r, "type") == Some("folders"))
                .and_then(|r| r.get("data"));
            if data.and_then(|d| d.get("ok")).and_then(Value::as_bool) == Some(true) {
                Said::Added(Ok(list()))
            } else {
                let code = data.and_then(|d| string(d, "code"));
                Said::Added(Err(code.unwrap_or("Could not link folder.").to_owned()))
            }
        }
    }
}

fn call(
    to: &To,
    agent: &str,
    kind: &str,
    extra: Option<(&str, &str)>,
    wait: Duration,
) -> Option<Value> {
    let boot = &to.boot;
    if boot.len() != 36 || agent.is_empty() || agent.len() > 512 {
        return None;
    }
    let req = crate::draft::new_key().ok()?;
    let mut body = object([
        ("type", kind.into()),
        ("agentId", agent.into()),
        ("reqId", req.as_str().into()),
    ]);
    if let (Value::Object(map), Some((key, value))) = (&mut body, extra) {
        map.push((key.into(), value.into()));
    }
    let payload = format!("{body}\n");
    if payload.len() > MAX_REQUEST_LINE {
        return None;
    }
    let mut socket = UnixStream::connect(to.profile.join("host.sock")).ok()?;
    socket.set_read_timeout(Some(wait)).ok()?;
    socket
        .set_write_timeout(Some(Duration::from_secs(2)))
        .ok()?;
    socket
        .write_all(format!("call{boot}{payload}").as_bytes())
        .ok()?;
    let mut line = String::new();
    socket.take(MAX_REPLY + 1).read_to_string(&mut line).ok()?;
    if line.len() as u64 > MAX_REPLY {
        return None;
    }
    let reply = crate::local::json(&line)?;
    (string(&reply, "reqId") == Some(req.as_str())).then_some(reply)
}

fn state(reply: Option<Value>) -> Option<(bool, bool)> {
    let reply = reply.filter(|r| string(r, "type") == Some("state"))?;
    Some((
        reply.get("held")?.as_bool()?,
        reply.get("movedAway")?.as_bool()?,
    ))
}

fn folders(reply: Option<Value>) -> Option<Vec<String>> {
    let reply = reply.filter(|r| string(r, "type") == Some("folders"))?;
    reply
        .get("data")?
        .as_array()?
        .iter()
        .map(|row| string(row, "name").map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        os::unix::net::UnixListener,
    };

    #[test]
    fn only_matching_complete_answers_count() {
        let profile = PathBuf::from("/tmp").join(crate::draft::new_key().unwrap());
        std::fs::create_dir(&profile).unwrap();
        let host = UnixListener::bind(profile.join("host.sock")).unwrap();
        let to = To {
            profile: profile.clone(),
            boot: "12345678-1234-1234-1234-123456789abc".into(),
            wake: std::sync::Arc::new(|| {}),
        };
        let server = thread::spawn(move || {
            for reply in [
                r#"{"type":"state","reqId":"other","held":true,"movedAway":false}"#,
                "{",
                r#"{"type":"state","reqId":"ID","held":true}"#,
                r#"{"type":"state","reqId":"ID","data":{"ok":false,"code":"CONFLICT"}}"#,
            ] {
                let (mut stream, _) = host.accept().unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let request = crate::local::json(&line[40..]).unwrap();
                let id = string(&request, "reqId").unwrap();
                stream
                    .write_all(reply.replace("ID", id).as_bytes())
                    .unwrap();
            }
            host.set_nonblocking(true).unwrap();
            host
        });
        for _ in 0..3 {
            assert!(matches!(run(&to, "agent", Ask::State), Said::State(None)));
        }
        let failure = run(&to, "agent", Ask::Add("/work/app".into()));
        let host = server.join().unwrap();
        run(&to, "agent", Ask::Add("x".repeat(MAX_REQUEST_LINE)));
        run(&to, &"a".repeat(513), Ask::State);
        run(
            &To {
                boot: "short".into(),
                ..to
            },
            "agent",
            Ask::State,
        );
        std::fs::remove_dir_all(profile).unwrap();
        assert_eq!(
            host.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(matches!(failure, Said::Added(Err(code)) if code == "Could not link folder."));
    }
}

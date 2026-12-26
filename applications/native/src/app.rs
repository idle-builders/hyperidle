use crate::{
    api,
    draft::{Record, Scope},
    local::{Connection, connection},
    reader::Failure,
    send::{Receipt, deliver},
    task,
};
use rune_http::Client;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    time::Duration,
};

#[derive(Clone, PartialEq, Hash)]
pub struct Session {
    pub(crate) link: Connection,
    pub user: String,
}

impl Session {
    /// The same person in the same workspace, whatever address or key it is reached by now.
    pub fn is_person_of(&self, status: &Status) -> bool {
        status
            .as_ref()
            .is_ok_and(|s| s.link.workspace == self.link.workspace && s.user == self.user)
    }

    pub fn scope(&self, thread: &str) -> Scope {
        Scope {
            workspace: self.link.workspace.clone(),
            user: self.user.clone(),
            thread: thread.into(),
        }
    }
}

pub const IDENTITY_CHANGED: &str =
    "Workspace identity changed. Close and reopen this window to reconnect.";

pub type Status = Result<Session, &'static str>;
pub enum Command {
    Message(Session, crate::messages::Request, crate::messages::Reply),
    /// Look again whether the workspace and person are still the same.
    Check,
    Screen(Session, crate::navigation::Job),
    Threads(
        Session,
        String,
        crate::threads::Request,
        crate::threads::Reply,
    ),
    You(Session, crate::you::Request, crate::you::Reply),
    Bind((Session, String, String)),
    Find(
        Session,
        String,
        std::sync::mpsc::Sender<Result<Vec<crate::find::Hit>, Failure>>,
    ),
    Conversation(
        Session,
        crate::conversation::Request,
        crate::conversation::Reply,
    ),
    Task(Session, String, task::Request, task::Reply),
    Deliver(Session, Scope, Record, bool, Sender<Receipt>),
}

fn health(client: &Client, profile: &Path) -> Status {
    let link = connection(profile)?;
    let user = api::request(client, &link, None)?;
    if connection(profile)? != link {
        return Err(api::OFFLINE);
    }
    Ok(Session { link, user })
}

/// Whether both statuses are the same signed-in person in the same workspace.
pub fn same_person(old: &Status, next: &Status) -> bool {
    old.as_ref()
        .is_ok_and(|a| !a.user.is_empty() && a.is_person_of(next))
}

/// Whether what is on screen may stay on screen. Another person or nobody must not see it.
pub fn keeps_screen(message: &str) -> bool {
    ![IDENTITY_CHANGED, api::SIGNED_OUT, api::OTHER_PERSON].contains(&message)
}

pub const LOST: &str =
    "A change you made before leaving a screen may not be saved. Check it before making it again.";

pub fn run(
    profile: PathBuf,
    commands: Receiver<Command>,
    updates: Sender<crate::Update>,
    wake: impl Fn(),
) {
    let client = crate::transport::client();
    let mut expected = None;
    let mut delay = 1;
    let mut notice = None;
    let mut lost = None;
    let mut finished = false;
    loop {
        let status = health(&client, &profile).and_then(|session| {
            let identity = (&session.link.workspace, &session.user);
            if expected
                .as_ref()
                .is_some_and(|(workspace, user)| (workspace, user) != identity)
            {
                return Err(IDENTITY_CHANGED);
            }
            if !session.user.is_empty() {
                expected = Some((session.link.workspace.clone(), session.user.clone()));
                notice = None;
            }
            Ok(session)
        });
        let found = status.is_ok();
        if updates
            .send((
                status.clone(),
                lost.take().or(notice),
                std::mem::take(&mut finished),
            ))
            .is_err()
        {
            break;
        }
        wake();
        let mut left = false;
        // While the workspace answers, only a command is a reason to ask it anything.
        let next = if found {
            delay = 1;
            commands.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            let wait = delay;
            delay = (delay * 2).min(15);
            commands.recv_timeout(Duration::from_secs(wait))
        };
        match next {
            Ok(Command::Check) => {}
            Ok(Command::Bind((session, name, company))) => {
                finished = true;
                notice = Some(
                    if !session.user.is_empty()
                        || status.as_ref() != Ok(&session)
                        || connection(&profile).as_ref() != Ok(&session.link)
                    {
                        "Connection changed. Check the workspace before trying again."
                    } else {
                        match api::request(&client, &session.link, Some((&name, &company))) {
                            Ok(_) => {
                                crate::workspaces::remember_name(&profile, &company);
                                "Opening workspace…"
                            }
                            Err(api::BAD_START) => api::BAD_START,
                            _ => "Checking whether setup finished. If this stays here, try again.",
                        }
                    },
                );
            }
            Ok(Command::Screen(session, job)) => {
                let verified = || {
                    !session.user.is_empty()
                        && status.as_ref() == Ok(&session)
                        && health(&client, &profile).as_ref() == Ok(&session)
                };
                left = job(&client, &session, &verified);
                wake();
            }
            Ok(Command::You(session, request, reply)) => {
                use crate::you::Output;
                let verified = || {
                    !session.user.is_empty()
                        && status.as_ref() == Ok(&session)
                        && health(&client, &profile).as_ref() == Ok(&session)
                };
                let result = if verified() {
                    let result = request.run(&profile, &session, &client, verified);
                    if verified() {
                        result
                    } else {
                        Ok(Output::Authentication)
                    }
                } else {
                    Ok(Output::Authentication)
                };
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Conversation(session, request, reply)) => {
                use crate::conversation::{Failure, Request};
                let verified = || {
                    !session.user.is_empty()
                        && status.as_ref() == Ok(&session)
                        && health(&client, &profile).as_ref() == Ok(&session)
                };
                let creating = matches!(request, Request::Create(..) | Request::CreateAsk(..));
                if creating {
                    crate::transport::begin_write();
                }
                let result = if verified() {
                    let result = request.run(&client, &session.link, &session.user);
                    if verified() {
                        result
                    } else if creating && !matches!(result, Err(Failure::Unavailable)) {
                        Err(Failure::Unknown)
                    } else {
                        Err(Failure::Unavailable)
                    }
                } else {
                    Err(Failure::Unavailable)
                };
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Message(session, request, reply)) => {
                let verified = || {
                    !session.user.is_empty()
                        && status.as_ref() == Ok(&session)
                        && health(&client, &profile).as_ref() == Ok(&session)
                };
                if matches!(request, crate::messages::Request::Save { .. }) {
                    crate::transport::begin_write();
                }
                let result = if verified() {
                    request.run(&client, &session, verified)
                } else {
                    crate::messages::Outcome::AuthChanged
                };
                if result == crate::messages::Outcome::Saved {
                    crate::transport::settled();
                }
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Find(session, query, reply)) => {
                let result = if !session.user.is_empty()
                    && status.as_ref() == Ok(&session)
                    && health(&client, &profile).as_ref() == Ok(&session)
                {
                    let result = crate::find::load(&client, &session.link, &query);
                    if health(&client, &profile).as_ref() == Ok(&session) {
                        result
                    } else {
                        Err(Failure::Other)
                    }
                } else {
                    Err(Failure::Other)
                };
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Threads(session, id, request, reply)) => {
                let verified = || {
                    !session.user.is_empty()
                        && status.as_ref() == Ok(&session)
                        && health(&client, &profile).as_ref() == Ok(&session)
                };
                if !matches!(request, crate::threads::Request::Load) {
                    crate::transport::begin_write();
                }
                let result = if verified() {
                    let result = request.run(&client, &session, &id, verified);
                    if verified() {
                        result
                    } else {
                        Err(Failure::Other)
                    }
                } else {
                    Err(Failure::Other)
                };
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Task(session, thread, request, reply)) => {
                use crate::task_api::Failure;
                let mut result = Err(Failure::Unavailable);
                if request.is_mutation() || matches!(request, crate::task::Request::Create(_)) {
                    crate::transport::begin_write();
                }
                if !session.user.is_empty()
                    && status.as_ref() == Ok(&session)
                    && health(&client, &profile).as_ref() == Ok(&session)
                {
                    let writing = request.is_mutation();
                    result = request.run(&profile, &session, &thread);
                    // A confirmed create has already cleared its on-disk guard. Losing
                    // the next health check must not make the form sendable again.
                    if !matches!(
                        result,
                        Ok(crate::task::Output::Created(_) | crate::task::Output::Uncertain(_))
                    ) && health(&client, &profile).as_ref() != Ok(&session)
                    {
                        result = Err(if writing {
                            Failure::Unknown
                        } else {
                            Failure::Unavailable
                        });
                    }
                }
                left = reply.send(result).is_err();
                wake();
            }
            Ok(Command::Deliver(session, scope, record, lookup, reply)) => {
                let mut receipt = Receipt::Unknown;
                if !session.user.is_empty()
                    && session.scope(&scope.thread) == scope
                    && status.as_ref() == Ok(&session)
                    && let Some(key) = &record.key
                    && health(&client, &profile).as_ref() == Ok(&session)
                {
                    receipt = deliver(
                        &client,
                        &session.link,
                        &scope.user,
                        &scope.thread,
                        key,
                        &record.text,
                        lookup,
                    );
                    if health(&client, &profile).as_ref() != Ok(&session) {
                        receipt = Receipt::Unknown;
                    }
                }
                left = reply.send(receipt).is_err();
                wake();
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // The screen that would have said so is gone.
        let unsaved = crate::transport::take_unsaved();
        if left && unsaved {
            lost = Some(LOST);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        io::Write,
        net::TcpListener,
        os::unix::{fs::DirBuilderExt, net::UnixListener},
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        thread,
    };

    const ID: &str = "5da661a5-412b-4ce3-b486-d8ca0bfba719";
    const BOOT2: &str = "6ea761a5-412b-4ce3-b486-d8ca0bfba719";

    fn write_ready(profile: &Path, boot: &str, port: u16) {
        fs::write(
            profile.join("connection.json"),
            format!(r#"{{"workspaceId":"{ID}","bootId":"{boot}","protocol":1,"port":{port}}}"#),
        )
        .unwrap();
    }

    fn http(status: &str, body: &str) -> Vec<u8> {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    #[test]
    fn a_change_that_failed_after_its_screen_closed_is_reported() {
        let (commands, jobs) = mpsc::channel();
        let (tell, updates) = mpsc::channel();
        let worker = thread::spawn(move || {
            super::run(std::env::temp_dir().join("hi-absent"), jobs, tell, || {})
        });
        let session = crate::work::tests::state().0.status.unwrap();
        let told = |request| {
            let (reply, gone) = mpsc::channel();
            drop(gone);
            commands
                .send(Command::Threads(
                    session.clone(),
                    "thread".into(),
                    request,
                    reply,
                ))
                .unwrap();
            // The answer to the state before the command, then the one after it.
            commands.send(Command::Check).unwrap();
            thread::sleep(Duration::from_millis(200));
            updates.try_iter().any(|(_, lost, _)| lost == Some(LOST))
        };
        assert!(
            !told(crate::threads::Request::Load),
            "a read is not a change"
        );
        assert!(told(crate::threads::Request::Pin(true)));
        drop(commands);
        worker.join().unwrap();
    }

    #[test]
    fn failed_bind_boot_change_reconnect_and_identity_mismatch() {
        let profile = std::env::temp_dir().join(format!("hi-app-{}", std::process::id()));
        let _ = fs::remove_dir_all(&profile);
        fs::DirBuilder::new().mode(0o700).create(&profile).unwrap();
        fs::write(profile.join("workspace-id"), ID).unwrap();
        fs::write(profile.join("key"), "test-key").unwrap();
        let _host = UnixListener::bind(profile.join("host.sock")).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        write_ready(&profile, ID, port);

        let user = Arc::new(Mutex::new(String::new()));
        let start_mode = Arc::new(Mutex::new("400"));
        let start_hits = Arc::new(AtomicUsize::new(0));
        let (u_srv, m_srv, h_srv) = (user.clone(), start_mode.clone(), start_hits.clone());
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let req = crate::people::tests::read_http_request(&mut stream);
                if req.starts_with("GET /api/health/auth") {
                    let body =
                        format!(r#"{{"status":"ok","userId":"{}"}}"#, *u_srv.lock().unwrap());
                    let _ = stream.write_all(&http("200 OK", &body));
                } else if req.starts_with("POST /api/start") {
                    h_srv.fetch_add(1, Ordering::SeqCst);
                    match *m_srv.lock().unwrap() {
                        "400" => {
                            let _ = stream.write_all(&http("400 Bad Request", "{}"));
                        }
                        "500" => {
                            let _ = stream.write_all(&http("500 Internal Server Error", "{}"));
                        }
                        "drop_after_bind" => {
                            *u_srv.lock().unwrap() = "u-ada".into();
                            drop(stream);
                        }
                        _ => {}
                    }
                }
            }
        });

        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (upd_tx, upd_rx) = mpsc::channel();
        let worker = {
            let p = profile.clone();
            thread::spawn(move || run(p, cmd_rx, upd_tx, || {}))
        };

        // 1. Initial connect: unbound
        let (status, notice, finished) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s1 = status.expect("initial unbound session");
        assert!(s1.user.is_empty() && notice.is_none() && !finished);

        // 2. Failed bind: 400 validation error
        cmd_tx
            .send(Command::Bind((s1.clone(), "Ada".into(), "Studio".into())))
            .unwrap();
        let (status, notice, finished) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(status.is_ok() && finished && notice == Some(api::BAD_START));

        // 3. Failed bind: 500 server error leaves unbound with uncertain notice
        *start_mode.lock().unwrap() = "500";
        cmd_tx
            .send(Command::Bind((s1.clone(), "Ada".into(), "Studio".into())))
            .unwrap();
        let (status, notice, finished) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        assert!(
            status.as_ref().is_ok_and(|s| s.user.is_empty())
                && finished
                && notice
                    == Some("Checking whether setup finished. If this stays here, try again.")
        );

        // 4. Boot change invalidates stale bind without posting to /api/start
        let hits_before = start_hits.load(Ordering::SeqCst);
        write_ready(&profile, BOOT2, port);
        cmd_tx
            .send(Command::Bind((s1, "Ada".into(), "Studio".into())))
            .unwrap();
        let (status, notice, finished) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s2 = status.expect("reconnected session on new boot");
        assert_eq!(start_hits.load(Ordering::SeqCst), hits_before);
        assert!(
            finished
                && notice == Some("Connection changed. Check the workspace before trying again.")
        );

        // 5. Dropped reply after server bound recovers via health check to connected
        *start_mode.lock().unwrap() = "drop_after_bind";
        cmd_tx
            .send(Command::Bind((s2, "Ada".into(), "Studio".into())))
            .unwrap();
        let (status, notice, finished) = upd_rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let s3 = status.expect("bound session after dropped reply");
        assert_eq!(s3.user, "u-ada");
        assert!(finished && notice.is_none());

        // Connected and left alone, the workspace is not asked again.
        assert!(matches!(
            upd_rx.recv_timeout(Duration::from_millis(2250)),
            Err(RecvTimeoutError::Timeout)
        ));
        // 6. Identity mismatch after bound is refused
        *user.lock().unwrap() = "u-other".into();
        cmd_tx.send(Command::Check).unwrap();
        let (status, _, _) = upd_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(
            status.err(),
            Some("Workspace identity changed. Close and reopen this window to reconnect.")
        );

        // 7. Clean worker shutdown when commands channel closes
        drop(cmd_tx);
        drop(upd_rx);
        worker.join().unwrap();
        let _ = fs::remove_dir_all(profile);
    }
}

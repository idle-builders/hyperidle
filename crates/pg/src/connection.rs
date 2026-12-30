//! The thread that owns one `PGconn`. After connecting it waits in `poll` for the
//! server and for a wake-up, so a caller that gives up and a connection that ends are both seen.
//! Queries go out in pipeline mode, so callers on one connection do not wait for each other.
use crate::{
    Client, Error,
    error::{DbError, Kind, SqlState},
    ffi::{self, Libpq, PGconn, PGresult, libpq},
    types::{Param, Reply},
};
use std::{
    collections::VecDeque,
    ffi::{CString, c_char, c_int, c_void},
    future::Future,
    io::{Read, Write},
    os::{fd::AsRawFd, unix::net::UnixStream},
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    task::{Context, Poll},
};
use tokio::sync::{mpsc::UnboundedSender, oneshot};

pub(crate) type Answer = oneshot::Receiver<Result<Reply, Error>>;
type Sender = oneshot::Sender<Result<Reply, Error>>;

pub(crate) struct Request {
    pub sql: CString,
    /// `None` is a batch: several statements without parameters, which cannot be pipelined.
    pub params: Option<Vec<Param>>,
    pub answer: Sender,
}

/// The callers' side of a connection. Dropping it closes the connection, after what is queued.
pub(crate) struct Handle {
    queue: Option<mpsc::Sender<Request>>,
    wake: UnixStream,
    closed: Arc<AtomicBool>,
}

impl Handle {
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    pub fn send(&self, request: Request) {
        // A request the thread no longer takes is dropped, which its caller sees as closed.
        if let Some(queue) = &self.queue
            && queue.send(request).is_ok()
        {
            self.wake();
        }
    }

    fn wake(&self) {
        // A full pipe means a wake-up is already waiting.
        let _ = (&self.wake).write(&[0]);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        self.queue = None;
        self.wake();
    }
}

/// Ends when the connection does: well if the client was dropped, else with what broke it.
/// Dropping it, as an aborted task does, closes the connection at once.
pub struct Connection {
    ended: oneshot::Receiver<Result<(), Error>>,
    /// Taken by callers that have no use for the connection's end.
    abort: Option<(Arc<AtomicBool>, UnixStream)>,
}

impl Connection {
    pub(crate) fn detach(mut self) {
        self.abort = None;
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some((aborted, mut wake)) = self.abort.take() {
            aborted.store(true, Ordering::Release);
            let _ = wake.write(&[0]);
        }
    }
}

impl Future for Connection {
    type Output = Result<(), Error>;
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.ended)
            .poll(context)
            .map(|end| end.unwrap_or_else(|_| Err(Error::closed())))
    }
}

pub(crate) fn start(
    conninfo: CString,
    ready: impl FnOnce(Result<(), Error>) + Send + 'static,
    heard: Option<UnboundedSender<String>>,
) -> Result<(Client, Connection), Error> {
    let io = |e| Error::with(Kind::Connect, e);
    let libpq = libpq().map_err(|e| Error::with(Kind::Config, e))?;
    let (wake, woken) = UnixStream::pair().map_err(io)?;
    wake.set_nonblocking(true).map_err(io)?;
    woken.set_nonblocking(true).map_err(io)?;
    let (queue, requests) = mpsc::channel();
    let (end, ended) = oneshot::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    let aborted = Arc::new(AtomicBool::new(false));
    let abort = Some((aborted.clone(), wake.try_clone().map_err(io)?));
    std::thread::Builder::new()
        .name("postgres".into())
        .spawn(move || {
            let mut queue = Queue {
                requests,
                woken,
                dropped: false,
                wake_closed: false,
                aborted,
                waiting: VecDeque::new(),
                heard,
            };
            match open(libpq, &conninfo, &mut queue) {
                Err(error) => {
                    flag.store(true, Ordering::Release);
                    ready(Err(error));
                }
                Ok(connection) => {
                    ready(Ok(()));
                    let _ = end.send(serve(connection, queue, &flag));
                }
            }
        })
        .map_err(io)?;
    let handle = Handle {
        queue: Some(queue),
        wake,
        closed,
    };
    Ok((Client::new(handle), Connection { ended, abort }))
}

struct Queue {
    requests: mpsc::Receiver<Request>,
    woken: UnixStream,
    /// The client is gone: nothing more will come.
    dropped: bool,
    wake_closed: bool,
    aborted: Arc<AtomicBool>,
    waiting: VecDeque<Request>,
    /// Where the payloads of this connection's notifications go.
    heard: Option<UnboundedSender<String>>,
}

impl Queue {
    fn take(&mut self) {
        let mut bytes = [0; 64];
        // Connection retains a wake writer for abort even after Client is gone.
        while let Ok(n) = self.woken.read(&mut bytes) {
            if n == 0 {
                self.wake_closed = true;
                break;
            }
        }
        loop {
            match self.requests.try_recv() {
                Ok(request) => self.waiting.push_back(request),
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.dropped = true;
                    return;
                }
            }
        }
    }

    /// Waits for the socket or for the callers, and says what the socket can do.
    fn wait(&self, socket: c_int, events: i16) -> i16 {
        let mut fds = [
            libc::pollfd {
                fd: socket,
                events,
                revents: 0,
            },
            libc::pollfd {
                // A dropped wake-up pipe stays readable; a negative descriptor is skipped.
                fd: if self.wake_closed {
                    -1
                } else {
                    self.woken.as_raw_fd()
                },
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: two descriptors in an array of two. An interrupted wait is asked again.
        unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
        fds[0].revents
    }
}

struct Conn {
    libpq: &'static Libpq,
    raw: *mut PGconn,
}

impl Drop for Conn {
    fn drop(&mut self) {
        unsafe { (self.libpq.PQfinish)(self.raw) }
    }
}

impl Conn {
    fn message(&self) -> String {
        unsafe { ffi::text((self.libpq.PQerrorMessage)(self.raw)) }
            .trim_end()
            .to_owned()
    }

    fn lost(&self) -> Error {
        match self.message() {
            message if message.is_empty() => Error::closed(),
            message => Error::with(Kind::Closed, message),
        }
    }

    fn bad(&self) -> bool {
        unsafe { (self.libpq.PQstatus)(self.raw) == ffi::CONNECTION_BAD }
    }
}

/// libpq would print the server's notices into our log.
extern "C" fn ignore(_: *mut c_void, _: *const PGresult) {}

/// A refused connection has no result, only a message. Asked to be verbose, libpq puts the
/// state's five characters in it: `…  FATAL:  57P03: the database system is starting up`.
fn refused(message: &str) -> Error {
    let first = message.lines().next().unwrap_or_default();
    let mut rest = first;
    while let Some((before, after)) = rest.split_once(":  ") {
        if let Some((code, text)) = after.split_once(": ")
            && code.len() == 5
            && code
                .bytes()
                .all(|b| b.is_ascii_digit() || b.is_ascii_uppercase())
        {
            return Error::db(DbError {
                severity: before.rsplit(' ').next().unwrap_or_default().into(),
                code: SqlState::new(code),
                message: text.into(),
                detail: None,
                hint: None,
                constraint: None,
            });
        }
        rest = after;
    }
    // Who asks whether a socket was left behind looks for the system's own error.
    for code in [libc::ECONNREFUSED, libc::ENOENT] {
        let system = std::io::Error::from_raw_os_error(code);
        let said = system.to_string();
        let said = said.split(" (os error").next().unwrap_or_default();
        if message.contains(&format!("failed: {said}")) {
            return Error::with(Kind::Connect, system);
        }
    }
    // What libpq says names the address, but for its reason at the end of these two.
    let reason = ["failed: SSL error: ", " to address: "]
        .iter()
        .find_map(|before| message.split_once(before))
        .and_then(|(_, reason)| reason.lines().next());
    Error::new(Kind::Connect, reason.map(Into::into))
}

fn open(libpq: &'static Libpq, conninfo: &CString, queue: &mut Queue) -> Result<Conn, Error> {
    let raw = unsafe { (libpq.PQconnectStart)(conninfo.as_ptr()) };
    if raw.is_null() {
        return Err(Error::with(Kind::Connect, "out of memory"));
    }
    let conn = Conn { libpq, raw };
    if conn.bad() {
        return Err(refused(&conn.message()));
    }
    unsafe {
        (libpq.PQsetErrorVerbosity)(raw, ffi::ERRORS_VERBOSE);
        (libpq.PQsetNoticeReceiver)(raw, ignore, std::ptr::null_mut());
    }
    let mut events = libc::POLLOUT;
    loop {
        queue.take();
        if queue.dropped {
            return Err(Error::closed());
        }
        let socket = unsafe { (libpq.PQsocket)(raw) };
        if socket >= 0 && queue.wait(socket, events) == 0 {
            continue;
        }
        match unsafe { (libpq.PQconnectPoll)(raw) } {
            ffi::POLLING_OK => break,
            ffi::POLLING_FAILED => return Err(refused(&conn.message())),
            ffi::POLLING_READING => events = libc::POLLIN,
            _ => events = libc::POLLOUT,
        }
    }
    unsafe { (libpq.PQsetErrorVerbosity)(raw, 1) };
    if unsafe { (libpq.PQsetnonblocking)(raw, 1) != 0 || (libpq.PQenterPipelineMode)(raw) != 1 } {
        return Err(refused(&conn.message()));
    }
    Ok(conn)
}

/// A sent query and what has come back for it so far.
struct Pending {
    answer: Sender,
    result: Option<Result<Reply, Error>>,
}

impl Pending {
    fn new(answer: Sender) -> Self {
        Self {
            answer,
            result: None,
        }
    }

    /// The first error stands; else the last result.
    fn got(&mut self, result: Result<Reply, Error>) {
        if !matches!(self.result, Some(Err(_))) {
            self.result = Some(result);
        }
    }

    fn done(self) {
        let _ = self
            .answer
            .send(self.result.unwrap_or_else(|| Err(Error::closed())));
    }

    /// The connection ended before the server finished: success is never reported.
    fn lost(self, error: Error) {
        let _ = self.answer.send(match self.result {
            Some(Err(said)) => Err(said),
            _ => Err(error),
        });
    }
}

fn send(conn: &Conn, request: &Request) -> bool {
    let Conn { libpq, raw } = *conn;
    let Some(params) = &request.params else {
        return unsafe {
            (libpq.PQexitPipelineMode)(raw) == 1
                && (libpq.PQsendQuery)(raw, request.sql.as_ptr()) == 1
        };
    };
    let types: Vec<u32> = params.iter().map(|p| p.oid).collect();
    let values: Vec<*const c_char> = params
        .iter()
        .map(|p| {
            p.value
                .as_ref()
                .map_or(std::ptr::null(), |v| v.as_ptr().cast())
        })
        .collect();
    let lengths: Vec<c_int> = params
        .iter()
        .map(|p| p.value.as_ref().map_or(0, |v| v.len() as c_int))
        .collect();
    // Binary both ways: no quoting, no date or number styles.
    let formats = vec![1; params.len()];
    unsafe {
        (libpq.PQsendQueryParams)(
            raw,
            request.sql.as_ptr(),
            params.len() as c_int,
            types.as_ptr(),
            values.as_ptr(),
            lengths.as_ptr(),
            formats.as_ptr(),
            1,
        ) == 1
            && (libpq.PQpipelineSync)(raw) == 1
    }
}

struct State {
    conn: Conn,
    sent: VecDeque<Pending>,
    batch: Option<Pending>,
}

impl State {
    /// Sends what can be sent. A batch waits for the pipeline to empty, and holds back the rest.
    fn dispatch(&mut self, queue: &mut Queue) -> Result<(), Error> {
        while self.batch.is_none() {
            let Some(next) = queue.waiting.front() else {
                break;
            };
            let batch = next.params.is_none();
            if batch && !self.sent.is_empty() {
                break;
            }
            let Some(request) = queue.waiting.pop_front() else {
                break;
            };
            let sent = send(&self.conn, &request);
            let pending = Pending::new(request.answer);
            if batch {
                self.batch = Some(pending);
            } else {
                self.sent.push_back(pending);
            }
            // Even a failed send is answered by serve, after it sets the closed flag.
            if !sent {
                return Err(self.conn.lost());
            }
        }
        Ok(())
    }

    /// Takes every result that has arrived.
    fn receive(&mut self) -> Result<(), Error> {
        let Conn { libpq, raw } = self.conn;
        // In a pipeline one null ends a query's results; a second one means nothing is left.
        let mut null = false;
        while (self.batch.is_some() || !self.sent.is_empty())
            && unsafe { (libpq.PQisBusy)(raw) } == 0
        {
            let result = unsafe { (libpq.PQgetResult)(raw) };
            if result.is_null() {
                if let Some(batch) = self.batch.take() {
                    batch.done();
                    if unsafe { (libpq.PQenterPipelineMode)(raw) } != 1 {
                        return Err(self.conn.lost());
                    }
                    return Ok(());
                }
                if null {
                    break;
                }
                null = true;
                continue;
            }
            null = false;
            let reply = Reply::new(libpq, result);
            match reply.status() {
                ffi::PIPELINE_SYNC => {
                    if let Some(pending) = self.sent.pop_front() {
                        pending.done();
                    }
                }
                ffi::COPY_IN | ffi::COPY_OUT | ffi::COPY_BOTH => {
                    return Err(Error::with(Kind::Closed, "COPY is not supported"));
                }
                status => {
                    let got = match status {
                        ffi::COMMAND_OK | ffi::TUPLES_OK | ffi::EMPTY_QUERY => Ok(reply),
                        _ => Err(reply.error()),
                    };
                    if let Some(pending) = self.batch.as_mut().or_else(|| self.sent.front_mut()) {
                        pending.got(got);
                    }
                }
            }
        }
        Ok(())
    }

    fn turn(&mut self, queue: &mut Queue) -> Result<bool, Error> {
        let Conn { libpq, raw } = self.conn;
        queue.take();
        if queue.aborted.load(Ordering::Acquire) {
            return Err(Error::closed());
        }
        self.dispatch(queue)?;
        let unsent = unsafe { (libpq.PQflush)(raw) };
        if unsent < 0 {
            return Err(self.conn.lost());
        }
        self.receive()?;
        // Taken also when nobody listens, or libpq would keep them all.
        loop {
            let said = unsafe { (libpq.PQnotifies)(raw) };
            if said.is_null() {
                break;
            }
            if let Some(heard) = &queue.heard {
                let _ = heard.send(unsafe { ffi::text((*said).extra) });
            }
            unsafe { (libpq.PQfreemem)(said.cast()) };
        }
        // `receive` can parse a framing error already in libpq's buffer and drop the socket.
        if self.conn.bad() {
            return Err(self.conn.lost());
        }
        // A batch and what was held back behind it can be sent once the way is clear.
        if self.batch.is_none() && self.sent.is_empty() && !queue.waiting.is_empty() {
            return Ok(true);
        }
        if queue.dropped && queue.waiting.is_empty() && self.sent.is_empty() && self.batch.is_none()
        {
            return Ok(false);
        }
        let events = libc::POLLIN | if unsent == 1 { libc::POLLOUT } else { 0 };
        let ready = queue.wait(unsafe { (libpq.PQsocket)(raw) }, events);
        if ready & !libc::POLLOUT != 0 {
            if unsafe { (libpq.PQconsumeInput)(raw) } != 1 {
                let error = self.conn.lost();
                // What the server said before it went, such as why it ended the session.
                self.receive()?;
                return Err(error);
            }
            // With nothing sent, this reads what the server says on its own.
            unsafe { (libpq.PQisBusy)(raw) };
        }
        if self.conn.bad() {
            self.receive()?;
            return Err(self.conn.lost());
        }
        Ok(true)
    }
}

fn serve(conn: Conn, mut queue: Queue, closed: &AtomicBool) -> Result<(), Error> {
    let mut state = State {
        conn,
        sent: VecDeque::new(),
        batch: None,
    };
    let end = loop {
        match state.turn(&mut queue) {
            Ok(true) => {}
            Ok(false) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    // Before anyone is answered, so that a caller who gets an error sees the connection closed.
    closed.store(true, Ordering::Release);
    if end.is_err() {
        for pending in state.batch.take().into_iter().chain(state.sent.drain(..)) {
            pending.lost(state.conn.lost());
        }
    }
    end
}
